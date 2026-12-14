//! Situacao do fornecedor, condicoes comerciais, produtos fornecidos e bloqueio de entrada.
mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use comum::{auditados, chamar, criar_empresa_teste, criar_usuario_teste, fornecedor_ativo, login};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::atomic::{AtomicU32, Ordering};
use uuid::Uuid;

const SENHA: &str = "senha-forte-123";
const CNPJ_F: &str = "45723174000110";
const CNPJ_F2: &str = "11444777000161";
const CPF_CLIENTE: &str = "52998224725";
const TUDO: &[&str] = &[
    "produto.ver",
    "fornecedor.ver",
    "fornecedor.editar",
    "fornecedor.bloquear",
    "estoque.entrada",
    "estoque.saida",
];

struct Amb {
    pool: PgPool,
    app: Router,
    token: String,
    /// So `fornecedor.ver` e `fornecedor.editar`.
    editor: String,
    empresa: Uuid,
    filial: Uuid,
}

async fn ambiente(pool: &PgPool) -> Amb {
    let (empresa, filial) = criar_empresa_teste(pool, "11222333000181").await;
    criar_usuario_teste(pool, empresa, "a@x.com", SENHA, TUDO, None).await;
    criar_usuario_teste(
        pool,
        empresa,
        "e@x.com",
        SENHA,
        &["fornecedor.ver", "fornecedor.editar"],
        None,
    )
    .await;
    let app = app(Estado::novo(pool.clone()));
    let token = login(&app, "a@x.com", SENHA).await;
    let editor = login(&app, "e@x.com", SENHA).await;
    Amb {
        pool: pool.clone(),
        app,
        token,
        editor,
        empresa,
        filial,
    }
}

fn parceiro(doc: &str, fornecedor: bool, cliente: bool) -> Value {
    json!({"documento": doc, "nome": "Parceiro", "fornecedor": fornecedor, "cliente": cliente,
           "endereco": {}, "contatos": {}, "ativo": true})
}

impl Amb {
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

    async fn criar_parceiro(&self, corpo: Value) -> Uuid {
        let (s, v) = self.req(Method::POST, "/parceiros", Some(corpo)).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        v["id"].as_str().unwrap().parse().unwrap()
    }

    async fn situacao(
        &self,
        token: &str,
        id: Uuid,
        situacao: &str,
        motivo: Option<&str>,
    ) -> (StatusCode, Value) {
        chamar(
            &self.app,
            Method::POST,
            &format!("/parceiros/{id}/situacao"),
            Some(token),
            None,
            Some(json!({"situacao": situacao, "motivo": motivo})),
        )
        .await
    }

    async fn produto(&self, empresa: Uuid, codigo: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
             VALUES ($1, $2, 'Produto', 'UN', 'nenhum') RETURNING id",
        )
        .bind(empresa)
        .bind(codigo)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn nota(&self, tipo: &str, numero: &str, parceiro: Uuid) -> (StatusCode, Value) {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let codigo = format!("N{}", SEQ.fetch_add(1, Ordering::Relaxed));
        let produto = self.produto(self.empresa, &codigo).await;
        self.req(
            Method::POST,
            "/notas",
            Some(
                json!({"tipo": tipo, "numero": numero, "serie": "1", "chave": null,
                "emissao": "2026-12-01", "parceiro_id": parceiro, "observacao": null,
                "conferencia": comum::conferencia(tipo),
                "itens": [{"produto_id": produto, "quantidade": "1", "valor_unitario": "1"}]}),
            ),
        )
        .await
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn novo_fornecedor_em_homologacao(pool: PgPool) {
    let a = ambiente(&pool).await;
    let mut corpo = parceiro(CNPJ_F, true, false);
    corpo["prazo_entrega_dias"] = json!(10);
    corpo["prazo_pagamento_dias"] = json!(30);
    let (s, v) = a.req(Method::POST, "/parceiros", Some(corpo)).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["situacao"], "em_homologacao");
    assert_eq!(v["motivo_bloqueio"], Value::Null);
    assert_eq!(v["prazo_entrega_dias"], 10);
    assert_eq!(v["prazo_pagamento_dias"], 30);
    let id = v["id"].as_str().unwrap().to_owned();

    // PUT altera os prazos; fora de 0-365 e invalido.
    let mut corpo = parceiro(CNPJ_F, true, false);
    corpo["prazo_entrega_dias"] = json!(5);
    let (s, v) = a
        .req(
            Method::PUT,
            &format!("/parceiros/{id}"),
            Some(corpo.clone()),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["prazo_entrega_dias"], 5);
    assert_eq!(v["prazo_pagamento_dias"], Value::Null);
    for campo in ["prazo_entrega_dias", "prazo_pagamento_dias"] {
        for valor in [-1, 366] {
            let mut c = corpo.clone();
            c[campo] = json!(valor);
            let (s, v) = a
                .req(Method::PUT, &format!("/parceiros/{id}"), Some(c))
                .await;
            assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
            assert_eq!(v["campo"], campo);
        }
    }

    // Cliente nao tem situacao; filtro por situacao.
    let (_, c) = a
        .req(
            Method::POST,
            "/parceiros",
            Some(parceiro(CPF_CLIENTE, false, true)),
        )
        .await;
    assert_eq!(c["situacao"], Value::Null);
    let (_, l) = a
        .req(Method::GET, "/parceiros?situacao=em_homologacao", None)
        .await;
    assert_eq!(l.as_array().unwrap().len(), 1);
    assert_eq!(l[0]["id"], id.as_str());
    let (_, l) = a.req(Method::GET, "/parceiros?situacao=ativo", None).await;
    assert_eq!(l.as_array().unwrap().len(), 0);
    let (s, _) = a.req(Method::GET, "/parceiros?situacao=xyz", None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrations = "./migrations")]
async fn entrada_barrada_ate_homologar(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.criar_parceiro(parceiro(CNPJ_F, true, false)).await;
    let (s, v) = a.nota("entrada", "1", f).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["codigo"], "FORNECEDOR_INDISPONIVEL");
    assert_eq!(v["campo"], "parceiro_id");
    assert_eq!(auditados(&pool, "criar", Some("nota")).await, 0);
    let (s, v) = a.situacao(&a.token, f, "ativo", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["situacao"], "ativo");
    let (s, v) = a.nota("entrada", "1", f).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    // O helper comum cria e homologa.
    let f2 = fornecedor_ativo(&a.app, &a.token, "Outro", CNPJ_F2).await;
    let (s, v) = a.nota("entrada", "2", f2).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}

#[sqlx::test(migrations = "./migrations")]
async fn bloquear_exige_permissao_e_motivo(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = fornecedor_ativo(&a.app, &a.token, "F", CNPJ_F).await;
    let (s, _) = a.situacao(&a.editor, f, "bloqueado", Some("atraso")).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let longo = "x".repeat(501);
    for motivo in [None, Some("  "), Some(longo.as_str())] {
        let (s, v) = a.situacao(&a.token, f, "bloqueado", motivo).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert_eq!(v["campo"], "motivo");
    }
    let (s, v) = a.situacao(&a.token, f, "bloqueado", Some(" atraso ")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["situacao"], "bloqueado");
    assert_eq!(v["motivo_bloqueio"], "atraso");
    let (s, v) = a.nota("entrada", "1", f).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["codigo"], "FORNECEDOR_INDISPONIVEL");

    // Sair do bloqueio: nunca so com editar, e com motivo.
    for para in ["ativo", "inativo"] {
        let (s, _) = a.situacao(&a.editor, f, para, Some("ok")).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{para}");
    }
    let (s, v) = a.situacao(&a.token, f, "ativo", None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "motivo");
    let (s, v) = a.situacao(&a.token, f, "ativo", Some("regularizado")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["motivo_bloqueio"], Value::Null);
    let (s, v) = a.nota("entrada", "1", f).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(auditados(&pool, "situacao", Some("parceiro")).await, 3);
    let (antes, depois): (Value, Value) = sqlx::query_as(
        "SELECT antes, depois FROM auditoria WHERE acao = 'situacao' AND entidade = 'parceiro' \
         ORDER BY criado_em DESC, id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(antes, json!({"situacao": "bloqueado", "motivo": "atraso"}));
    assert_eq!(
        depois,
        json!({"situacao": "ativo", "motivo": "regularizado"})
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn transicao_invalida_conflito(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = fornecedor_ativo(&a.app, &a.token, "F", CNPJ_F).await;
    let (s, v) = a.situacao(&a.editor, f, "inativo", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = a.nota("entrada", "1", f).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["codigo"], "FORNECEDOR_INDISPONIVEL");
    for (para, motivo) in [
        ("bloqueado", Some("x")),
        ("inativo", None),
        ("em_homologacao", None),
    ] {
        let (s, v) = a.situacao(&a.token, f, para, motivo).await;
        assert_eq!(s, StatusCode::CONFLICT, "{para}: {v}");
        assert_eq!(v["campo"], "situacao");
    }
    let (s, _) = a.situacao(&a.token, Uuid::nil(), "ativo", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(auditados(&pool, "situacao", Some("parceiro")).await, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn cliente_nao_tem_situacao(pool: PgPool) {
    let a = ambiente(&pool).await;
    let c = a.criar_parceiro(parceiro(CPF_CLIENTE, false, true)).await;
    let (s, v) = a.situacao(&a.token, c, "ativo", None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "situacao");
    // Saida para cliente nao depende de situacao (estoque vem de uma entrada antes).
    let f = fornecedor_ativo(&a.app, &a.token, "F", CNPJ_F).await;
    let produto = a.produto(a.empresa, "S1").await;
    let corpo = |tipo: &str, numero: &str, p: Uuid| {
        json!({"tipo": tipo, "numero": numero, "serie": "1", "chave": null,
            "emissao": "2026-12-01", "parceiro_id": p, "observacao": null,
            "conferencia": comum::conferencia(tipo),
            "itens": [{"produto_id": produto, "quantidade": "1", "valor_unitario": "1"}]})
    };
    let (s, v) = a
        .req(Method::POST, "/notas", Some(corpo("entrada", "1", f)))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (s, v) = a
        .req(Method::POST, "/notas", Some(corpo("saida", "2", c)))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}

#[sqlx::test(migrations = "./migrations")]
async fn produtos_fornecidos_substitui(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.criar_parceiro(parceiro(CNPJ_F, true, false)).await;
    let p1 = a.produto(a.empresa, "A").await;
    let p2 = a.produto(a.empresa, "B").await;
    let (empresa_b, _) = criar_empresa_teste(&pool, CNPJ_F2).await;
    let p3 = a.produto(empresa_b, "C").await;
    let uri = format!("/parceiros/{f}/produtos");

    let (s, v) = a.req(Method::PUT, &uri, Some(json!([p1, p2, p1]))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let (_, v) = a.req(Method::GET, &uri, None).await;
    assert_eq!(v.as_array().unwrap().len(), 2);
    let (s, v) = a.req(Method::PUT, &uri, Some(json!([p2]))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let (_, v) = a.req(Method::GET, &uri, None).await;
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["id"], p2.to_string());

    // Produto de outra empresa, lista grande demais e parceiro so cliente.
    let (s, v) = a.req(Method::PUT, &uri, Some(json!([p2, p3]))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "produtos");
    let muitos: Vec<Uuid> = (0..1001).map(Uuid::from_u128).collect();
    let (s, v) = a.req(Method::PUT, &uri, Some(json!(muitos))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "produtos");
    let c = a.criar_parceiro(parceiro(CPF_CLIENTE, false, true)).await;
    let (s, v) = a
        .req(
            Method::PUT,
            &format!("/parceiros/{c}/produtos"),
            Some(json!([p1])),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "produtos");
    // Editar o conjunto e global.
    let (s, _) = chamar(
        &a.app,
        Method::PUT,
        &uri,
        Some(&a.editor),
        None,
        Some(json!([])),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = a.req(Method::GET, &uri, None).await;
    assert_eq!(v, json!([]));

    assert_eq!(
        auditados(&pool, "atualizar", Some("produto_fornecedor")).await,
        3
    );
    let (antes, depois): (Value, Value) = sqlx::query_as(
        "SELECT antes, depois FROM auditoria WHERE entidade = 'produto_fornecedor' \
         ORDER BY id LIMIT 1 OFFSET 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut ambos = vec![p1.to_string(), p2.to_string()];
    ambos.sort();
    assert_eq!(antes, json!({ "produtos": ambos }));
    assert_eq!(depois, json!({ "produtos": [p2] }));
}

#[sqlx::test(migrations = "./migrations")]
async fn situacao_auditada(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = fornecedor_ativo(&a.app, &a.token, "F", CNPJ_F).await;
    let (entidade_id, antes, depois): (String, Value, Value) = sqlx::query_as(
        "SELECT entidade_id, antes, depois FROM auditoria \
         WHERE acao = 'situacao' AND entidade = 'parceiro'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(entidade_id, f.to_string());
    assert_eq!(antes, json!({"situacao": "em_homologacao", "motivo": null}));
    assert_eq!(depois, json!({"situacao": "ativo", "motivo": null}));
}
