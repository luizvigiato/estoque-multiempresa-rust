mod comum;

use api::{app, estado::Estado};
use axum::http::{Method, StatusCode};
use comum::{chamar, criar_empresa_teste, criar_usuario_teste, login};
use serde_json::{Value, json};
use sqlx::PgPool;

const SENHA: &str = "senha-forte-123";

async fn auditoria(pool: &PgPool, entidade: &str) -> Vec<(String, Option<Value>, Option<Value>)> {
    sqlx::query_as(
        "SELECT acao, antes, depois FROM auditoria WHERE entidade = $1 ORDER BY criado_em, id",
    )
    .bind(entidade)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn cria_filial_mesma_raiz(pool: PgPool) {
    let (empresa, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let a = app(Estado::novo(pool.clone()));
    let t = login(&a, "a@x.com", SENHA).await;
    let corpo = json!({"nome": "Filial 2", "cnpj": "11222333000262", "endereco": {"cidade": "SP"}});
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/filiais",
        Some(&t),
        None,
        Some(corpo.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["matriz"], false);
    assert_eq!(v["ativa"], true);
    let aud = auditoria(&pool, "filial").await;
    assert_eq!(aud.len(), 1);
    assert_eq!(aud[0].0, "criar");
    assert_eq!(aud[0].2.as_ref().unwrap()["cnpj"], "11222333000262");
    // repetido -> 409
    let (s, v) = chamar(&a, Method::POST, "/filiais", Some(&t), None, Some(corpo)).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    let (s, v) = chamar(&a, Method::GET, "/filiais", Some(&t), None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v.as_array().unwrap().len(), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn rejeita_raiz_diferente(pool: PgPool) {
    let (empresa, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let a = app(Estado::novo(pool));
    let t = login(&a, "a@x.com", SENHA).await;
    for cnpj in ["45723174000110", "123"] {
        let corpo = json!({"nome": "F", "cnpj": cnpj, "endereco": {}});
        let (s, v) = chamar(&a, Method::POST, "/filiais", Some(&t), None, Some(corpo)).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert_eq!(v["campo"], "cnpj");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_permissao_403(pool: PgPool) {
    let (empresa, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, "c@x.com", SENHA, &["produto.ver"], None).await;
    let a = app(Estado::novo(pool));
    let t = login(&a, "c@x.com", SENHA).await;
    let corpo = json!({"nome": "F", "cnpj": "11222333000262", "endereco": {}});
    let (s, v) = chamar(&a, Method::POST, "/filiais", Some(&t), None, Some(corpo)).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(v["codigo"], "PERMISSAO_NEGADA");
    let (s, _) = chamar(&a, Method::GET, "/filiais", Some(&t), None, None).await;
    assert_eq!(s, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn filial_de_outra_empresa_404(pool: PgPool) {
    let (ea, _) = criar_empresa_teste(&pool, "11222333000181").await;
    let (_, filial_b) = criar_empresa_teste(&pool, "45723174000110").await;
    criar_usuario_teste(&pool, ea, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let a = app(Estado::novo(pool));
    let t = login(&a, "a@x.com", SENHA).await;
    let corpo = json!({"nome": "X", "endereco": {}, "ativa": false});
    let (s, v) = chamar(
        &a,
        Method::PUT,
        &format!("/filiais/{filial_b}"),
        Some(&t),
        None,
        Some(corpo),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
}

#[sqlx::test(migrations = "./migrations")]
async fn matriz_nao_desativa_e_filial_inativa_403(pool: PgPool) {
    let (empresa, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let a = app(Estado::novo(pool.clone()));
    let t = login(&a, "a@x.com", SENHA).await;
    let corpo = json!({"nome": "M", "endereco": {}, "ativa": false});
    let (s, v) = chamar(
        &a,
        Method::PUT,
        &format!("/filiais/{matriz}"),
        Some(&t),
        None,
        Some(corpo),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "ativa");

    let corpo = json!({"nome": "F2", "cnpj": "11222333000262", "endereco": {}});
    let (_, f) = chamar(&a, Method::POST, "/filiais", Some(&t), None, Some(corpo)).await;
    let id: uuid::Uuid = f["id"].as_str().unwrap().parse().unwrap();
    let corpo = json!({"nome": "F2", "endereco": {}, "ativa": false});
    let (s, v) = chamar(
        &a,
        Method::PUT,
        &format!("/filiais/{id}"),
        Some(&t),
        None,
        Some(corpo),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(auditoria(&pool, "filial").await.len(), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn filial_inativa_403(pool: PgPool) {
    let (empresa, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let f2: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj, ativa) VALUES ($1, 'F2', '11222333000262', false) RETURNING id",
    )
    .bind(empresa)
    .fetch_one(&pool)
    .await
    .unwrap();
    let a = app(Estado::novo(pool));
    let t = login(&a, "a@x.com", SENHA).await;
    let (s, v) = chamar(&a, Method::GET, "/empresa", Some(&t), Some(f2), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(v["codigo"], "FILIAL_SEM_ACESSO");
    let (s, _) = chamar(&a, Method::GET, "/empresa", Some(&t), Some(matriz), None).await;
    assert_eq!(s, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn put_empresa_audita_antes_depois(pool: PgPool) {
    let (empresa, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let a = app(Estado::novo(pool.clone()));
    let t = login(&a, "a@x.com", SENHA).await;
    let (s, v) = chamar(&a, Method::GET, "/empresa", Some(&t), None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["nome_fantasia"], "Fantasia");
    let mut corpo = v.clone();
    corpo["nome_fantasia"] = json!("Novo Nome");
    let (s, v) = chamar(
        &a,
        Method::PUT,
        "/empresa",
        Some(&t),
        None,
        Some(corpo.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["nome_fantasia"], "Novo Nome");
    let aud = auditoria(&pool, "empresa").await;
    assert_eq!(aud.len(), 1);
    assert_eq!(aud[0].1.as_ref().unwrap()["nome_fantasia"], "Fantasia");
    assert_eq!(aud[0].2.as_ref().unwrap()["nome_fantasia"], "Novo Nome");
    corpo["regime_tributario"] = json!("outro");
    let (s, v) = chamar(&a, Method::PUT, "/empresa", Some(&t), None, Some(corpo)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "regime_tributario");
}

#[sqlx::test(migrations = "./migrations")]
async fn empresa_editar_so_na_filial_403(pool: PgPool) {
    let (empresa, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(
        &pool,
        empresa,
        "a@x.com",
        SENHA,
        &["empresa.editar"],
        Some(matriz),
    )
    .await;
    let a = app(Estado::novo(pool));
    let t = login(&a, "a@x.com", SENHA).await;
    let (_, v) = chamar(&a, Method::GET, "/empresa", Some(&t), Some(matriz), None).await;
    let (s, v2) = chamar(&a, Method::PUT, "/empresa", Some(&t), Some(matriz), Some(v)).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v2}");
    assert_eq!(v2["codigo"], "PERMISSAO_NEGADA");
}

#[sqlx::test(migrations = "./migrations")]
async fn path_malformado_404_json(pool: PgPool) {
    let (empresa, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let a = app(Estado::novo(pool));
    let t = login(&a, "a@x.com", SENHA).await;
    let corpo = json!({"nome": "X", "endereco": {}, "ativa": true});
    let (s, v) = chamar(&a, Method::PUT, "/filiais/abc", Some(&t), None, Some(corpo)).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    assert_eq!(v["codigo"], "NAO_ENCONTRADO");
}

#[sqlx::test(migrations = "./migrations")]
async fn nomes_vazios_e_json_nao_objeto_422(pool: PgPool) {
    let (empresa, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let a = app(Estado::novo(pool.clone()));
    let t = login(&a, "a@x.com", SENHA).await;
    let (_, emp) = chamar(&a, Method::GET, "/empresa", Some(&t), None, None).await;
    for (campo, valor) in [
        ("razao_social", json!("  ")),
        ("nome_fantasia", json!("")),
        ("endereco", json!("rua x")),
        ("contatos", json!([1])),
    ] {
        let mut corpo = emp.clone();
        corpo[campo] = valor;
        let (s, v) = chamar(&a, Method::PUT, "/empresa", Some(&t), None, Some(corpo)).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{campo}: {v}");
        assert_eq!(v["campo"], campo);
    }
    for (campo, corpo) in [
        (
            "nome",
            json!({"nome": " ", "cnpj": "11222333000262", "endereco": {}}),
        ),
        (
            "endereco",
            json!({"nome": "F", "cnpj": "11222333000262", "endereco": null}),
        ),
    ] {
        let (s, v) = chamar(&a, Method::POST, "/filiais", Some(&t), None, Some(corpo)).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{campo}: {v}");
        assert_eq!(v["campo"], campo);
    }
    for (campo, corpo) in [
        ("nome", json!({"nome": "", "endereco": {}, "ativa": true})),
        (
            "endereco",
            json!({"nome": "M", "endereco": 3, "ativa": true}),
        ),
    ] {
        let uri = format!("/filiais/{matriz}");
        let (s, v) = chamar(&a, Method::PUT, &uri, Some(&t), None, Some(corpo)).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{campo}: {v}");
        assert_eq!(v["campo"], campo);
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM auditoria")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1, "so o login audita");
}

#[sqlx::test(migrations = "./migrations")]
async fn byte_nulo_422(pool: PgPool) {
    let (empresa, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let a = app(Estado::novo(pool));
    let t = login(&a, "a@x.com", SENHA).await;
    let corpo = json!({"nome": "a\u{0}b", "cnpj": "11222333000262", "endereco": {}});
    let (s, v) = chamar(&a, Method::POST, "/filiais", Some(&t), None, Some(corpo)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["codigo"], "DADOS_INVALIDOS");
}
