mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use comum::{auditados, chamar, criar_empresa_teste, criar_usuario_teste, login};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const EMAIL: &str = "ana@exemplo.com";
const SENHA: &str = "senha-forte-123";

async fn preparar(pool: PgPool) -> Router {
    let (empresa, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, EMAIL, SENHA, &[], None).await;
    app(Estado::novo(pool))
}

async fn tentar(a: &Router, email: &str, senha: &str) -> (StatusCode, Value) {
    chamar(
        a,
        Method::POST,
        "/auth/login",
        None,
        None,
        Some(json!({ "email": email, "senha": senha })),
    )
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn login_ok(pool: PgPool) {
    let a = preparar(pool).await;
    let (s, v) = tentar(&a, EMAIL, SENHA).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_ne!(v["token"].as_str().unwrap(), "");
    assert!(v["expira_em"].is_string());
}

#[sqlx::test(migrations = "./migrations")]
async fn senha_errada_401(pool: PgPool) {
    let a = preparar(pool.clone()).await;
    let (s, v) = tentar(&a, EMAIL, "errada").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(v["codigo"], "CREDENCIAIS_INVALIDAS");
    assert_eq!(auditados(&pool, "login_falha", None).await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn email_desconhecido_401(pool: PgPool) {
    let a = preparar(pool).await;
    let (s, v) = tentar(&a, "ninguem@exemplo.com", SENHA).await;
    let (_, errada) = tentar(&a, EMAIL, "errada").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(v, errada);
}

#[sqlx::test(migrations = "./migrations")]
async fn bloqueia_apos_5_falhas(pool: PgPool) {
    let a = preparar(pool).await;
    for _ in 0..5 {
        let (s, _) = tentar(&a, EMAIL, "errada").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
    let (s, v) = tentar(&a, EMAIL, SENHA).await;
    assert_eq!(s, StatusCode::LOCKED);
    assert_eq!(v["codigo"], "USUARIO_BLOQUEADO");
}

#[sqlx::test(migrations = "./migrations")]
async fn logout_invalida_token(pool: PgPool) {
    let a = preparar(pool.clone()).await;
    let token = login(&a, EMAIL, SENHA).await;
    let (s, _) = chamar(&a, Method::POST, "/auth/logout", Some(&token), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(auditados(&pool, "logout", None).await, 1);
    let (s, v) = chamar(&a, Method::POST, "/auth/logout", Some(&token), None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(v["codigo"], "NAO_AUTENTICADO");
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_token_401(pool: PgPool) {
    let a = preparar(pool).await;
    let (s, v) = chamar(&a, Method::POST, "/auth/logout", None, None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(v["codigo"], "NAO_AUTENTICADO");
}

#[sqlx::test(migrations = "./migrations")]
async fn token_lixo_401(pool: PgPool) {
    let a = preparar(pool).await;
    let (s, v) = chamar(&a, Method::POST, "/auth/logout", Some("lixo"), None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(v["codigo"], "NAO_AUTENTICADO");
}

#[sqlx::test(migrations = "./migrations")]
async fn login_gera_auditoria(pool: PgPool) {
    let a = preparar(pool.clone()).await;
    login(&a, EMAIL, SENHA).await;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM auditoria WHERE acao = 'login'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn json_invalido_422(pool: PgPool) {
    let a = preparar(pool).await;
    let req = Request::builder()
        .method(Method::POST)
        .uri("/auth/login")
        .header("content-type", "application/json")
        .body(Body::from("not json"))
        .unwrap();
    let resp = a.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["codigo"], "DADOS_INVALIDOS");
}

#[sqlx::test(migrations = "./migrations")]
async fn rota_inexistente_404_json(pool: PgPool) {
    let a = app(Estado::novo(pool));
    let (s, v) = chamar(&a, Method::GET, "/nao-existe", None, None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(v["codigo"], "NAO_ENCONTRADO");
}

#[sqlx::test(migrations = "./migrations")]
async fn sessao_ociosa_8h_expira(pool: PgPool) {
    let a = preparar(pool.clone()).await;
    let token = login(&a, EMAIL, SENHA).await;
    sqlx::query("UPDATE sessao SET ultimo_uso = now() - interval '8 hours 1 minute'")
        .execute(&pool)
        .await
        .unwrap();
    let (s, _) = chamar(&a, Method::POST, "/auth/logout", Some(&token), None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn desativar_revoga_sessao(pool: PgPool) {
    let a = preparar(pool.clone()).await;
    let token = login(&a, EMAIL, SENHA).await;
    sqlx::query("UPDATE usuario SET ativo = false")
        .execute(&pool)
        .await
        .unwrap();
    let (s, _) = chamar(&a, Method::POST, "/auth/logout", Some(&token), None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn inativo_senha_certa_401(pool: PgPool) {
    let a = preparar(pool.clone()).await;
    let (_, errada) = tentar(&a, EMAIL, "errada").await;
    sqlx::query("UPDATE usuario SET ativo = false")
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = tentar(&a, EMAIL, SENHA).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(v, errada);
}

#[sqlx::test(migrations = "./migrations")]
async fn sessao_expirada_401(pool: PgPool) {
    let a = preparar(pool.clone()).await;
    let token = login(&a, EMAIL, SENHA).await;
    sqlx::query("UPDATE sessao SET expira_em = now() - interval '1s'")
        .execute(&pool)
        .await
        .unwrap();
    let (s, _) = chamar(&a, Method::POST, "/auth/logout", Some(&token), None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn desbloqueia_apos_prazo(pool: PgPool) {
    let a = preparar(pool.clone()).await;
    for _ in 0..5 {
        tentar(&a, EMAIL, "errada").await;
    }
    assert_eq!(tentar(&a, EMAIL, SENHA).await.0, StatusCode::LOCKED);
    sqlx::query("UPDATE usuario SET bloqueado_ate = now() - interval '1s'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(tentar(&a, EMAIL, SENHA).await.0, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn bearer_minusculo_ok(pool: PgPool) {
    let a = preparar(pool).await;
    let token = login(&a, EMAIL, SENHA).await;
    let req = Request::builder()
        .method(Method::POST)
        .uri("/auth/logout")
        .header("authorization", format!("bearer  {token} "))
        .body(Body::empty())
        .unwrap();
    let resp = a.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn metodo_errado_405_json(pool: PgPool) {
    let a = app(Estado::novo(pool));
    let (s, v) = chamar(&a, Method::GET, "/auth/login", None, None, None).await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(v["codigo"], "METODO_NAO_PERMITIDO");
}

#[sqlx::test(migrations = "./migrations")]
async fn login_ignora_espacos_no_email(pool: PgPool) {
    let a = preparar(pool).await;
    let (s, v) = tentar(&a, &format!("  {EMAIL} "), SENHA).await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[tokio::test]
async fn panico_vira_500_json() {
    async fn explode() -> &'static str {
        panic!("teste")
    }
    let r: Router = Router::new()
        .route("/p", axum::routing::get(explode))
        .layer(api::erro::camada_panico());
    let (s, v) = chamar(&r, Method::GET, "/p", None, None, None).await;
    assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(v["codigo"], "INTERNO");
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_vaga_para_argon2_503(pool: PgPool) {
    let (empresa, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, EMAIL, SENHA, &[], None).await;
    let estado = Estado {
        argon2: std::sync::Arc::new(tokio::sync::Semaphore::new(0)),
        ..Estado::novo(pool.clone())
    };
    let a = app(estado);
    for email in [EMAIL, "ninguem@exemplo.com"] {
        let (s, v) = tentar(&a, email, SENHA).await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(v["codigo"], "SERVIDOR_OCUPADO");
    }
    // Recusa por carga nao e falha de senha: nao conta tentativa nem bloqueia.
    let falhas: i32 = sqlx::query_scalar("SELECT tentativas_falhas FROM usuario")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(falhas, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn excesso_de_logins_429(pool: PgPool) {
    let (empresa, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, empresa, EMAIL, SENHA, &[], None).await;
    let estado = Estado {
        limite_login: std::sync::Arc::new(api::auth::limite::LimiteLogin::novo(
            2,
            std::time::Duration::from_secs(60),
        )),
        ..Estado::novo(pool.clone())
    };
    let a = app(estado);
    assert_eq!(
        tentar(&a, EMAIL, "errada").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(tentar(&a, EMAIL, SENHA).await.0, StatusCode::OK);
    let (s, v) = tentar(&a, EMAIL, SENHA).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(v["codigo"], "MUITAS_TENTATIVAS");
    // Barrado antes de tocar no banco: nem auditoria nem contador.
    assert_eq!(auditados(&pool, "login_falha", None).await, 1);
    assert_eq!(auditados(&pool, "login", None).await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn bloqueio_audita_uma_vez(pool: PgPool) {
    let a = preparar(pool.clone()).await;
    for _ in 0..5 {
        tentar(&a, EMAIL, "errada").await;
    }
    for _ in 0..3 {
        assert_eq!(tentar(&a, EMAIL, SENHA).await.0, StatusCode::LOCKED);
    }
    // Tentativas durante o bloqueio nao enchem a trilha; a que bloqueou fica marcada.
    assert_eq!(auditados(&pool, "login_falha", None).await, 5);
    let bloqueou: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auditoria WHERE acao = 'login_falha' \
         AND (depois->>'bloqueou')::boolean",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(bloqueou, 1);
}
