mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use comum::{CNPJ_TESTE, auditados, chamar, criar_empresa_teste, criar_usuario_teste, login};
use dominio::permissoes::Permissao;
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::OpenApi;
use uuid::Uuid;

const ADMIN: &str = "admin@exemplo.com";
const ANA: &str = "ana@exemplo.com";
const SENHA: &str = "senha-forte-123";
const NOVA: &str = "outra-senha-456";
const TEMPORARIA: &str = "temporaria-789";

/// Admin com `usuario.gerenciar` global e Ana com todas as permissoes (globais).
async fn preparar(pool: &PgPool) -> (Router, Uuid) {
    let (empresa, _) = criar_empresa_teste(pool, CNPJ_TESTE).await;
    criar_usuario_teste(pool, empresa, ADMIN, SENHA, &["usuario.gerenciar"], None).await;
    let todas: Vec<&str> = Permissao::todas().iter().map(|p| p.as_str()).collect();
    let ana = criar_usuario_teste(pool, empresa, ANA, SENHA, &todas, None).await;
    (app(Estado::novo(pool.clone())), ana)
}

async fn trocar(a: &Router, token: &str, atual: &str, nova: &str) -> (StatusCode, Value) {
    chamar(
        a,
        Method::POST,
        "/auth/senha",
        Some(token),
        None,
        Some(json!({"atual": atual, "nova": nova})),
    )
    .await
}

async fn redefinir(a: &Router, token: &str, id: Uuid, senha: &str) -> (StatusCode, Value) {
    chamar(
        a,
        Method::POST,
        &format!("/usuarios/{id}/senha"),
        Some(token),
        None,
        Some(json!({"senha": senha})),
    )
    .await
}

async fn eu(a: &Router, token: &str) -> (StatusCode, Value) {
    chamar(a, Method::GET, "/auth/eu", Some(token), None, None).await
}

/// Linhas de auditoria cujo texto contem `trecho` (senha em claro ou hash).
async fn auditoria_contem(pool: &PgPool, trecho: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM auditoria a WHERE strpos(a::text, $1) > 0")
        .bind(trecho)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn trocar_propria_revoga_outras(pool: PgPool) {
    let (a, _) = preparar(&pool).await;
    let sessao_a = login(&a, ANA, SENHA).await;
    let sessao_b = login(&a, ANA, SENHA).await;
    let (s, v) = trocar(&a, &sessao_a, SENHA, NOVA).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(eu(&a, &sessao_a).await.0, StatusCode::OK, "A continua");
    let (s, v) = eu(&a, &sessao_b).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "B revogada: {v}");
    assert_eq!(v["codigo"], "NAO_AUTENTICADO");
    login(&a, ANA, NOVA).await;
    let (s, _) = chamar(
        &a,
        Method::POST,
        "/auth/login",
        None,
        None,
        Some(json!({"cnpj": CNPJ_TESTE, "email": ANA, "senha": SENHA})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "senha antiga nao entra mais");
    assert_eq!(auditados(&pool, "trocar_senha", Some("usuario")).await, 1);
    for trecho in [SENHA, NOVA, "$argon2"] {
        assert_eq!(auditoria_contem(&pool, trecho).await, 0, "{trecho}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn nova_senha_validada(pool: PgPool) {
    let (a, _) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    for nova in ["curta", &"x".repeat(129), SENHA] {
        let (s, v) = trocar(&a, &t, SENHA, nova).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert_eq!(v["campo"], "nova");
    }
    // 128 caracteres e o maximo aceito.
    let (s, v) = trocar(&a, &t, SENHA, &"x".repeat(128)).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
}

#[sqlx::test(migrations = "./migrations")]
async fn senha_atual_errada(pool: PgPool) {
    let (a, _) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    for _ in 0..5 {
        let (s, v) = trocar(&a, &t, "errada-errada", NOVA).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert_eq!(v["campo"], "atual");
    }
    // A 5a falha bloqueia o usuario como no login: nem a senha certa passa agora.
    let (s, v) = trocar(&a, &t, SENHA, NOVA).await;
    assert_eq!(s, StatusCode::LOCKED, "{v}");
    assert_eq!(v["codigo"], "USUARIO_BLOQUEADO");
    let (s, _) = chamar(
        &a,
        Method::POST,
        "/auth/login",
        None,
        None,
        Some(json!({"cnpj": CNPJ_TESTE, "email": ANA, "senha": SENHA})),
    )
    .await;
    assert_eq!(s, StatusCode::LOCKED);
    assert_eq!(
        auditados(&pool, "trocar_senha_falha", Some("usuario")).await,
        5
    );
    assert_eq!(auditados(&pool, "trocar_senha", None).await, 0);
    assert_eq!(auditoria_contem(&pool, "errada-errada").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn redefinir_pelo_admin(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let admin = login(&a, ADMIN, SENHA).await;
    let s1 = login(&a, ANA, SENHA).await;
    let s2 = login(&a, ANA, SENHA).await;
    let (s, v) = redefinir(&a, &admin, ana, TEMPORARIA).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    for t in [&s1, &s2] {
        assert_eq!(
            eu(&a, t).await.0,
            StatusCode::UNAUTHORIZED,
            "todas revogadas"
        );
    }
    let limitada = login(&a, ANA, TEMPORARIA).await;
    let (s, v) = eu(&a, &limitada).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["trocar_senha"], true);
    // A troca nao pode manter a senha que o administrador conhece.
    let (s, v) = trocar(&a, &limitada, TEMPORARIA, TEMPORARIA).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let (s, v) = trocar(&a, &limitada, TEMPORARIA, NOVA).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let (_, v) = eu(&a, &limitada).await;
    assert_eq!(v["trocar_senha"], false);
    assert_eq!(
        chamar(&a, Method::GET, "/produtos", Some(&limitada), None, None)
            .await
            .0,
        StatusCode::OK,
        "apos a troca a sessao fica completa"
    );
    assert_eq!(
        auditados(&pool, "redefinir_senha", Some("usuario")).await,
        1
    );
    for trecho in [SENHA, TEMPORARIA, NOVA, "$argon2"] {
        assert_eq!(auditoria_contem(&pool, trecho).await, 0, "{trecho}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn redefinir_exige_permissao_e_valida(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let admin = login(&a, ADMIN, SENHA).await;
    let (s, v) = redefinir(&a, &admin, ana, "curta").await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "senha");
    let (s, _) = redefinir(&a, &admin, Uuid::nil(), TEMPORARIA).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // A propria senha so muda pela troca, que exige a senha atual.
    let admin_id: Uuid = eu(&a, &admin).await.1["usuario"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let (s, v) = redefinir(&a, &admin, admin_id, TEMPORARIA).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "id");
    // Sem usuario.gerenciar global.
    let (empresa,): (Uuid,) = sqlx::query_as("SELECT id FROM empresa")
        .fetch_one(&pool)
        .await
        .unwrap();
    criar_usuario_teste(
        &pool,
        empresa,
        "rui@exemplo.com",
        SENHA,
        &["produto.ver"],
        None,
    )
    .await;
    let rui = login(&a, "rui@exemplo.com", SENHA).await;
    let (s, v) = redefinir(&a, &rui, ana, TEMPORARIA).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(auditados(&pool, "redefinir_senha", None).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn sessao_limitada(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let admin = login(&a, ADMIN, SENHA).await;
    assert_eq!(
        redefinir(&a, &admin, ana, TEMPORARIA).await.0,
        StatusCode::NO_CONTENT
    );
    let t = login(&a, ANA, TEMPORARIA).await;
    let filial: Uuid = sqlx::query_scalar("SELECT id FROM filial")
        .fetch_one(&pool)
        .await
        .unwrap();
    // Todas as rotas documentadas (as novas entram sozinhas), com e sem filial ativa.
    let doc = serde_json::to_value(api::openapi::ApiDoc::openapi()).unwrap();
    let livres = [
        ("post", "/auth/login"),
        // Segundo passo do login: sem sessao, como o proprio login.
        ("post", "/auth/2fa"),
        ("get", "/saude"),
        ("post", "/auth/senha"),
        ("post", "/auth/logout"),
        ("get", "/auth/eu"),
    ];
    let mut varridas = 0;
    for (caminho, item) in doc["paths"].as_object().unwrap() {
        for metodo in item.as_object().unwrap().keys() {
            if livres.contains(&(metodo.as_str(), caminho.as_str())) {
                continue;
            }
            let uri = caminho
                .replace("{tipo}", "posicao_estoque")
                .replace("{id}", &Uuid::nil().to_string());
            let m: Method = metodo.to_uppercase().parse().unwrap();
            for f in [None, Some(filial)] {
                let corpo = (m != Method::GET).then(|| json!({}));
                let (s, v) = chamar(&a, m.clone(), &uri, Some(&t), f, corpo).await;
                assert_eq!(s, StatusCode::FORBIDDEN, "{metodo} {uri}: {v}");
                assert_eq!(v["codigo"], "SENHA_EXPIRADA", "{metodo} {uri}");
            }
            varridas += 1;
        }
    }
    assert!(varridas > 50, "varreu so {varridas} rotas");
    // Rotas fora da documentacao tambem ficam fechadas.
    let (s, v) = chamar(&a, Method::POST, "/documentos", Some(&t), None, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(eu(&a, &t).await.0, StatusCode::OK);
    let (s, _) = chamar(&a, Method::POST, "/auth/logout", Some(&t), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_vaga_para_argon2_na_troca(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let admin = login(&a, ADMIN, SENHA).await;
    let t = login(&a, ANA, SENHA).await;
    let ocupado = app(Estado {
        argon2: std::sync::Arc::new(tokio::sync::Semaphore::new(0)),
        ..Estado::novo(pool.clone())
    });
    let (s, v) = trocar(&ocupado, &t, SENHA, NOVA).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    assert_eq!(v["codigo"], "SERVIDOR_OCUPADO");
    let (s, v) = redefinir(&ocupado, &admin, ana, TEMPORARIA).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    let falhas: i32 = sqlx::query_scalar("SELECT tentativas_falhas FROM usuario WHERE id = $1")
        .bind(ana)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(falhas, 0, "carga nao conta como senha errada");
}

#[sqlx::test(migrations = "./migrations")]
async fn usuario_novo_troca_no_primeiro_acesso(pool: PgPool) {
    let (a, _) = preparar(&pool).await;
    let admin = login(&a, ADMIN, SENHA).await;
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&admin),
        None,
        Some(
            json!({"nome": "Rui", "cpf": comum::cpf_unico(), "email": "rui@exemplo.com",
                    "senha": TEMPORARIA, "atribuicoes": []}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let t = login(&a, "rui@exemplo.com", TEMPORARIA).await;
    assert_eq!(eu(&a, &t).await.1["trocar_senha"], true);
    let (s, v) = chamar(&a, Method::GET, "/painel", Some(&t), None, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["codigo"], "SENHA_EXPIRADA");
    assert_eq!(
        trocar(&a, &t, TEMPORARIA, NOVA).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(eu(&a, &t).await.1["trocar_senha"], false);
    assert_eq!(auditoria_contem(&pool, TEMPORARIA).await, 0);
}
