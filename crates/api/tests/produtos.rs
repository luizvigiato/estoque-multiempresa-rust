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
const EAN: &str = "7891000100103";
const CNPJ_A: &str = "45723174000110";
const CPF: &str = "52998224725";
const TUDO: &[&str] = &[
    "produto.ver",
    "produto.editar",
    "fornecedor.ver",
    "fornecedor.editar",
];

struct Amb {
    app: Router,
    token: String,
    empresa: Uuid,
    filial: Uuid,
}

async fn ambiente(pool: &PgPool) -> Amb {
    let (empresa, filial) = criar_empresa_teste(pool, "11222333000181").await;
    criar_usuario_teste(pool, empresa, "a@x.com", SENHA, TUDO, None).await;
    let app = app(Estado::novo(pool.clone()));
    let token = login(&app, "a@x.com", SENHA).await;
    Amb {
        app,
        token,
        empresa,
        filial,
    }
}

fn produto(codigo: &str, descricao: &str) -> Value {
    json!({"codigo": codigo, "ean": null, "descricao": descricao, "unidade": "UN", "ncm": null,
           "categoria": null, "fornecedor_principal_id": null, "rastreio": "nenhum", "ativo": true})
}

fn parceiro(doc: &str, fornecedor: bool, cliente: bool) -> Value {
    json!({"documento": doc, "nome": "Parceiro", "fornecedor": fornecedor, "cliente": cliente,
           "endereco": {}, "contatos": {}, "ativo": true})
}

impl Amb {
    async fn req(
        &self,
        m: Method,
        uri: &str,
        filial: bool,
        corpo: Option<Value>,
    ) -> (StatusCode, Value) {
        let f = filial.then_some(self.filial);
        chamar(&self.app, m, uri, Some(&self.token), f, corpo).await
    }

    async fn criar_produto(&self, corpo: Value) -> Value {
        let (s, v) = self
            .req(Method::POST, "/produtos", false, Some(corpo))
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        v
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn cria_lista_e_busca_produto(pool: PgPool) {
    let a = ambiente(&pool).await;
    let mut p = produto("P1", "Parafuso sextavado");
    p["ean"] = json!("7891000100103");
    p["ncm"] = json!("7318.15.00");
    let v = a.criar_produto(p).await;
    assert_eq!(v["ean"], EAN);
    assert_eq!(v["ncm"], "73181500");
    a.criar_produto(produto("P2", "Porca")).await;
    let id = v["id"].as_str().unwrap();
    let (s, v) = a
        .req(Method::GET, &format!("/produtos/{id}"), false, None)
        .await;
    assert_eq!((s, v["codigo"].as_str()), (StatusCode::OK, Some("P1")));
    for (q, esperado) in [
        ("?busca=sextav", 1),
        (&format!("?busca={EAN}"), 1),
        ("?busca=p", 2),
        ("?apos_codigo=P1", 1),
        ("?limite=1", 1),
    ] {
        let (s, v) = a
            .req(Method::GET, &format!("/produtos{q}"), false, None)
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(v.as_array().unwrap().len(), esperado, "{q}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn busca_trata_metacaracteres_como_literais(pool: PgPool) {
    let a = ambiente(&pool).await;
    a.criar_produto(produto("P1", "Tinta 50% acrilica")).await;
    a.criar_produto(produto("P2", "Cabo flexivel")).await;
    a.criar_produto(produto("P3", "Fita_isolante")).await;
    for (q, esperado) in [("50%25", 1), ("%25", 1), ("_", 1), ("a_i", 1), ("%5C", 0)] {
        let (_, v) = a
            .req(Method::GET, &format!("/produtos?busca={q}"), false, None)
            .await;
        assert_eq!(v.as_array().unwrap().len(), esperado, "{q}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn ean_invalido_aponta_campo(pool: PgPool) {
    let a = ambiente(&pool).await;
    for (campo, valor) in [
        ("ean", "7891000100104"),
        ("ncm", "123"),
        ("codigo", "  "),
        ("descricao", ""),
    ] {
        let mut p = produto("P1", "Item");
        p[campo] = json!(valor);
        let (s, v) = a.req(Method::POST, "/produtos", false, Some(p)).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{campo}");
        assert_eq!(v["campo"], campo);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn codigo_duplicado_conflito(pool: PgPool) {
    let a = ambiente(&pool).await;
    a.criar_produto(produto("P1", "Item")).await;
    let (s, v) = a
        .req(
            Method::POST,
            "/produtos",
            false,
            Some(produto("P1", "Outro")),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["campo"], "codigo");
}

#[sqlx::test(migrations = "./migrations")]
async fn fornecedor_principal_precisa_ser_fornecedor(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (_, cliente) = a
        .req(
            Method::POST,
            "/parceiros",
            false,
            Some(parceiro(CPF, false, true)),
        )
        .await;
    let (_, forn) = a
        .req(
            Method::POST,
            "/parceiros",
            false,
            Some(parceiro(CNPJ_A, true, false)),
        )
        .await;
    let mut p = produto("P1", "Item");
    p["fornecedor_principal_id"] = cliente["id"].clone();
    let (s, v) = a
        .req(Method::POST, "/produtos", false, Some(p.clone()))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "fornecedor_principal_id");
    p["fornecedor_principal_id"] = json!(Uuid::from_u128(0x1234));
    let (s, _) = a
        .req(Method::POST, "/produtos", false, Some(p.clone()))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    p["fornecedor_principal_id"] = forn["id"].clone();
    a.criar_produto(p).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn dados_de_outra_empresa_nao_vazam(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (emp_b, _) = criar_empresa_teste(&pool, "45723174000110").await;
    criar_usuario_teste(&pool, emp_b, "b@x.com", SENHA, TUDO, None).await;
    let tb = comum::login_em(&a.app, "45723174000110", "b@x.com", SENHA).await;
    let (s, pb) = chamar(
        &a.app,
        Method::POST,
        "/produtos",
        Some(&tb),
        None,
        Some(produto("B1", "Item B")),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let (_, fb) = chamar(
        &a.app,
        Method::POST,
        "/parceiros",
        Some(&tb),
        None,
        Some(parceiro(CNPJ_A, true, false)),
    )
    .await;
    let (pid, fid) = (pb["id"].as_str().unwrap(), fb["id"].as_str().unwrap());
    // produto
    let (s, _) = a
        .req(Method::GET, &format!("/produtos/{pid}"), false, None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = a
        .req(
            Method::PUT,
            &format!("/produtos/{pid}"),
            false,
            Some(produto("B1", "X")),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = a
        .req(
            Method::PUT,
            &format!("/produtos/{pid}/minimo"),
            true,
            Some(json!({"quantidade": "5"})),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, v) = a.req(Method::GET, "/produtos", false, None).await;
    assert_eq!(v.as_array().unwrap().len(), 0);
    // parceiro
    let (s, _) = a
        .req(Method::GET, &format!("/parceiros/{fid}"), false, None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = a
        .req(
            Method::PUT,
            &format!("/parceiros/{fid}"),
            false,
            Some(parceiro(CNPJ_A, true, false)),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, v) = a.req(Method::GET, "/parceiros", false, None).await;
    assert_eq!(v.as_array().unwrap().len(), 0);
    // fornecedor de outra empresa como principal
    let mut p = produto("P1", "Item");
    p["fornecedor_principal_id"] = json!(fid);
    let (s, v) = a.req(Method::POST, "/produtos", false, Some(p)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "fornecedor_principal_id");
    // mesmo documento na outra empresa nao conflita
    let (s, _) = a
        .req(
            Method::POST,
            "/parceiros",
            false,
            Some(parceiro(CNPJ_A, true, false)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let _ = a.empresa;
}

#[sqlx::test(migrations = "./migrations")]
async fn estoquista_ve_mas_nao_edita(pool: PgPool) {
    let a = ambiente(&pool).await;
    a.criar_produto(produto("P1", "Item")).await;
    criar_usuario_teste(
        &pool,
        a.empresa,
        "e@x.com",
        SENHA,
        &["produto.ver", "fornecedor.ver"],
        None,
    )
    .await;
    let t = login(&a.app, "e@x.com", SENHA).await;
    let (s, _) = chamar(&a.app, Method::GET, "/produtos", Some(&t), None, None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = chamar(
        &a.app,
        Method::POST,
        "/produtos",
        Some(&t),
        None,
        Some(produto("P2", "X")),
    )
    .await;
    assert_eq!(
        (s, v["codigo"].as_str()),
        (StatusCode::FORBIDDEN, Some("PERMISSAO_NEGADA"))
    );
    let (s, _) = chamar(
        &a.app,
        Method::POST,
        "/parceiros",
        Some(&t),
        None,
        Some(parceiro(CPF, false, true)),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = chamar(
        &a.app,
        Method::PUT,
        &format!("/produtos/{}/minimo", Uuid::from_u128(0x1234)),
        Some(&t),
        Some(a.filial),
        Some(json!({"quantidade": "1"})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn minimo_exige_filial_ativa_e_zero_remove(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.criar_produto(produto("P1", "Item")).await;
    let uri = format!("/produtos/{}/minimo", p["id"].as_str().unwrap());
    let (s, v) = a
        .req(Method::PUT, &uri, false, Some(json!({"quantidade": "5"})))
        .await;
    assert_eq!(
        (s, v["codigo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("FILIAL_OBRIGATORIA"))
    );
    for q in ["-1", "1.5"] {
        let (s, v) = a
            .req(Method::PUT, &uri, true, Some(json!({"quantidade": q})))
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{q}");
        assert_eq!(v["campo"], "quantidade");
    }
    let qtd = || async {
        sqlx::query_scalar::<_, String>("SELECT quantidade::text FROM produto_minimo")
            .fetch_optional(&pool)
            .await
            .unwrap()
    };
    assert_eq!(
        a.req(Method::PUT, &uri, true, Some(json!({"quantidade": "5"})))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(qtd().await.as_deref(), Some("5.0000"));
    assert_eq!(
        a.req(Method::PUT, &uri, true, Some(json!({"quantidade": "7"})))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        a.req(Method::PUT, &uri, true, Some(json!({"quantidade": "0"})))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(qtd().await, None);
    let acoes: Vec<String> = sqlx::query_scalar(
        "SELECT acao FROM auditoria WHERE entidade = 'produto_minimo' ORDER BY criado_em, id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(acoes, ["criar", "atualizar", "excluir"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn rastreio_e_unidade_nao_mudam_apos_movimentacao(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.criar_produto(produto("P1", "Item")).await;
    let id = p["id"].as_str().unwrap();
    let mut lote = produto("P1", "Item");
    lote["rastreio"] = json!("lote");
    let (s, _) = a
        .req(
            Method::PUT,
            &format!("/produtos/{id}"),
            false,
            Some(lote.clone()),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    lote["rastreio"] = json!("nenhum");
    sqlx::query("INSERT INTO lote (empresa_id, produto_id, codigo) VALUES ($1, $2, 'L1')")
        .bind(a.empresa)
        .bind(Uuid::parse_str(id).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let lote_id: Uuid = sqlx::query_scalar("SELECT id FROM lote")
        .fetch_one(&pool)
        .await
        .unwrap();
    let usuario: Uuid = sqlx::query_scalar("SELECT id FROM usuario")
        .fetch_one(&pool)
        .await
        .unwrap();
    let ctx = api::db::tenant::Contexto {
        empresa_id: a.empresa,
        usuario_id: Some(usuario),
    };
    let mut t = api::db::tenant::iniciar(&pool, &ctx).await.unwrap();
    sqlx::query("INSERT INTO movimentacao (empresa_id, filial_id, produto_id, lote_id, tipo, quantidade, custo_unitario) VALUES ($1, $2, $3, $4, 'entrada', 1, 1)")
        .bind(a.empresa)
        .bind(a.filial)
        .bind(Uuid::parse_str(id).unwrap())
        .bind(lote_id)
        .execute(&mut *t)
        .await
        .unwrap();
    t.commit().await.unwrap();
    let (s, v) = a
        .req(
            Method::PUT,
            &format!("/produtos/{id}"),
            false,
            Some(lote.clone()),
        )
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("rastreio"))
    );
    lote["rastreio"] = json!("lote");
    lote["unidade"] = json!("KG");
    let (s, v) = a
        .req(
            Method::PUT,
            &format!("/produtos/{id}"),
            false,
            Some(lote.clone()),
        )
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("unidade"))
    );
    lote["unidade"] = json!("UN");
    lote["descricao"] = json!("Item novo");
    let (s, _) = a
        .req(Method::PUT, &format!("/produtos/{id}"), false, Some(lote))
        .await;
    assert_eq!(s, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn parceiro_cpf_ou_cnpj(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (s, v) = a
        .req(
            Method::POST,
            "/parceiros",
            false,
            Some(parceiro("529.982.247-25", false, true)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(
        (v["documento"].as_str(), v["tipo_documento"].as_str()),
        (Some(CPF), Some("cpf"))
    );
    let (s, v) = a
        .req(
            Method::POST,
            "/parceiros",
            false,
            Some(parceiro("45.723.174/0001-10", true, false)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["tipo_documento"], "cnpj");
    for doc in ["123", "11111111111", "52998224726", "45723174000111"] {
        let (s, v) = a
            .req(
                Method::POST,
                "/parceiros",
                false,
                Some(parceiro(doc, true, false)),
            )
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{doc}");
        assert_eq!(v["campo"], "documento");
    }
    let (s, v) = a
        .req(
            Method::POST,
            "/parceiros",
            false,
            Some(parceiro(CPF, true, false)),
        )
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("documento"))
    );
    for (q, esperado) in [
        ("?papel=fornecedor", 1),
        ("?papel=cliente", 1),
        ("?busca=4572", 1),
        ("", 2),
    ] {
        let (_, v) = a
            .req(Method::GET, &format!("/parceiros{q}"), false, None)
            .await;
        assert_eq!(v.as_array().unwrap().len(), esperado, "{q}");
    }
    let (s, _) = a.req(Method::GET, "/parceiros?papel=x", false, None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrations = "./migrations")]
async fn parceiro_sem_papel_rejeitado(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (s, v) = a
        .req(
            Method::POST,
            "/parceiros",
            false,
            Some(parceiro(CPF, false, false)),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "fornecedor");
}

#[sqlx::test(migrations = "./migrations")]
async fn alteracoes_auditadas(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.criar_produto(produto("P1", "Item")).await;
    let id = p["id"].as_str().unwrap();
    a.req(
        Method::PUT,
        &format!("/produtos/{id}"),
        false,
        Some(produto("P1", "Item 2")),
    )
    .await;
    let (_, pa) = a
        .req(
            Method::POST,
            "/parceiros",
            false,
            Some(parceiro(CPF, false, true)),
        )
        .await;
    a.req(
        Method::PUT,
        &format!("/parceiros/{}", pa["id"].as_str().unwrap()),
        false,
        Some(parceiro(CPF, true, true)),
    )
    .await;
    let linhas: Vec<(String, String, Option<Value>, Option<Value>)> = sqlx::query_as(
        "SELECT entidade, acao, antes, depois FROM auditoria \
         WHERE entidade IN ('produto', 'parceiro') ORDER BY criado_em, id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let rotulos: Vec<_> = linhas
        .iter()
        .map(|l| (l.0.as_str(), l.1.as_str()))
        .collect();
    assert_eq!(
        rotulos,
        [
            ("produto", "criar"),
            ("produto", "atualizar"),
            ("parceiro", "criar"),
            ("parceiro", "atualizar")
        ]
    );
    assert_eq!(linhas[1].2.as_ref().unwrap()["descricao"], "Item");
    assert_eq!(linhas[1].3.as_ref().unwrap()["descricao"], "Item 2");
}

#[sqlx::test(migrations = "./migrations")]
async fn openapi_lista_produtos_e_parceiros(pool: PgPool) {
    let a = app(Estado {
        docs: true,
        ..Estado::novo(pool)
    });
    let (_, v) = chamar(&a, Method::GET, "/openapi.json", None, None, None).await;
    for p in [
        "/produtos",
        "/produtos/{id}",
        "/produtos/{id}/minimo",
        "/parceiros",
        "/parceiros/{id}",
        "/parceiros/{id}/situacao",
        "/parceiros/{id}/produtos",
    ] {
        assert!(v["paths"][p].is_object(), "{p}");
    }
}

async fn situacao(pool: &PgPool, id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT situacao_fornecedor FROM parceiro WHERE id = $1::uuid")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn religar_fornecedor_volta_para_homologacao(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (_, p) = a
        .req(
            Method::POST,
            "/parceiros",
            false,
            Some(parceiro(CNPJ_A, true, true)),
        )
        .await;
    let id = p["id"].as_str().unwrap();
    let uri = format!("/parceiros/{id}");
    for (fornecedor, esperado) in [(false, None), (true, Some("em_homologacao"))] {
        let (s, v) = a
            .req(
                Method::PUT,
                &uri,
                false,
                Some(parceiro(CNPJ_A, fornecedor, true)),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(situacao(&pool, id).await.as_deref(), esperado);
        let depois: Value = sqlx::query_scalar(
            "SELECT depois FROM auditoria WHERE acao = 'atualizar' AND entidade = 'parceiro' \
             ORDER BY criado_em DESC, id DESC LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(depois["situacao"], json!(esperado));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn bloqueado_nao_perde_papel_de_fornecedor(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (_, p) = a
        .req(
            Method::POST,
            "/parceiros",
            false,
            Some(parceiro(CNPJ_A, true, true)),
        )
        .await;
    let id = p["id"].as_str().unwrap();
    sqlx::query(
        "UPDATE parceiro SET situacao_fornecedor = 'bloqueado', motivo_bloqueio = 'x' \
         WHERE id = $1::uuid",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let (s, v) = a
        .req(
            Method::PUT,
            &format!("/parceiros/{id}"),
            false,
            Some(parceiro(CNPJ_A, false, true)),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["campo"], "fornecedor");
    assert_eq!(situacao(&pool, id).await.as_deref(), Some("bloqueado"));
}
