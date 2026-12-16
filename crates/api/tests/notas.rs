//! Notas de entrada e saida (so registro), lote, serie e estorno.
mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use comum::{chamar, criar_empresa_teste, criar_usuario_teste, login};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-forte-123";
const CNPJ_FORNECEDOR: &str = "45723174000110";
const CPF_CLIENTE: &str = "52998224725";
const CHAVE: &str = "35200714200166000187550010000000071000000077";
const TUDO: &[&str] = &[
    "produto.ver",
    "fornecedor.ver",
    "estoque.entrada",
    "estoque.saida",
    "estoque.ajustar",
];

struct Amb {
    pool: PgPool,
    app: Router,
    token: String,
    empresa: Uuid,
    filial: Uuid,
    fornecedor: Uuid,
    cliente: Uuid,
}

async fn ambiente(pool: &PgPool) -> Amb {
    let (empresa, filial) = criar_empresa_teste(pool, "11222333000181").await;
    criar_usuario_teste(pool, empresa, "a@x.com", SENHA, TUDO, None).await;
    let app = app(Estado::novo(pool.clone()));
    let token = login(&app, "a@x.com", SENHA).await;
    let fornecedor = parceiro(pool, empresa, CNPJ_FORNECEDOR, true, false).await;
    let cliente = parceiro(pool, empresa, CPF_CLIENTE, false, true).await;
    Amb {
        pool: pool.clone(),
        app,
        token,
        empresa,
        filial,
        fornecedor,
        cliente,
    }
}

async fn parceiro(
    pool: &PgPool,
    empresa: Uuid,
    doc: &str,
    fornecedor: bool,
    cliente: bool,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, cliente, \
                               situacao_fornecedor) \
         VALUES ($1, $2, CASE WHEN length($2) = 11 THEN 'cpf' ELSE 'cnpj' END, 'Parceiro', $3, $4, \
                 CASE WHEN $3 THEN 'ativo' END) \
         RETURNING id",
    )
    .bind(empresa)
    .bind(doc)
    .bind(fornecedor)
    .bind(cliente)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn criar_filial(pool: &PgPool, empresa: Uuid, cnpj: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, 'Loja', $2) RETURNING id",
    )
    .bind(empresa)
    .bind(cnpj)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn item(produto: Uuid, q: &str, v: &str) -> Value {
    json!({"produto_id": produto, "quantidade": q, "valor_unitario": v})
}

fn nota(tipo: &str, numero: &str, parceiro: Uuid, itens: Vec<Value>) -> Value {
    json!({"tipo": tipo, "numero": numero, "serie": "1", "chave": null, "emissao": "2026-12-01",
           "parceiro_id": parceiro, "observacao": null, "itens": Value::Array(itens),
           "conferencia": comum::conferencia(tipo)})
}

impl Amb {
    async fn produto(&self, codigo: &str, unidade: &str, rastreio: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
             VALUES ($1, $2, 'Produto ' || $2, $3, $4) RETURNING id",
        )
        .bind(self.empresa)
        .bind(codigo)
        .bind(unidade)
        .bind(rastreio)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn req_em(
        &self,
        m: Method,
        uri: &str,
        filial: Option<Uuid>,
        corpo: Option<Value>,
    ) -> (StatusCode, Value) {
        chamar(&self.app, m, uri, Some(&self.token), filial, corpo).await
    }

    async fn post(&self, corpo: Value) -> (StatusCode, Value) {
        self.req_em(Method::POST, "/notas", Some(self.filial), Some(corpo))
            .await
    }

    async fn criar(&self, corpo: Value) -> Value {
        let (s, v) = self.post(corpo).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        v
    }

    async fn entrada(&self, numero: &str, itens: Vec<Value>) -> Value {
        self.criar(nota("entrada", numero, self.fornecedor, itens))
            .await
    }

    async fn estornar(&self, id: &Value, justificativa: &str) -> (StatusCode, Value) {
        let id = id.as_str().unwrap();
        self.req_em(
            Method::POST,
            &format!("/notas/{id}/estornar"),
            Some(self.filial),
            Some(json!({ "justificativa": justificativa })),
        )
        .await
    }

    async fn saldo(&self, filial: Uuid, produto: Uuid) -> (Decimal, Decimal) {
        sqlx::query_as(
            "SELECT quantidade, custo_medio FROM saldo WHERE filial_id = $1 AND produto_id = $2",
        )
        .bind(filial)
        .bind(produto)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
        .unwrap_or_default()
    }

    async fn contar(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    async fn situacao_serie(&self, numero: &str) -> (String, Option<Uuid>) {
        sqlx::query_as("SELECT situacao, filial_id FROM serie WHERE numero = $1")
            .bind(numero)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

fn erro(s: StatusCode, v: &Value) -> (StatusCode, &str, Option<&str>) {
    (s, v["codigo"].as_str().unwrap_or(""), v["campo"].as_str())
}

const INVALIDO: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;

#[sqlx::test(migrations = "./migrations")]
async fn entrada_gera_saldo_e_custo(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let v = a.entrada("1", vec![item(p, "10", "5.00")]).await;
    assert_eq!(v["total"], "50.00");
    assert_eq!(v["tipo"], "entrada");
    assert_eq!(v["parceiro_nome"], "Parceiro");
    assert_eq!(v["estornada"], false);
    assert_eq!(v["itens"][0]["custo_unitario"], "5.000000");
    assert_eq!(v["itens"][0]["produto_descricao"], "Produto P1");
    a.entrada("2", vec![item(p, "10", "7.00")]).await;
    assert_eq!(a.saldo(a.filial, p).await, (dec!(20), dec!(6)));
    let custo: String = sqlx::query_scalar("SELECT custo_medio::text FROM saldo")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(custo, "6.000000");
    let id = v["id"].as_str().unwrap();
    let (s, g) = a
        .req_em(Method::GET, &format!("/notas/{id}"), Some(a.filial), None)
        .await;
    assert_eq!((s, &g), (StatusCode::OK, &v));
    let auditados = a
        .contar("SELECT count(*) FROM auditoria WHERE entidade = 'nota' AND acao = 'criar'")
        .await;
    assert_eq!(auditados, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn total_arredonda_cada_item(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "KG", "nenhum").await;
    let q = a.produto("P2", "UN", "nenhum").await;
    // 0.333 * 1.005 = 0.334665 -> 0.33; 1 * 0.125 -> 0.13 (meio para longe do zero).
    let v = a
        .entrada("1", vec![item(p, "0.333", "1.005"), item(q, "1", "0.125")])
        .await;
    assert_eq!(v["total"], "0.46");
}

#[sqlx::test(migrations = "./migrations")]
async fn saida_sem_saldo_422(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let (s, v) = a
        .post(nota("saida", "1", a.cliente, vec![item(p, "1", "9")]))
        .await;
    assert_eq!(
        erro(s, &v),
        (
            INVALIDO,
            "ESTOQUE_SALDO_INSUFICIENTE",
            Some("itens[0].quantidade")
        )
    );
    assert_eq!(a.contar("SELECT count(*) FROM nota").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn saida_parcial_sem_saldo_nao_grava_nada(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let q = a.produto("P2", "UN", "nenhum").await;
    a.entrada("1", vec![item(p, "10", "5")]).await;
    let itens = vec![item(p, "2", "9"), item(q, "1", "9")];
    let (s, v) = a.post(nota("saida", "1", a.cliente, itens)).await;
    assert_eq!(
        erro(s, &v),
        (
            INVALIDO,
            "ESTOQUE_SALDO_INSUFICIENTE",
            Some("itens[1].quantidade")
        )
    );
    for sql in [
        "SELECT count(*) FROM nota WHERE tipo = 'saida'",
        "SELECT count(*) FROM movimentacao WHERE tipo = 'saida'",
        "SELECT count(*) FROM nota_item i JOIN nota n ON n.id = i.nota_id WHERE n.tipo = 'saida'",
    ] {
        assert_eq!(a.contar(sql).await, 0, "{sql}");
    }
    assert_eq!(a.saldo(a.filial, p).await.0, dec!(10));
}

#[sqlx::test(migrations = "./migrations")]
async fn total_que_estoura_aponta_item(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "KG", "nenhum").await;
    let grande = item(p, "99999999999999", "999999999999");
    let itens = vec![grande.clone(); 2];
    let (s, v) = a.post(nota("entrada", "1", a.fornecedor, itens)).await;
    let (s, codigo, campo) = erro(s, &v);
    assert_eq!((s, codigo), (INVALIDO, "DADOS_INVALIDOS"));
    assert!(
        campo.is_some_and(|c| c.starts_with("itens[") && c.ends_with("].quantidade")),
        "{v}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn nota_item_aponta_movimentacao(pool: PgPool) {
    let a = ambiente(&pool).await;
    let existe: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'nota_item'::regclass \
         AND confrelid = 'movimentacao'::regclass AND contype = 'f')",
    )
    .fetch_one(&a.pool)
    .await
    .unwrap();
    assert!(existe);
}

#[sqlx::test(migrations = "./migrations")]
async fn saida_usa_custo_medio(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    a.entrada("1", vec![item(p, "10", "5.00")]).await;
    a.entrada("2", vec![item(p, "10", "7.00")]).await;
    let v = a
        .criar(nota("saida", "1", a.cliente, vec![item(p, "5", "9.90")]))
        .await;
    assert_eq!(v["itens"][0]["custo_unitario"], "6.000000");
    assert_eq!(v["itens"][0]["valor_unitario"], "9.900000");
    assert_eq!(v["total"], "49.50");
    assert_eq!(a.saldo(a.filial, p).await, (dec!(15), dec!(6)));
}

#[sqlx::test(migrations = "./migrations")]
async fn quantidade_fracionada_em_un_aponta_item(pool: PgPool) {
    let a = ambiente(&pool).await;
    let kg = a.produto("P1", "KG", "nenhum").await;
    let un = a.produto("P2", "UN", "nenhum").await;
    let (s, v) = a
        .post(nota(
            "entrada",
            "1",
            a.fornecedor,
            vec![item(un, "1.5", "1")],
        ))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].quantidade"))
    );
    // O indice e o da requisicao, mesmo com itens reordenados internamente.
    let itens = vec![item(kg, "1.5", "1"), item(un, "0", "1")];
    let (s, v) = a.post(nota("entrada", "1", a.fornecedor, itens)).await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[1].quantidade"))
    );
    let (s, v) = a
        .post(nota(
            "entrada",
            "1",
            a.fornecedor,
            vec![item(kg, "1", "-1")],
        ))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].valor_unitario"))
    );
    let (s, v) = a.post(nota("entrada", "1", a.fornecedor, vec![])).await;
    assert_eq!(erro(s, &v), (INVALIDO, "DADOS_INVALIDOS", Some("itens")));
    assert_eq!(a.contar("SELECT count(*) FROM nota").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn parceiro_cliente_nao_recebe_entrada(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let (s, v) = a
        .post(nota("entrada", "1", a.cliente, vec![item(p, "1", "1")]))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("parceiro_id"))
    );
    let (s, v) = a
        .post(nota("saida", "1", a.fornecedor, vec![item(p, "1", "1")]))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("parceiro_id"))
    );
    sqlx::query("UPDATE parceiro SET ativo = false WHERE id = $1")
        .bind(a.fornecedor)
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = a
        .post(nota("entrada", "1", a.fornecedor, vec![item(p, "1", "1")]))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("parceiro_id"))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn chave_invalida_campo_chave(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let mut n = nota("entrada", "1", a.fornecedor, vec![item(p, "1", "1")]);
    n["chave"] = json!("35200714200166000187550010000000071000000078");
    let (s, v) = a.post(n.clone()).await;
    assert_eq!(erro(s, &v), (INVALIDO, "DADOS_INVALIDOS", Some("chave")));
    n["chave"] = json!(CHAVE);
    assert_eq!(a.criar(n).await["chave"], CHAVE);
}

#[sqlx::test(migrations = "./migrations")]
async fn nota_duplicada_conflito(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let mut n = nota("entrada", "1", a.fornecedor, vec![item(p, "1", "1")]);
    n["chave"] = json!(CHAVE);
    a.criar(n.clone()).await;
    n["chave"] = json!(null);
    let (s, v) = a.post(n.clone()).await;
    assert_eq!(
        erro(s, &v),
        (StatusCode::CONFLICT, "CONFLITO", Some("numero"))
    );
    n["numero"] = json!("2");
    n["chave"] = json!(CHAVE);
    let (s, v) = a.post(n).await;
    assert_eq!(
        erro(s, &v),
        (StatusCode::CONFLICT, "CONFLITO", Some("chave"))
    );
    assert_eq!(a.saldo(a.filial, p).await.0, dec!(1));
}

#[sqlx::test(migrations = "./migrations")]
async fn lote_criado_e_reusado(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "lote").await;
    let com_lote = |q: &str| {
        let mut i = item(p, q, "2");
        i["lote"] = json!({"codigo": " L1 ", "validade": "2027-01-31"});
        i
    };
    let v = a.entrada("1", vec![com_lote("3")]).await;
    assert_eq!(v["itens"][0]["lote_codigo"], "L1");
    assert_eq!(v["itens"][0]["validade"], "2027-01-31");
    a.entrada("2", vec![com_lote("4")]).await;
    assert_eq!(a.contar("SELECT count(*) FROM lote").await, 1);
    let (lote, q): (Uuid, Decimal) = sqlx::query_as("SELECT lote_id, quantidade FROM saldo_lote")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(q, dec!(7));

    let (s, v) = a
        .post(nota("entrada", "3", a.fornecedor, vec![item(p, "1", "1")]))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].lote"))
    );
    let (s, v) = a
        .post(nota("saida", "1", a.cliente, vec![item(p, "1", "1")]))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].lote_id"))
    );
    let mut i = item(p, "1", "1");
    i["lote_id"] = json!(Uuid::from_u128(1));
    let (s, v) = a.post(nota("saida", "1", a.cliente, vec![i.clone()])).await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].lote_id"))
    );
    i["lote_id"] = json!(lote);
    i["quantidade"] = json!("8");
    let (s, v) = a.post(nota("saida", "1", a.cliente, vec![i.clone()])).await;
    assert_eq!(
        erro(s, &v),
        (
            INVALIDO,
            "ESTOQUE_SALDO_INSUFICIENTE",
            Some("itens[0].quantidade")
        )
    );
    i["quantidade"] = json!("7");
    let v = a.criar(nota("saida", "1", a.cliente, vec![i])).await;
    assert_eq!(v["itens"][0]["lote_codigo"], "L1");

    // Lote reusado com validade diferente da gravada e recusado.
    let mut outra = com_lote("1");
    outra["lote"]["validade"] = json!("2027-02-28");
    let (s, v) = a
        .post(nota("entrada", "4", a.fornecedor, vec![outra.clone()]))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].lote"))
    );
    // Mesmo codigo novo com validades diferentes na mesma nota.
    let mut novo = com_lote("1");
    novo["lote"] = json!({"codigo": "L2", "validade": "2027-01-31"});
    let mut novo2 = novo.clone();
    novo2["lote"]["validade"] = json!("2027-03-31");
    let (s, v) = a
        .post(nota("entrada", "4", a.fornecedor, vec![novo, novo2]))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[1].lote"))
    );
    // Sem validade, reusa o lote como esta.
    outra["lote"]["validade"] = json!(null);
    let v = a.entrada("4", vec![outra]).await;
    assert_eq!(v["itens"][0]["validade"], "2027-01-31");
    assert_eq!(a.contar("SELECT count(*) FROM lote").await, 1);

    // Produto sem rastreio recusa lote.
    let n = a.produto("P2", "UN", "nenhum").await;
    let mut i = item(n, "1", "1");
    i["lote"] = json!({"codigo": "X", "validade": null});
    let (s, v) = a.post(nota("entrada", "9", a.fornecedor, vec![i])).await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].lote"))
    );
}

fn com_series(produto: Uuid, series: &[&str]) -> Value {
    let mut i = item(produto, &series.len().to_string(), "10");
    i["series"] = json!(series);
    i
}

#[sqlx::test(migrations = "./migrations")]
async fn serie_duplicada_conflito(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "serie").await;
    let v = a.entrada("1", vec![com_series(p, &["S2", "S1"])]).await;
    assert_eq!(v["itens"][0]["series"], json!(["S1", "S2"]));
    let (s, v) = a
        .post(nota(
            "entrada",
            "2",
            a.fornecedor,
            vec![com_series(p, &["S3", "S2"])],
        ))
        .await;
    assert_eq!(
        erro(s, &v),
        (StatusCode::CONFLICT, "CONFLITO", Some("itens[0].series"))
    );
    let (s, v) = a
        .post(nota(
            "entrada",
            "2",
            a.fornecedor,
            vec![com_series(p, &["S4", " S4"])],
        ))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].series"))
    );
    let mut i = com_series(p, &["S5"]);
    i["quantidade"] = json!("2");
    let (s, v) = a.post(nota("entrada", "2", a.fornecedor, vec![i])).await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].series"))
    );
    let n = a.produto("P2", "UN", "nenhum").await;
    let (s, v) = a
        .post(nota(
            "entrada",
            "2",
            a.fornecedor,
            vec![item(n, "1", "1"), com_series(n, &["X"])],
        ))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[1].series"))
    );
    assert_eq!(a.contar("SELECT count(*) FROM serie").await, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn serie_fora_da_filial_na_saida(pool: PgPool) {
    let a = ambiente(&pool).await;
    let outra = criar_filial(&pool, a.empresa, CNPJ_FORNECEDOR).await;
    let p = a.produto("P1", "UN", "serie").await;
    a.entrada("1", vec![com_series(p, &["S1", "S2"])]).await;
    let (s, v) = a
        .req_em(
            Method::POST,
            "/notas",
            Some(outra),
            Some(nota("saida", "1", a.cliente, vec![com_series(p, &["S1"])])),
        )
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].series"))
    );
    let (s, v) = a
        .post(nota("saida", "1", a.cliente, vec![com_series(p, &["S9"])]))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].series"))
    );
    a.criar(nota("saida", "1", a.cliente, vec![com_series(p, &["S1"])]))
        .await;
    assert_eq!(a.situacao_serie("S1").await.0, "baixada");
    assert_eq!(
        a.situacao_serie("S2").await,
        ("em_estoque".into(), Some(a.filial))
    );
    // Serie baixada pode voltar por nova entrada (devolucao, por exemplo).
    a.entrada("2", vec![com_series(p, &["S1"])]).await;
    assert_eq!(a.situacao_serie("S1").await.0, "em_estoque");
    assert_eq!(a.saldo(a.filial, p).await.0, dec!(2));
}

#[sqlx::test(migrations = "./migrations")]
async fn estorno_de_entrada_e_dupla_tentativa(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let s1 = a.produto("P2", "UN", "serie").await;
    a.entrada("1", vec![item(p, "10", "7")]).await;
    let v = a
        .entrada("2", vec![item(p, "10", "5"), com_series(s1, &["S1"])])
        .await;
    let (s, e) = a.estornar(&v["id"], "  ").await;
    assert_eq!(
        erro(s, &e),
        (INVALIDO, "DADOS_INVALIDOS", Some("justificativa"))
    );
    let (s, e) = a.estornar(&v["id"], "Nota lancada em duplicidade").await;
    assert_eq!(s, StatusCode::OK, "{e}");
    assert_eq!(e["estornada"], true);
    assert_eq!(e["itens"], v["itens"]);
    // Estorno desfaz a contribuicao ao custo medio.
    assert_eq!(a.saldo(a.filial, p).await, (dec!(10), dec!(7)));
    assert_eq!(a.saldo(a.filial, s1).await.0, dec!(0));
    assert_eq!(a.situacao_serie("S1").await.0, "baixada");
    let estornos = a
        .contar(
            "SELECT count(*) FROM movimentacao WHERE tipo = 'estorno' AND estorna_id IS NOT NULL \
             AND nota_id IS NOT NULL AND justificativa = 'Nota lancada em duplicidade'",
        )
        .await;
    assert_eq!(estornos, 2);
    let (s, e) = a.estornar(&v["id"], "De novo").await;
    assert_eq!(erro(s, &e), (StatusCode::CONFLICT, "CONFLITO", None));
    let auditados = a
        .contar("SELECT count(*) FROM auditoria WHERE entidade = 'nota' AND acao = 'estornar'")
        .await;
    assert_eq!(auditados, 1);
    let (antes, depois): (Value, Value) = sqlx::query_as(
        "SELECT antes, depois FROM auditoria WHERE entidade = 'nota' AND acao = 'estornar'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (&antes["estornada"], &depois["estornada"]),
        (&json!(false), &json!(true))
    );
    let (s, _) = a
        .estornar(&json!(Uuid::from_u128(1).to_string()), "x")
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn estorno_de_saida_devolve_saldo_e_series(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "serie").await;
    a.entrada("1", vec![com_series(p, &["S1", "S2"])]).await;
    let v = a
        .criar(nota("saida", "1", a.cliente, vec![com_series(p, &["S1"])]))
        .await;
    let (s, e) = a.estornar(&v["id"], "Venda cancelada").await;
    assert_eq!(s, StatusCode::OK, "{e}");
    assert_eq!(a.saldo(a.filial, p).await, (dec!(2), dec!(10)));
    assert_eq!(
        a.situacao_serie("S1").await,
        ("em_estoque".into(), Some(a.filial))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn estorno_sem_saldo_422(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let v = a.entrada("1", vec![item(p, "10", "5")]).await;
    a.criar(nota("saida", "1", a.cliente, vec![item(p, "5", "9")]))
        .await;
    let (s, e) = a.estornar(&v["id"], "Erro").await;
    assert_eq!(erro(s, &e).1, "ESTOQUE_SALDO_INSUFICIENTE");
    assert_eq!(s, INVALIDO);
    assert_eq!(
        a.contar("SELECT count(*) FROM nota WHERE estornada").await,
        0
    );

    // Serie ja vendida: o saldo do produto pode bastar, mas a serie nao esta em estoque.
    let q = a.produto("P2", "UN", "serie").await;
    let v = a.entrada("2", vec![com_series(q, &["A"])]).await;
    a.entrada("3", vec![com_series(q, &["B"])]).await;
    a.criar(nota("saida", "2", a.cliente, vec![com_series(q, &["A"])]))
        .await;
    let (s, e) = a.estornar(&v["id"], "Erro").await;
    assert_eq!((s, erro(s, &e).1), (INVALIDO, "ESTOQUE_SALDO_INSUFICIENTE"));
    assert_eq!(a.situacao_serie("B").await.0, "em_estoque");
}

#[sqlx::test(migrations = "./migrations")]
async fn produto_de_outra_empresa_no_item(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (outra, _) = criar_empresa_teste(&pool, "45723174000110").await;
    let alheio: Uuid = sqlx::query_scalar(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade) \
         VALUES ($1, 'X', 'X', 'UN') RETURNING id",
    )
    .bind(outra)
    .fetch_one(&pool)
    .await
    .unwrap();
    let p = a.produto("P1", "UN", "nenhum").await;
    let itens = vec![item(p, "1", "1"), item(alheio, "1", "1")];
    let (s, v) = a.post(nota("entrada", "1", a.fornecedor, itens)).await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[1].produto_id"))
    );
    sqlx::query("UPDATE produto SET ativo = false WHERE id = $1")
        .bind(p)
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = a
        .post(nota("entrada", "1", a.fornecedor, vec![item(p, "1", "1")]))
        .await;
    assert_eq!(
        erro(s, &v),
        (INVALIDO, "DADOS_INVALIDOS", Some("itens[0].produto_id"))
    );
    assert_eq!(a.contar("SELECT count(*) FROM nota").await, 0);
    assert_eq!(a.contar("SELECT count(*) FROM movimentacao").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_filial_ativa_422(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let n = nota("entrada", "1", a.fornecedor, vec![item(p, "1", "1")]);
    let (s, v) = a.req_em(Method::POST, "/notas", None, Some(n)).await;
    assert_eq!(erro(s, &v), (INVALIDO, "FILIAL_OBRIGATORIA", None));
    let (s, v) = a.req_em(Method::GET, "/notas", None, None).await;
    assert_eq!(erro(s, &v), (INVALIDO, "FILIAL_OBRIGATORIA", None));
}

#[sqlx::test(migrations = "./migrations")]
async fn permissao_conforme_tipo(pool: PgPool) {
    let a = ambiente(&pool).await;
    criar_usuario_teste(
        &pool,
        a.empresa,
        "e@x.com",
        SENHA,
        &["estoque.entrada"],
        None,
    )
    .await;
    let token = login(&a.app, "e@x.com", SENHA).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let post = |n: Value| {
        chamar(
            &a.app,
            Method::POST,
            "/notas",
            Some(&token),
            Some(a.filial),
            Some(n),
        )
    };
    let (s, v) = post(nota("entrada", "1", a.fornecedor, vec![item(p, "2", "1")])).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (s, _) = post(nota("saida", "1", a.cliente, vec![item(p, "1", "1")])).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let id = v["id"].as_str().unwrap();
    let uri = format!("/notas/{id}/estornar");
    let corpo = Some(json!({"justificativa": "x"}));
    let (s, _) = chamar(
        &a.app,
        Method::POST,
        &uri,
        Some(&token),
        Some(a.filial),
        corpo,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = chamar(
        &a.app,
        Method::GET,
        "/notas",
        Some(&token),
        Some(a.filial),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn paginacao_de_notas(pool: PgPool) {
    let a = ambiente(&pool).await;
    let outra = criar_filial(&pool, a.empresa, CNPJ_FORNECEDOR).await;
    let p = a.produto("P1", "UN", "nenhum").await;
    let mut ids = Vec::new();
    for n in ["1", "2", "3"] {
        ids.push(a.entrada(n, vec![item(p, "1", "1")]).await["id"].clone());
    }
    let s = a
        .criar(nota("saida", "1", a.cliente, vec![item(p, "1", "1")]))
        .await;
    let (st, _) = a
        .req_em(
            Method::POST,
            "/notas",
            Some(outra),
            Some(nota("entrada", "9", a.fornecedor, vec![item(p, "1", "1")])),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let a = &a;
    let listar = |q: String| async move {
        let (st, v) = a
            .req_em(Method::GET, &format!("/notas{q}"), Some(a.filial), None)
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let ids: Vec<Value> = v["itens"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].clone())
            .collect();
        (ids, v["proximo"].clone())
    };
    let (todas, proximo) = listar(String::new()).await;
    assert_eq!(
        todas,
        vec![
            s["id"].clone(),
            ids[2].clone(),
            ids[1].clone(),
            ids[0].clone()
        ]
    );
    assert!(proximo.is_null());
    let (pagina, proximo) = listar("?tipo=entrada&limite=2".into()).await;
    assert_eq!(pagina, vec![ids[2].clone(), ids[1].clone()]);
    assert_eq!(proximo, ids[1]);
    let cursor = proximo.as_str().unwrap();
    let (pagina, proximo) = listar(format!("?tipo=entrada&limite=2&antes_de_id={cursor}")).await;
    assert_eq!((pagina, proximo), (vec![ids[0].clone()], Value::Null));
    let (pagina, _) = listar("?de=2026-12-02".into()).await;
    assert_eq!(pagina, Vec::<Value>::new());
    let (pagina, _) = listar("?de=2026-12-01&ate=2026-12-01&tipo=saida".into()).await;
    assert_eq!(pagina, vec![s["id"].clone()]);
    // Nota de outra filial nao aparece nem por id.
    let (st, v) = a.req_em(Method::GET, "/notas", Some(outra), None).await;
    assert_eq!(
        (st, v["itens"].as_array().unwrap().len()),
        (StatusCode::OK, 1)
    );
    let id = ids[0].as_str().unwrap();
    let (st, _) = a
        .req_em(Method::GET, &format!("/notas/{id}"), Some(outra), None)
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn campos_unicos_existem(pool: PgPool) {
    for (restricao, _) in api::erro::CAMPOS_UNICOS {
        let existe: bool =
            // Restricao ou indice unico (ex.: `lower(email)` so cabe em indice).
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = $1) \
                 OR EXISTS (SELECT 1 FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
                            WHERE c.relname = $1 AND i.indisunique)",
            )
                .bind(restricao)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(existe, "{restricao}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn itens_e_series_tem_teto(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "UN", "serie").await;
    let muitos = vec![item(p, "1", "1"); 501];
    let (s, v) = a.post(nota("entrada", "1", a.fornecedor, muitos)).await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("itens"))
    );
    let series: Vec<String> = (0..1001).map(|i| format!("S{i}")).collect();
    let mut it = item(p, "1001", "1");
    it["series"] = json!(series);
    let (s, v) = a.post(nota("entrada", "1", a.fornecedor, vec![it])).await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("itens[0].series"))
    );
}
