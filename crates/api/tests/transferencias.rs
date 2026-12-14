//! Transferencias entre filiais: envio, transito, recebimento (parcial) e cancelamento.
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

struct Amb {
    pool: PgPool,
    app: Router,
    token: String,
    empresa: Uuid,
    origem: Uuid,
    destino: Uuid,
    fornecedor: Uuid,
}

async fn ambiente(pool: &PgPool) -> Amb {
    let (empresa, origem) = criar_empresa_teste(pool, "11222333000181").await;
    let destino: Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, 'Destino', '11222333000262') RETURNING id",
    )
    .bind(empresa)
    .fetch_one(pool)
    .await
    .unwrap();
    criar_usuario_teste(
        pool,
        empresa,
        "a@x.com",
        SENHA,
        &["produto.ver", "estoque.entrada", "estoque.transferir"],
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
        origem,
        destino,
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

    async fn req(
        &self,
        m: Method,
        uri: &str,
        filial: Uuid,
        corpo: Option<Value>,
    ) -> (StatusCode, Value) {
        chamar(&self.app, m, uri, Some(&self.token), Some(filial), corpo).await
    }

    async fn get(&self, uri: &str, filial: Uuid) -> Value {
        let (s, v) = self.req(Method::GET, uri, filial, None).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }

    /// Nota de entrada na origem.
    async fn entrada(&self, numero: &str, item: Value) {
        let corpo = json!({"tipo": "entrada", "numero": numero, "serie": "1", "chave": null,
            "emissao": "2026-12-01", "parceiro_id": self.fornecedor, "observacao": null,
            "conferencia": comum::conferencia("entrada"),
            "itens": [item]});
        let (s, v) = self
            .req(Method::POST, "/notas", self.origem, Some(corpo))
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
    }

    async fn enviar(&self, itens: Value) -> Value {
        let (s, v) = self
            .req(
                Method::POST,
                "/transferencias",
                self.origem,
                Some(json!({"destino_id": self.destino, "itens": itens, "observacao": null})),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        v
    }

    async fn receber(&self, t: &Value, corpo: Value) -> (StatusCode, Value) {
        self.req(
            Method::POST,
            &format!("/transferencias/{}/receber", t["id"].as_str().unwrap()),
            self.destino,
            Some(corpo),
        )
        .await
    }

    async fn cancelar(&self, t: &Value) -> (StatusCode, Value) {
        self.req(
            Method::POST,
            &format!("/transferencias/{}/cancelar", t["id"].as_str().unwrap()),
            self.origem,
            None,
        )
        .await
    }

    /// (quantidade, custo medio) do produto na filial; `None` sem saldo listado.
    async fn saldo(&self, produto: Uuid, filial: Uuid) -> Option<(String, String)> {
        let v = self.get("/estoque/saldos", filial).await;
        v.as_array()
            .unwrap()
            .iter()
            .find(|s| s["produto_id"] == json!(produto))
            .map(|s| {
                (
                    s["quantidade"].as_str().unwrap().to_owned(),
                    s["custo_medio"].as_str().unwrap().to_owned(),
                )
            })
    }

    /// Produto sem rastreio com 10 un. na origem a custo medio 6 (5 a 4 + 5 a 8).
    async fn produto_com_saldo(&self) -> Uuid {
        let p = self.produto("P1", "nenhum").await;
        self.entrada(
            "1",
            json!({"produto_id": p, "quantidade": "5", "valor_unitario": "4"}),
        )
        .await;
        self.entrada(
            "2",
            json!({"produto_id": p, "quantidade": "5", "valor_unitario": "8"}),
        )
        .await;
        p
    }
}

fn item(p: Uuid, q: &str) -> Value {
    json!({"produto_id": p, "quantidade": q})
}

fn recebido(t: &Value, q: &str) -> Value {
    json!({"item_id": t["itens"][0]["item_id"], "quantidade_recebida": q})
}

/// Situacao antes/depois na (unica) linha de auditoria da acao sobre transferencia.
async fn situacoes_auditadas(pool: &PgPool, acao: &str) -> (Value, Value) {
    let (antes, depois): (Value, Value) = sqlx::query_as(
        "SELECT antes, depois FROM auditoria WHERE entidade = 'transferencia' AND acao = $1",
    )
    .bind(acao)
    .fetch_one(pool)
    .await
    .unwrap();
    (antes["situacao"].clone(), depois["situacao"].clone())
}

#[sqlx::test(migrations = "./migrations")]
async fn transferencia_some_da_origem_e_fica_em_transito(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto_com_saldo().await;
    let t = a.enviar(json!([item(p, "4")])).await;
    assert_eq!(t["situacao"], "pendente");
    assert_eq!(t["itens"][0]["custo_unitario"], "6.000000");
    assert_eq!(t["itens"][0]["quantidade_recebida"], Value::Null);
    assert_eq!(
        a.saldo(p, a.origem).await,
        Some(("6.0000".into(), "6.000000".into()))
    );
    assert_eq!(a.saldo(p, a.destino).await, None);
    for f in [a.origem, a.destino] {
        let v = a.get("/estoque/em-transito", f).await;
        assert_eq!(v.as_array().unwrap().len(), 1, "{v}");
        assert_eq!(v[0]["id"], t["id"]);
    }
    let id = t["id"].as_str().unwrap();
    let enviadas = a.get("/transferencias?direcao=enviadas", a.origem).await;
    assert_eq!(enviadas.as_array().unwrap().len(), 1);
    let recebidas = a.get("/transferencias?direcao=recebidas", a.origem).await;
    assert_eq!(recebidas.as_array().unwrap().len(), 0);
    let v = a.get(&format!("/transferencias/{id}"), a.destino).await;
    assert_eq!(v["origem_nome"], "Matriz");
    // Filial alheia a transferencia nao a ve.
    let terceira: Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, 'Outra', '99999999000191') RETURNING id",
    )
    .bind(a.empresa)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (s, _) = a
        .req(
            Method::GET,
            &format!("/transferencias/{id}"),
            terceira,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let v = a.get("/estoque/em-transito", terceira).await;
    assert_eq!(v, json!([]));
    let auditado: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auditoria WHERE entidade = 'transferencia' AND acao = 'criar'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(auditado, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn receber_total_leva_custo_da_origem(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto_com_saldo().await;
    let t = a.enviar(json!([item(p, "4")])).await;
    let (s, v) = a.receber(&t, json!({"itens": [recebido(&t, "4")]})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["situacao"], "recebida");
    assert_eq!(v["itens"][0]["quantidade_recebida"], "4.0000");
    assert_eq!(
        situacoes_auditadas(&pool, "receber").await,
        (json!("pendente"), json!("recebida"))
    );
    assert_eq!(
        a.saldo(p, a.destino).await,
        Some(("4.0000".into(), "6.000000".into()))
    );
    let v = a.get("/estoque/em-transito", a.destino).await;
    assert_eq!(v, json!([]));
}

#[sqlx::test(migrations = "./migrations")]
async fn receber_parcial_gera_perda_com_justificativa(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto_com_saldo().await;
    let t = a.enviar(json!([item(p, "4")])).await;
    let (s, v) = a.receber(&t, json!({"itens": [recebido(&t, "3")]})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "justificativa_perda");
    let (s, v) = a
        .receber(
            &t,
            json!({"itens": [recebido(&t, "5")], "justificativa_perda": "x"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "itens[0].quantidade_recebida");
    let (s, v) = a.receber(&t, json!({"itens": []})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "itens");
    let (s, v) = a
        .receber(
            &t,
            json!({"itens": [recebido(&t, "3")], "justificativa_perda": "caixa avariada"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        a.saldo(p, a.destino).await,
        Some(("3.0000".into(), "6.000000".into()))
    );
    let tempo = a
        .get(&format!("/produtos/{p}/linha-do-tempo"), a.destino)
        .await;
    let perda = tempo
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["tipo"] == "perda_transito")
        .unwrap();
    assert_eq!(perda["quantidade"], "-1.0000");
    assert_eq!(perda["valor"], "6.00");
    assert_eq!(perda["filial_id"], json!(a.destino));
    assert_eq!(perda["transferencia_id"], t["id"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn receber_na_origem_403(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto_com_saldo().await;
    let t = a.enviar(json!([item(p, "4")])).await;
    let (s, v) = a
        .req(
            Method::POST,
            &format!("/transferencias/{}/receber", t["id"].as_str().unwrap()),
            a.origem,
            Some(json!({"itens": [recebido(&t, "4")]})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["codigo"], "PERMISSAO_NEGADA");
}

#[sqlx::test(migrations = "./migrations")]
async fn receber_duas_vezes_409(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto_com_saldo().await;
    let t = a.enviar(json!([item(p, "4")])).await;
    let corpo = json!({"itens": [recebido(&t, "4")]});
    let (s, _) = a.receber(&t, corpo.clone()).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = a.receber(&t, corpo).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(
        a.saldo(p, a.destino).await,
        Some(("4.0000".into(), "6.000000".into()))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn cancelar_estorna_origem(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto_com_saldo().await;
    let t = a.enviar(json!([item(p, "4")])).await;
    // So a origem cancela.
    let (s, _) = a
        .req(
            Method::POST,
            &format!("/transferencias/{}/cancelar", t["id"].as_str().unwrap()),
            a.destino,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v) = a.cancelar(&t).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["situacao"], "cancelada");
    assert_eq!(
        a.saldo(p, a.origem).await,
        Some(("10.0000".into(), "6.000000".into()))
    );
    assert_eq!(
        situacoes_auditadas(&pool, "cancelar").await,
        (json!("pendente"), json!("cancelada"))
    );
    let (s, _) = a.cancelar(&t).await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, _) = a.receber(&t, json!({"itens": [recebido(&t, "4")]})).await;
    assert_eq!(s, StatusCode::CONFLICT);
    let v = a.get("/estoque/em-transito", a.origem).await;
    assert_eq!(v, json!([]));
}

#[sqlx::test(migrations = "./migrations")]
async fn cancelar_recebida_409(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto_com_saldo().await;
    let t = a.enviar(json!([item(p, "4")])).await;
    let (s, _) = a.receber(&t, json!({"itens": [recebido(&t, "4")]})).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = a.cancelar(&t).await;
    assert_eq!(s, StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn destino_de_outra_empresa_422(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto_com_saldo().await;
    let (_, alheia) = criar_empresa_teste(&pool, "45723174000110").await;
    for destino in [alheia, a.origem, Uuid::nil()] {
        let (s, v) = a
            .req(
                Method::POST,
                "/transferencias",
                a.origem,
                Some(json!({"destino_id": destino, "itens": [item(p, "1")], "observacao": null})),
            )
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(v["campo"], "destino_id");
    }
    // Saldo insuficiente aponta o item.
    let (s, v) = a
        .req(
            Method::POST,
            "/transferencias",
            a.origem,
            Some(json!({"destino_id": a.destino, "itens": [item(p, "11")], "observacao": null})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["codigo"], "ESTOQUE_SALDO_INSUFICIENTE");
    assert_eq!(v["campo"], "itens[0].quantidade");
}

#[sqlx::test(migrations = "./migrations")]
async fn series_viajam(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("S1", "serie").await;
    a.entrada(
        "1",
        json!({"produto_id": p, "quantidade": "2", "valor_unitario": "10", "series": ["A", "B"]}),
    )
    .await;
    let t = a
        .enviar(json!([{"produto_id": p, "quantidade": "2", "series": ["A", "B"]}]))
        .await;
    assert_eq!(t["itens"][0]["series"], json!(["A", "B"]));
    let situacao: (String, Option<Uuid>) =
        sqlx::query_as("SELECT situacao, filial_id FROM serie WHERE numero = 'A'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(situacao, ("em_transito".into(), None));
    let item_id = t["itens"][0]["item_id"].clone();
    // Serie que nao foi enviada e recusada.
    let (s, v) = a
        .receber(
            &t,
            json!({"itens": [{"item_id": item_id, "quantidade_recebida": "1",
                "series_recebidas": ["Z"]}], "justificativa_perda": "sumiu"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "itens[0].series_recebidas");
    let (s, v) = a
        .receber(
            &t,
            json!({"itens": [{"item_id": item_id, "quantidade_recebida": "1",
                "series_recebidas": ["A"]}], "justificativa_perda": "sumiu"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let v = a
        .get(&format!("/estoque/series?produto_id={p}"), a.destino)
        .await;
    assert_eq!(v, json!(["A"]));
    let b: String = sqlx::query_scalar("SELECT situacao FROM serie WHERE numero = 'B'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(b, "baixada");
    let tempo = a
        .get(&format!("/produtos/{p}/linha-do-tempo?serie=A"), a.destino)
        .await;
    let passos: Vec<(Value, Value)> = tempo
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["tipo"].clone(), m["filial_id"].clone()))
        .collect();
    assert_eq!(
        passos,
        vec![
            (json!("entrada"), json!(a.origem)),
            (json!("transferencia_saida"), json!(a.origem)),
            (json!("transferencia_entrada"), json!(a.destino)),
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn cancelar_devolve_series_e_lote_viaja(pool: PgPool) {
    let a = ambiente(&pool).await;
    let s = a.produto("S1", "serie").await;
    a.entrada(
        "1",
        json!({"produto_id": s, "quantidade": "1", "valor_unitario": "10", "series": ["A"]}),
    )
    .await;
    let t = a
        .enviar(json!([{"produto_id": s, "quantidade": "1", "series": ["A"]}]))
        .await;
    let (st, v) = a.cancelar(&t).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let v = a
        .get(&format!("/estoque/series?produto_id={s}"), a.origem)
        .await;
    assert_eq!(v, json!(["A"]));

    let l = a.produto("L1", "lote").await;
    a.entrada(
        "2",
        json!({"produto_id": l, "quantidade": "5", "valor_unitario": "2",
            "lote": {"codigo": "L-1", "validade": "2027-01-01"}}),
    )
    .await;
    let lotes = a
        .get(&format!("/estoque/lotes?produto_id={l}"), a.origem)
        .await;
    let lote_id = lotes[0]["lote_id"].clone();
    let (st, v) = a
        .req(
            Method::POST,
            "/transferencias",
            a.origem,
            Some(json!({"destino_id": a.destino, "itens": [item(l, "2")], "observacao": null})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "itens[0].lote_id");
    let t = a
        .enviar(json!([{"produto_id": l, "quantidade": "2", "lote_id": lote_id}]))
        .await;
    assert_eq!(t["itens"][0]["lote_codigo"], "L-1");
    let (st, v) = a.receber(&t, json!({"itens": [recebido(&t, "2")]})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let v = a
        .get(&format!("/estoque/lotes?produto_id={l}"), a.destino)
        .await;
    assert_eq!(v[0]["lote_id"], lote_id);
    assert_eq!(v[0]["quantidade"], "2.0000");
}

#[sqlx::test(migrations = "./migrations")]
async fn estoquista_so_da_origem_nao_recebe(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto_com_saldo().await;
    let t = a.enviar(json!([item(p, "4")])).await;
    criar_usuario_teste(
        &pool,
        a.empresa,
        "e@x.com",
        SENHA,
        &["produto.ver", "estoque.transferir"],
        Some(a.origem),
    )
    .await;
    let token = login(&a.app, "e@x.com", SENHA).await;
    let (s, _) = chamar(
        &a.app,
        Method::POST,
        &format!("/transferencias/{}/receber", t["id"].as_str().unwrap()),
        Some(&token),
        Some(a.destino),
        Some(json!({"itens": [recebido(&t, "4")]})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Na origem tem a permissao, mas quem recebe e o destino.
    let (s, _) = chamar(
        &a.app,
        Method::POST,
        &format!("/transferencias/{}/receber", t["id"].as_str().unwrap()),
        Some(&token),
        Some(a.origem),
        Some(json!({"itens": [recebido(&t, "4")]})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn perda_sai_pelo_custo_da_origem(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto_com_saldo().await;
    // Destino ja tem 2 a 10.
    let corpo = json!({"tipo": "entrada", "numero": "9", "serie": "1", "chave": null,
        "emissao": "2026-12-01", "parceiro_id": a.fornecedor, "observacao": null,
        "conferencia": comum::conferencia("entrada"),
        "itens": [{"produto_id": p, "quantidade": "2", "valor_unitario": "10"}]});
    let (s, v) = a.req(Method::POST, "/notas", a.destino, Some(corpo)).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let t = a.enviar(json!([item(p, "4")])).await;
    // Justificativa sem falta e recusada.
    let (s, v) = a
        .receber(
            &t,
            json!({"itens": [recebido(&t, "4")], "justificativa_perda": "nada faltou"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "justificativa_perda");
    let (s, v) = a
        .receber(
            &t,
            json!({"itens": [recebido(&t, "3")], "justificativa_perda": "avaria"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        a.saldo(p, a.destino).await,
        Some(("5.0000".into(), "7.600000".into()))
    );
    let tempo = a
        .get(&format!("/produtos/{p}/linha-do-tempo"), a.destino)
        .await;
    let perda = tempo
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["tipo"] == "perda_transito")
        .unwrap();
    assert_eq!(perda["custo_unitario"], "6.000000");
    assert_eq!(perda["valor"], "6.00");
}

#[sqlx::test(migrations = "./migrations")]
async fn itens_tem_teto(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    let (s, v) = a
        .req(
            Method::POST,
            "/transferencias",
            a.origem,
            Some(json!({"destino_id": a.destino, "itens": vec![item(p, "1"); 501], "observacao": null})),
        )
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("itens"))
    );
}
