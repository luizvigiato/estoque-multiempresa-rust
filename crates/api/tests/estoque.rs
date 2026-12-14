//! Saldos, lotes FEFO, series, ajustes e linha do tempo.
mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use comum::{chamar, criar_empresa_teste, criar_usuario_teste, login};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-forte-123";
const INVALIDO: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;

struct Amb {
    pool: PgPool,
    app: Router,
    token: String,
    empresa: Uuid,
    filial: Uuid,
    fornecedor: Uuid,
}

async fn ambiente(pool: &PgPool) -> Amb {
    let (empresa, filial) = criar_empresa_teste(pool, "11222333000181").await;
    criar_usuario_teste(
        pool,
        empresa,
        "a@x.com",
        SENHA,
        &[
            "produto.ver",
            "estoque.entrada",
            "estoque.saida",
            "estoque.ajustar",
        ],
        None,
    )
    .await;
    criar_usuario_teste(
        pool,
        empresa,
        "e@x.com",
        SENHA,
        &["produto.ver", "estoque.entrada", "estoque.saida"],
        None,
    )
    .await;
    let app = app(Estado::novo(pool.clone()));
    let token = login(&app, "a@x.com", SENHA).await;
    let fornecedor = sqlx::query_scalar(
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, cliente, \
                               situacao_fornecedor) \
         VALUES ($1, '45723174000110', 'cnpj', 'F', true, false, 'ativo') RETURNING id",
    )
    .bind(empresa)
    .fetch_one(pool)
    .await
    .unwrap();
    Amb {
        pool: pool.clone(),
        app,
        token,
        empresa,
        filial,
        fornecedor,
    }
}

impl Amb {
    async fn produto(&self, codigo: &str, rastreio: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
             VALUES ($1, $2, 'Produto ' || $2, 'UN', $3) RETURNING id",
        )
        .bind(self.empresa)
        .bind(codigo)
        .bind(rastreio)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn req(&self, m: Method, uri: &str, corpo: Option<Value>) -> (StatusCode, Value) {
        chamar(
            &self.app,
            m,
            uri,
            Some(&self.token),
            Some(self.filial),
            corpo,
        )
        .await
    }

    async fn get(&self, uri: &str) -> Value {
        let (s, v) = self.req(Method::GET, uri, None).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }

    async fn entrada(&self, numero: &str, item: Value) {
        let corpo = json!({"tipo": "entrada", "numero": numero, "serie": "1", "chave": null,
            "emissao": "2026-12-01", "parceiro_id": self.fornecedor, "observacao": null,
            "conferencia": comum::conferencia("entrada"),
            "itens": [item]});
        let (s, v) = self.req(Method::POST, "/notas", Some(corpo)).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
    }

    async fn ajuste(&self, corpo: Value) -> (StatusCode, Value) {
        self.req(Method::POST, "/estoque/ajustes", Some(corpo))
            .await
    }
}

fn it(p: Uuid, q: &str, v: &str) -> Value {
    json!({"produto_id": p, "quantidade": q, "valor_unitario": v})
}

#[sqlx::test(migrations = "./migrations")]
async fn saldos_da_filial_ativa_apenas(pool: PgPool) {
    let a = ambiente(&pool).await;
    let outra: Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, 'Outra', '45723174000110') RETURNING id",
    )
    .bind(a.empresa)
    .fetch_one(&pool)
    .await
    .unwrap();
    let p = a.produto("P1", "nenhum").await;
    let q = a.produto("P2", "nenhum").await;
    a.produto("P3", "nenhum").await; // sem saldo e sem minimo: fora
    a.entrada("1", it(p, "3", "1.005")).await;
    let corpo = json!({"tipo": "entrada", "numero": "2", "serie": "1", "chave": null,
        "emissao": "2026-12-01", "parceiro_id": a.fornecedor, "observacao": null,
        "conferencia": comum::conferencia("entrada"),
        "itens": [it(q, "5", "2")]});
    let (s, _) = chamar(
        &a.app,
        Method::POST,
        "/notas",
        Some(&a.token),
        Some(outra),
        Some(corpo),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let v = a.get("/estoque/saldos").await;
    assert_eq!(v.as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v[0]["codigo"], "P1");
    assert_eq!(v[0]["quantidade"], "3.0000");
    // 3 * 1.005 = 3.015 -> 3.02 (meio para longe do zero)
    assert_eq!(v[0]["valor"], "3.02");
    assert_eq!(v[0]["abaixo_minimo"], false);
    let v = a.get("/estoque/saldos?busca=p1").await;
    assert_eq!(v.as_array().unwrap().len(), 1);
    let v = a.get("/estoque/saldos?busca=zzz").await;
    assert_eq!(v.as_array().unwrap().len(), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn abaixo_minimo_filtra(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    let q = a.produto("P2", "nenhum").await;
    let r = a.produto("P3", "nenhum").await;
    a.entrada("1", it(p, "3", "1")).await;
    a.entrada("2", it(q, "10", "1")).await;
    for (prod, m) in [(p, "5"), (q, "5"), (r, "2")] {
        sqlx::query(
            "INSERT INTO produto_minimo (empresa_id, filial_id, produto_id, quantidade) \
             VALUES ($1, $2, $3, $4::numeric)",
        )
        .bind(a.empresa)
        .bind(a.filial)
        .bind(prod)
        .bind(m)
        .execute(&pool)
        .await
        .unwrap();
    }
    let v = a.get("/estoque/saldos").await;
    assert_eq!(v.as_array().unwrap().len(), 3);
    let v = a.get("/estoque/saldos?abaixo_minimo=true").await;
    let codigos: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["codigo"].as_str().unwrap())
        .collect();
    assert_eq!(codigos, ["P1", "P3"]);
    assert_eq!(v[1]["quantidade"], "0");
    assert_eq!(v[0]["minimo"], "5.0000");
    assert_eq!(v[0]["abaixo_minimo"], true);
}

#[sqlx::test(migrations = "./migrations")]
async fn lotes_em_ordem_fefo(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "lote").await;
    for (n, cod, val) in [
        ("1", "C", Some("2027-06-01")),
        ("2", "D", None),
        ("3", "B", Some("2027-03-01")),
        ("4", "A", Some("2027-03-01")),
        ("5", "Z", Some("2027-01-01")),
    ] {
        let mut i = it(p, "2", "1");
        i["lote"] = json!({"codigo": cod, "validade": val});
        a.entrada(n, i).await;
    }
    // Lote Z zerado: some da lista.
    let z: Uuid = sqlx::query_scalar("SELECT id FROM lote WHERE codigo = 'Z'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (s, v) = a
        .ajuste(
            json!({"produto_id": p, "quantidade": "-2", "lote_id": z, "justificativa": "perda"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let v = a.get(&format!("/estoque/lotes?produto_id={p}")).await;
    let codigos: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["codigo"].as_str().unwrap())
        .collect();
    assert_eq!(codigos, ["A", "B", "C", "D"]);
    assert_eq!(v[0]["validade"], "2027-03-01");
    assert_eq!(v[3]["validade"], Value::Null);
}

#[sqlx::test(migrations = "./migrations")]
async fn ajuste_negativo_e_positivo(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    // Sem custo medio anterior, precisa de custo_unitario.
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "4", "justificativa": "contagem"}))
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (INVALIDO, Some("custo_unitario")),
        "{v}"
    );
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "4", "custo_unitario": "2.5", "justificativa": "contagem"}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["tipo"], "ajuste");
    assert_eq!(v["quantidade"], "4.0000");
    assert_eq!(v["valor"], "10.00");
    assert_eq!(v["justificativa"], "contagem");
    assert_eq!(v["usuario_email"], "a@x.com");
    // Positivo sem custo: usa o custo medio vigente.
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "2", "justificativa": "achado"}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["custo_unitario"], "2.500000");
    // Negativo sai pelo custo medio; mais que o saldo e 422.
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "-1", "justificativa": "quebra"}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["quantidade"], "-1.0000");
    assert_eq!(v["custo_unitario"], "2.500000");
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "-9", "justificativa": "quebra"}))
        .await;
    assert_eq!(
        (s, v["codigo"].as_str(), v["campo"].as_str()),
        (
            INVALIDO,
            Some("ESTOQUE_SALDO_INSUFICIENTE"),
            Some("quantidade")
        )
    );
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "0", "justificativa": "x"}))
        .await;
    assert_eq!((s, v["campo"].as_str()), (INVALIDO, Some("quantidade")));
    let q: String = sqlx::query_scalar("SELECT quantidade::text FROM saldo")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(q, "5.0000");
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auditoria WHERE entidade = 'movimentacao' AND acao = 'ajustar'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 3);
}

#[sqlx::test(migrations = "./migrations")]
async fn ajuste_exige_permissao(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    let t = login(&a.app, "e@x.com", SENHA).await;
    let (s, v) = chamar(
        &a.app,
        Method::POST,
        "/estoque/ajustes",
        Some(&t),
        Some(a.filial),
        Some(json!({"produto_id": p, "quantidade": "1", "custo_unitario": "1", "justificativa": "x"})),
    )
    .await;
    assert_eq!(
        (s, v["codigo"].as_str()),
        (StatusCode::FORBIDDEN, Some("PERMISSAO_NEGADA"))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn ajuste_sem_justificativa_422(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "1", "custo_unitario": "1", "justificativa": "  "}))
        .await;
    assert_eq!((s, v["campo"].as_str()), (INVALIDO, Some("justificativa")));
}

#[sqlx::test(migrations = "./migrations")]
async fn ajuste_com_serie(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "serie").await;
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "2", "custo_unitario": "3", "series": ["S1", "S2"], "justificativa": "contagem"}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["series"], json!(["S1", "S2"]));
    let v = a.get(&format!("/estoque/series?produto_id={p}")).await;
    assert_eq!(v, json!(["S1", "S2"]));
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "-1", "series": ["S1"], "justificativa": "perda"}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let v = a.get(&format!("/estoque/series?produto_id={p}")).await;
    assert_eq!(v, json!(["S2"]));
}

#[sqlx::test(migrations = "./migrations")]
async fn linha_do_tempo_por_serie(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "serie").await;
    let mut i = it(p, "2", "4");
    i["series"] = json!(["S1", "S2"]);
    a.entrada("1", i).await;
    let corpo = json!({"tipo": "saida", "numero": "9", "serie": "1", "chave": null,
        "emissao": "2026-12-02", "parceiro_id": a.fornecedor, "observacao": null,
        "itens": [{"produto_id": p, "quantidade": "1", "valor_unitario": "9", "series": ["S1"]}]});
    // fornecedor nao e cliente: usa um cliente
    let cliente: Uuid = sqlx::query_scalar(
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, cliente) \
         VALUES ($1, '52998224725', 'cpf', 'C', false, true) RETURNING id",
    )
    .bind(a.empresa)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut corpo = corpo;
    corpo["parceiro_id"] = json!(cliente);
    let (s, v) = a.req(Method::POST, "/notas", Some(corpo)).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");

    let v = a.get(&format!("/produtos/{p}/linha-do-tempo")).await;
    let tipos: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["tipo"].as_str().unwrap())
        .collect();
    assert_eq!(tipos, ["entrada", "saida"]);
    assert_eq!(v[0]["filial_nome"], "Matriz");
    assert_eq!(v[0]["series"], json!(["S1", "S2"]));
    assert_eq!(v[0]["usuario_email"], "a@x.com");
    let v = a
        .get(&format!("/produtos/{p}/linha-do-tempo?serie=S1"))
        .await;
    let tipos: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["tipo"].as_str().unwrap())
        .collect();
    assert_eq!(tipos, ["entrada", "saida"]);
    let v = a
        .get(&format!("/produtos/{p}/linha-do-tempo?serie=S2"))
        .await;
    assert_eq!(v.as_array().unwrap().len(), 1);
    // Sem filial ativa tambem funciona (visao da empresa).
    let (s, _) = chamar(
        &a.app,
        Method::GET,
        &format!("/produtos/{p}/linha-do-tempo"),
        Some(&a.token),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = a
        .req(
            Method::GET,
            &format!("/produtos/{}/linha-do-tempo", Uuid::nil()),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

async fn segunda_filial(a: &Amb) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, 'Outra', '45723174000110') RETURNING id",
    )
    .bind(a.empresa)
    .fetch_one(&a.pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn linha_do_tempo_respeita_filiais(pool: PgPool) {
    let a = ambiente(&pool).await;
    let b = segunda_filial(&a).await;
    let p = a.produto("P1", "nenhum").await;
    a.entrada("1", it(p, "1", "1")).await;
    let (s, _) = chamar(
        &a.app,
        Method::POST,
        "/estoque/ajustes",
        Some(&a.token),
        Some(b),
        Some(json!({"produto_id": p, "quantidade": "2", "custo_unitario": "1", "justificativa": "x"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    criar_usuario_teste(
        &pool,
        a.empresa,
        "so-a@x.com",
        SENHA,
        &["produto.ver"],
        Some(a.filial),
    )
    .await;
    criar_usuario_teste(
        &pool,
        a.empresa,
        "nada@x.com",
        SENHA,
        &["estoque.entrada"],
        None,
    )
    .await;
    let uri = format!("/produtos/{p}/linha-do-tempo");
    // Global (usuario "a"): as duas filiais.
    assert_eq!(a.get(&uri).await.as_array().unwrap().len(), 2);
    let t = login(&a.app, "so-a@x.com", SENHA).await;
    let (s, v) = chamar(&a.app, Method::GET, &uri, Some(&t), None, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["filial_id"], json!(a.filial));
    let t = login(&a.app, "nada@x.com", SENHA).await;
    let (s, _) = chamar(&a.app, Method::GET, &uri, Some(&t), None, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn saldos_incluem_inativo_com_saldo(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    let q = a.produto("P2", "nenhum").await;
    a.entrada("1", it(p, "3", "1")).await;
    for prod in [p, q] {
        sqlx::query("UPDATE produto SET ativo = false WHERE id = $1")
            .bind(prod)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO produto_minimo (empresa_id, filial_id, produto_id, quantidade) VALUES ($1, $2, $3, 1)",
    )
    .bind(a.empresa)
    .bind(a.filial)
    .bind(q)
    .execute(&pool)
    .await
    .unwrap();
    let v = a.get("/estoque/saldos").await;
    assert_eq!(v.as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v[0]["codigo"], "P1");
}

#[sqlx::test(migrations = "./migrations")]
async fn saldos_exige_permissao(pool: PgPool) {
    let a = ambiente(&pool).await;
    criar_usuario_teste(
        &pool,
        a.empresa,
        "n@x.com",
        SENHA,
        &["estoque.entrada"],
        None,
    )
    .await;
    let t = login(&a.app, "n@x.com", SENHA).await;
    let (s, _) = chamar(
        &a.app,
        Method::GET,
        "/estoque/saldos",
        Some(&t),
        Some(a.filial),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn ajuste_negativo_com_lote(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "lote").await;
    let mut i = it(p, "5", "2");
    i["lote"] = json!({"codigo": "L1", "validade": null});
    a.entrada("1", i).await;
    let l: Uuid = sqlx::query_scalar("SELECT id FROM lote")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (s, v) = a
        .ajuste(
            json!({"produto_id": p, "quantidade": "-2", "lote_id": l, "justificativa": "quebra"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["lote_codigo"], "L1");
    let v = a.get(&format!("/estoque/lotes?produto_id={p}")).await;
    assert_eq!(v[0]["quantidade"], "3.0000");
    // Sem lote_id em produto com lote: 422.
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "-1", "justificativa": "x"}))
        .await;
    assert_eq!((s, v["campo"].as_str()), (INVALIDO, Some("lote_id")));
}

#[sqlx::test(migrations = "./migrations")]
async fn saldos_com_busca_incluem_ativo_sem_saldo(pool: PgPool) {
    let a = ambiente(&pool).await;
    a.produto("P1", "nenhum").await;
    let inativo = a.produto("P2", "nenhum").await;
    sqlx::query("UPDATE produto SET ativo = false WHERE id = $1")
        .bind(inativo)
        .execute(&pool)
        .await
        .unwrap();
    // Sem busca: so quem tem saldo ou minimo.
    let v = a.get("/estoque/saldos").await;
    assert_eq!(v.as_array().unwrap().len(), 0, "{v}");
    // Com busca: o ativo sem saldo aparece zerado (permite o ajuste de saldo inicial).
    let v = a.get("/estoque/saldos?busca=p").await;
    assert_eq!(v.as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v[0]["codigo"], "P1");
    assert_eq!(v[0]["quantidade"], "0");
    assert_eq!(v[0]["custo_medio"], "0");
    assert_eq!(v[0]["abaixo_minimo"], false);
    // "Somente abaixo do minimo" continua exigindo minimo.
    let v = a.get("/estoque/saldos?busca=p&abaixo_minimo=true").await;
    assert_eq!(v.as_array().unwrap().len(), 0, "{v}");
}

#[sqlx::test(migrations = "./migrations")]
async fn ajuste_series_tem_teto(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "serie").await;
    let series: Vec<String> = (0..1001).map(|i| format!("S{i}")).collect();
    let (s, v) = a
        .ajuste(json!({"produto_id": p, "quantidade": "1001", "custo_unitario": "1", "series": series, "justificativa": "contagem"}))
        .await;
    assert_eq!((s, v["campo"].as_str()), (INVALIDO, Some("series")));
}
