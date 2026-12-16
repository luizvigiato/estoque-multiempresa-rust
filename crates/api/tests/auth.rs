mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use comum::{
    CNPJ_TESTE, auditados, chamar, criar_empresa_teste, criar_usuario_teste, login, login_em,
};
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
    tentar_em(a, CNPJ_TESTE, email, senha).await
}

async fn tentar_em(a: &Router, cnpj: &str, email: &str, senha: &str) -> (StatusCode, Value) {
    chamar(
        a,
        Method::POST,
        "/auth/login",
        None,
        None,
        Some(json!({ "cnpj": cnpj, "email": email, "senha": senha })),
    )
    .await
}

const CNPJ_B: &str = "45723174000110";

/// Linhas de auditoria gravadas na trilha da empresa.
async fn trilha(pool: &PgPool, empresa: uuid::Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM auditoria WHERE empresa_id = $1")
        .bind(empresa)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn empresa_do_token(a: &Router, token: &str) -> String {
    let (s, v) = chamar(a, Method::GET, "/auth/eu", Some(token), None, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["empresa"]["id"].as_str().unwrap().to_owned()
}

#[sqlx::test(migrations = "./migrations")]
async fn mesmo_email_em_duas_empresas(pool: PgPool) {
    let (ea, _) = criar_empresa_teste(&pool, CNPJ_TESTE).await;
    let (eb, _) = criar_empresa_teste(&pool, CNPJ_B).await;
    criar_usuario_teste(&pool, ea, EMAIL, SENHA, &[], None).await;
    // Mesmo e-mail (outra caixa) na empresa B, com outra senha.
    criar_usuario_teste(&pool, eb, "Ana@Exemplo.com", "senha-da-b-456", &[], None).await;
    let a = app(Estado::novo(pool.clone()));

    let ta = login(&a, EMAIL, SENHA).await;
    assert_eq!(empresa_do_token(&a, &ta).await, ea.to_string());
    let tb = login_em(&a, CNPJ_B, EMAIL, "senha-da-b-456").await;
    assert_eq!(empresa_do_token(&a, &tb).await, eb.to_string());
    // A senha de uma empresa nao abre a outra.
    let (s, v) = tentar(&a, EMAIL, "senha-da-b-456").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    // Na mesma empresa o e-mail continua unico (sem diferenciar caixa).
    let colaborador: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO colaborador (empresa_id, nome, cpf) VALUES ($1, 'Outra', $2) RETURNING id",
    )
    .bind(ea)
    .bind(comum::cpf_unico())
    .fetch_one(&pool)
    .await
    .unwrap();
    let repetido = sqlx::query(
        "INSERT INTO usuario (empresa_id, colaborador_id, email, senha_hash) \
         VALUES ($1, $2, 'ANA@exemplo.com', 'x')",
    )
    .bind(ea)
    .bind(colaborador)
    .execute(&pool)
    .await
    .unwrap_err();
    let restricao = repetido.as_database_error().and_then(|d| d.constraint());
    assert_eq!(restricao, Some("usuario_empresa_email_unico"));
}

#[sqlx::test(migrations = "./migrations")]
async fn cnpj_errado_igual_senha_errada(pool: PgPool) {
    let (ea, _) = criar_empresa_teste(&pool, CNPJ_TESTE).await;
    let (eb, _) = criar_empresa_teste(&pool, CNPJ_B).await;
    criar_usuario_teste(&pool, ea, EMAIL, SENHA, &[], None).await;
    criar_usuario_teste(&pool, eb, "bia@b.com", SENHA, &[], None).await;
    let a = app(Estado::novo(pool.clone()));

    let (s, errada) = tentar(&a, EMAIL, "errada").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(errada["codigo"], "CREDENCIAIS_INVALIDAS");
    let antes_b = trilha(&pool, eb).await;
    let antes_a = trilha(&pool, ea).await;
    for (cnpj, email) in [
        // CNPJ que nao existe (valido) e lixo.
        ("99999999000191", EMAIL),
        ("nao-e-cnpj", EMAIL),
        // CNPJ da A com e-mail (e senha certa) de usuario da B.
        (CNPJ_TESTE, "bia@b.com"),
        // CNPJ da B com e-mail (e senha certa) de usuario da A.
        (CNPJ_B, EMAIL),
        // E-mail que nao existe em lugar nenhum.
        (CNPJ_TESTE, "ninguem@exemplo.com"),
    ] {
        let (s, v) = tentar_em(&a, cnpj, email, SENHA).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{cnpj} {email}");
        assert_eq!(v, errada, "{cnpj} {email}");
    }
    // Tentativa com o CNPJ de uma empresa nao escreve na trilha da outra.
    assert_eq!(trilha(&pool, eb).await, antes_b);
    assert_eq!(trilha(&pool, ea).await, antes_a);
    let falhas: Vec<i32> =
        sqlx::query_scalar("SELECT tentativas_falhas FROM usuario ORDER BY email")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(falhas, [1, 0], "so a senha errada conta tentativa");
}

#[sqlx::test(migrations = "./migrations")]
async fn cnpj_com_mascara_aceito(pool: PgPool) {
    let a = preparar(pool).await;
    for cnpj in [
        "11.222.333/0001-81",
        " 11222333000181 ",
        "11 222 333 0001 81",
    ] {
        let (s, v) = tentar_em(&a, cnpj, EMAIL, SENHA).await;
        assert_eq!(s, StatusCode::OK, "{cnpj}: {v}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_cnpj_422(pool: PgPool) {
    let a = preparar(pool).await;
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/auth/login",
        None,
        None,
        Some(json!({ "email": EMAIL, "senha": SENHA })),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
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
async fn bloqueado_com_senha_errada_parece_email_desconhecido(pool: PgPool) {
    let a = preparar(pool.clone()).await;
    for _ in 0..5 {
        tentar(&a, EMAIL, "errada").await;
    }
    // Sem a senha certa o bloqueio nao revela que a conta existe.
    let bloqueada = tentar(&a, EMAIL, "errada").await;
    let desconhecido = tentar(&a, "ninguem@exemplo.com", "errada").await;
    assert_eq!(bloqueada, desconhecido);
    assert_eq!(bloqueada.0, StatusCode::UNAUTHORIZED);
    // Durante o bloqueio a falha nao conta nem audita de novo.
    assert_eq!(auditados(&pool, "login_falha", None).await, 5);
    assert_eq!(tentar(&a, EMAIL, SENHA).await.0, StatusCode::LOCKED);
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
    // Usuario existente, e-mail desconhecido e CNPJ desconhecido: todos passam pelo Argon2.
    for (cnpj, email) in [
        (CNPJ_TESTE, EMAIL),
        (CNPJ_TESTE, "ninguem@exemplo.com"),
        ("99999999000191", EMAIL),
    ] {
        let (s, v) = tentar_em(&a, cnpj, email, SENHA).await;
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
