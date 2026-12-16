mod comum;

use api::{app, estado::Estado};
use axum::http::{Method, StatusCode};
use comum::{auditados, chamar, criar_empresa_teste, criar_usuario_teste, login};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-forte-123";

async fn cenario(pool: &PgPool) -> (axum::Router, Uuid, Uuid, String) {
    let (empresa, _) = criar_empresa_teste(pool, "11222333000181").await;
    let admin = criar_usuario_teste(
        pool,
        empresa,
        "admin@a.com",
        SENHA,
        &["usuario.gerenciar"],
        None,
    )
    .await;
    let a = app(Estado::novo(pool.clone()));
    let t = login(&a, "admin@a.com", SENHA).await;
    (a, empresa, admin, t)
}

async fn perfil(a: &axum::Router, t: &str, nome: &str) -> Uuid {
    let (s, v) = chamar(
        a,
        Method::POST,
        "/perfis",
        Some(t),
        None,
        Some(json!({"nome": nome, "permissoes": ["produto.ver"]})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v["id"].as_str().unwrap().parse().unwrap()
}

fn novo(email: &str, cpf: &str, perfil: Uuid) -> Value {
    json!({"nome": "Fulano", "cpf": cpf, "email": email, "senha": "outra-senha-9",
           "atribuicoes": [{"filial_id": null, "perfil_id": perfil}]})
}

#[sqlx::test(migrations = "./migrations")]
async fn cria_usuario_e_loga(pool: PgPool) {
    let (a, _, _, t) = cenario(&pool).await;
    let p = perfil(&a, &t, "Vendedor").await;
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(novo("b@a.com", "11144477735", p)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert!(v.get("senha").is_none() && v.get("senha_hash").is_none());
    login(&a, "b@a.com", "outra-senha-9").await;
    let (s, v) = chamar(&a, Method::GET, "/usuarios", Some(&t), None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v.as_array().unwrap().len(), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn email_duplicado_409(pool: PgPool) {
    let (a, _, _, t) = cenario(&pool).await;
    let p = perfil(&a, &t, "Vendedor").await;
    let (s, _) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(novo("a@x.com", "11144477735", p)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(novo("A@x.com", "52998224725", p)),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["campo"], "email");
}

#[sqlx::test(migrations = "./migrations")]
async fn validacoes_422(pool: PgPool) {
    let (a, _, _, t) = cenario(&pool).await;
    let p = perfil(&a, &t, "Vendedor").await;
    let mut c = novo("b@a.com", "11144477735", p);
    c["senha"] = json!("curta");
    let (s, v) = chamar(&a, Method::POST, "/usuarios", Some(&t), None, Some(c)).await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("senha"))
    );
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(novo("b@a.com", "123", p)),
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("cpf"))
    );
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(novo("b@a.com", "11144477735", Uuid::max())),
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("atribuicoes"))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn desativar_revoga_sessao(pool: PgPool) {
    let (a, empresa, _, t) = cenario(&pool).await;
    let b = criar_usuario_teste(&pool, empresa, "b@a.com", SENHA, &["produto.ver"], None).await;
    let tb = login(&a, "b@a.com", SENHA).await;
    let (s, _) = chamar(&a, Method::GET, "/auth/eu", Some(&tb), None, None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = chamar(
        &a,
        Method::POST,
        &format!("/usuarios/{b}/desativar"),
        Some(&t),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = chamar(&a, Method::GET, "/auth/eu", Some(&tb), None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let rev: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sessao WHERE usuario_id = $1 AND NOT revogada")
            .bind(b)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(rev, 0);
    let (s, _) = chamar(
        &a,
        Method::POST,
        &format!("/usuarios/{b}/reativar"),
        Some(&t),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = chamar(&a, Method::GET, "/auth/eu", Some(&tb), None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    for acao in ["desativar", "reativar"] {
        assert_eq!(auditados(&pool, acao, Some("usuario")).await, 1, "{acao}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn nao_desativa_a_si_mesmo_422(pool: PgPool) {
    let (a, _, admin, t) = cenario(&pool).await;
    let (s, v) = chamar(
        &a,
        Method::POST,
        &format!("/usuarios/{admin}/desativar"),
        Some(&t),
        None,
        None,
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("id"))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn nao_remove_propria_gerencia_422(pool: PgPool) {
    let (a, _, admin, t) = cenario(&pool).await;
    let p = perfil(&a, &t, "Vendedor").await;
    let (s, v) = chamar(
        &a,
        Method::PUT,
        &format!("/usuarios/{admin}/atribuicoes"),
        Some(&t),
        None,
        Some(json!({"atribuicoes": [{"filial_id": null, "perfil_id": p}]})),
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("atribuicoes"))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn substitui_atribuicoes_de_outro(pool: PgPool) {
    let (a, empresa, _, t) = cenario(&pool).await;
    let b = criar_usuario_teste(&pool, empresa, "b@a.com", SENHA, &["produto.ver"], None).await;
    let p = perfil(&a, &t, "Vendedor").await;
    let (s, v) = chamar(
        &a,
        Method::PUT,
        &format!("/usuarios/{b}/atribuicoes"),
        Some(&t),
        None,
        Some(json!({"atribuicoes": [{"filial_id": null, "perfil_id": p}]})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["atribuicoes"].as_array().unwrap().len(), 1);
    assert_eq!(v["atribuicoes"][0]["perfil_nome"], "Vendedor");
    assert_eq!(auditados(&pool, "atualizar_atribuicoes", None).await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn auditoria_sem_senha(pool: PgPool) {
    let (a, _, _, t) = cenario(&pool).await;
    let p = perfil(&a, &t, "Vendedor").await;
    let (s, _) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(novo("b@a.com", "11144477735", p)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auditoria WHERE entidade = 'usuario' AND acao = 'criar'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 1);
    let vazou: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auditoria WHERE antes::text ~* 'senha|outra-senha-9' OR depois::text ~* 'senha|outra-senha-9'")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(vazou, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn perfil_permissao_desconhecida_422(pool: PgPool) {
    let (a, _, _, t) = cenario(&pool).await;
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/perfis",
        Some(&t),
        None,
        Some(json!({"nome": "X", "permissoes": ["nao.existe"]})),
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("permissoes"))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn perfil_crud_e_exclusao(pool: PgPool) {
    let (a, empresa, _, t) = cenario(&pool).await;
    let p = perfil(&a, &t, "Vendedor").await;
    let (s, v) = chamar(
        &a,
        Method::PUT,
        &format!("/perfis/{p}"),
        Some(&t),
        None,
        Some(json!({"nome": "Caixa", "permissoes": ["produto.ver", "produto.editar"]})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["permissoes"].as_array().unwrap().len(), 2);
    // em uso -> 409
    let b = criar_usuario_teste(&pool, empresa, "b@a.com", SENHA, &[], None).await;
    chamar(
        &a,
        Method::PUT,
        &format!("/usuarios/{b}/atribuicoes"),
        Some(&t),
        None,
        Some(json!({"atribuicoes": [{"filial_id": null, "perfil_id": p}]})),
    )
    .await;
    let (s, _) = chamar(
        &a,
        Method::DELETE,
        &format!("/perfis/{p}"),
        Some(&t),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    chamar(
        &a,
        Method::PUT,
        &format!("/usuarios/{b}/atribuicoes"),
        Some(&t),
        None,
        Some(json!({"atribuicoes": []})),
    )
    .await;
    let (s, _) = chamar(
        &a,
        Method::DELETE,
        &format!("/perfis/{p}"),
        Some(&t),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    for acao in ["criar", "atualizar", "excluir"] {
        assert_eq!(auditados(&pool, acao, Some("perfil")).await, 1, "{acao}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_permissao_403(pool: PgPool) {
    let (a, empresa, _, _) = cenario(&pool).await;
    criar_usuario_teste(&pool, empresa, "c@a.com", SENHA, &["produto.ver"], None).await;
    let t = login(&a, "c@a.com", SENHA).await;
    let (s, _) = chamar(&a, Method::GET, "/usuarios", Some(&t), None, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn nao_remove_propria_gestao_via_perfil_422(pool: PgPool) {
    let (a, empresa, admin, t) = cenario(&pool).await;
    let p: Uuid = sqlx::query_scalar("SELECT perfil_id FROM atribuicao WHERE usuario_id = $1")
        .bind(admin)
        .fetch_one(&pool)
        .await
        .unwrap();
    let _ = empresa;
    let (s, v) = chamar(
        &a,
        Method::PUT,
        &format!("/perfis/{p}"),
        Some(&t),
        None,
        Some(json!({"nome": "Sem gestao", "permissoes": ["produto.ver"]})),
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("permissoes"))
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM perfil_permissao WHERE perfil_id = $1 AND permissao = 'usuario.gerenciar'")
        .bind(p)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn atribuicao_de_outra_empresa_422_e_cpf_duplicado_409(pool: PgPool) {
    let (a, _, _, t) = cenario(&pool).await;
    let (outra, filial_outra) = criar_empresa_teste(&pool, "45723174000110").await;
    let perfil_outra: Uuid =
        sqlx::query_scalar("INSERT INTO perfil (empresa_id, nome) VALUES ($1, 'P') RETURNING id")
            .bind(outra)
            .fetch_one(&pool)
            .await
            .unwrap();
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(novo("b@a.com", "11144477735", perfil_outra)),
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("atribuicoes"))
    );
    let p = perfil(&a, &t, "Vendedor").await;
    let mut c = novo("c@a.com", "11144477735", p);
    c["atribuicoes"] = json!([{"filial_id": filial_outra, "perfil_id": p}]);
    let (s, v) = chamar(&a, Method::POST, "/usuarios", Some(&t), None, Some(c)).await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("atribuicoes"))
    );
    let (s, _) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(novo("d@a.com", "11144477735", p)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, _) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(novo("e@a.com", "11144477735", p)),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn ids_de_outra_empresa_404(pool: PgPool) {
    let (a, _, _, t) = cenario(&pool).await;
    let (empresa_b, _) = criar_empresa_teste(&pool, "45723174000110").await;
    let usuario_b = criar_usuario_teste(
        &pool,
        empresa_b,
        "b@b.com",
        SENHA,
        &["usuario.gerenciar"],
        None,
    )
    .await;
    let perfil_b: Uuid =
        sqlx::query_scalar("SELECT perfil_id FROM atribuicao WHERE usuario_id = $1")
            .bind(usuario_b)
            .fetch_one(&pool)
            .await
            .unwrap();
    let corpo = json!({"nome": "Invadido", "permissoes": ["usuario.gerenciar"]});
    let (s, v) = chamar(
        &a,
        Method::PUT,
        &format!("/perfis/{perfil_b}"),
        Some(&t),
        None,
        Some(corpo),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    assert_eq!(v["codigo"], "NAO_ENCONTRADO");
    let uri = format!("/usuarios/{usuario_b}/desativar");
    let (s, v) = chamar(&a, Method::POST, &uri, Some(&t), None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    let ativo: bool = sqlx::query_scalar("SELECT ativo FROM usuario WHERE id = $1")
        .bind(usuario_b)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(ativo);
}

/// Colaborador inserido direto (superusuario), na situacao dada.
async fn colaborador(pool: &PgPool, empresa: Uuid, cpf: &str, desligado: bool) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO colaborador (empresa_id, nome, cpf, situacao, desligamento) \
         VALUES ($1, 'Beatriz', $2, CASE WHEN $3 THEN 'desligado' ELSE 'ativo' END, \
                 CASE WHEN $3 THEN current_date END) RETURNING id",
    )
    .bind(empresa)
    .bind(cpf)
    .bind(desligado)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn vinculado(email: &str, colaborador: Uuid, perfil: Uuid) -> Value {
    json!({"colaborador_id": colaborador, "email": email, "senha": "outra-senha-9",
           "atribuicoes": [{"filial_id": null, "perfil_id": perfil}]})
}

#[sqlx::test(migrations = "./migrations")]
async fn usuario_para_colaborador_existente(pool: PgPool) {
    let (a, empresa, _, t) = cenario(&pool).await;
    let p = perfil(&a, &t, "Vendedor").await;
    let c = colaborador(&pool, empresa, "52998224725", false).await;
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(vinculado("b@a.com", c, p)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["nome"], "Beatriz");
    let vinculo: Uuid =
        sqlx::query_scalar("SELECT colaborador_id FROM usuario WHERE email = 'b@a.com'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(vinculo, c);
    // Nenhum colaborador novo criado.
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM colaborador")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 2);
    assert_eq!(auditados(&pool, "criar", Some("usuario")).await, 1);
    let depois: Value = sqlx::query_scalar(
        "SELECT depois FROM auditoria WHERE acao = 'criar' AND entidade = 'usuario'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(depois["email"], "b@a.com");
    assert_eq!(depois["colaborador_id"], c.to_string());
    login(&a, "b@a.com", "outra-senha-9").await;

    // Segundo usuario no mesmo colaborador.
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(vinculado("c@a.com", c, p)),
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("colaborador_id"))
    );
    // Desligado.
    let d = colaborador(&pool, empresa, "11144477735", true).await;
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(vinculado("c@a.com", d, p)),
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("colaborador_id"))
    );
    // Inexistente (ou de outra empresa, escondido pelo RLS).
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(vinculado("c@a.com", Uuid::max(), p)),
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("colaborador_id"))
    );
    // Os dois jeitos juntos.
    let mut ambos = novo("c@a.com", "39053344705", p);
    ambos["colaborador_id"] = json!(d);
    let (s, v) = chamar(&a, Method::POST, "/usuarios", Some(&t), None, Some(ambos)).await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("colaborador_id"))
    );
    assert_eq!(auditados(&pool, "criar", Some("usuario")).await, 1);
    // nome + cpf continua criando colaborador minimo.
    let (s, v) = chamar(
        &a,
        Method::POST,
        "/usuarios",
        Some(&t),
        None,
        Some(novo("c@a.com", "39053344705", p)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let depois: Value = sqlx::query_scalar(
        "SELECT depois FROM auditoria WHERE acao = 'criar' AND entidade = 'usuario' \
         AND entidade_id = $1",
    )
    .bind(v["id"].as_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    let minimo: Uuid =
        sqlx::query_scalar("SELECT colaborador_id FROM usuario WHERE email = 'c@a.com'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(depois["colaborador_id"], minimo.to_string());
}

#[sqlx::test(migrations = "./migrations")]
async fn nao_reativa_usuario_de_colaborador_desligado(pool: PgPool) {
    let (a, empresa, _, t) = cenario(&pool).await;
    let b = criar_usuario_teste(&pool, empresa, "b@a.com", SENHA, &["produto.ver"], None).await;
    let (s, _) = chamar(
        &a,
        Method::POST,
        &format!("/usuarios/{b}/desativar"),
        Some(&t),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    sqlx::query(
        "UPDATE colaborador SET situacao = 'desligado', desligamento = current_date \
         WHERE id = (SELECT colaborador_id FROM usuario WHERE id = $1)",
    )
    .bind(b)
    .execute(&pool)
    .await
    .unwrap();
    let (s, v) = chamar(
        &a,
        Method::POST,
        &format!("/usuarios/{b}/reativar"),
        Some(&t),
        None,
        None,
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("colaborador_id"))
    );
    let ativo: bool = sqlx::query_scalar("SELECT ativo FROM usuario WHERE id = $1")
        .bind(b)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!ativo);
    assert_eq!(auditados(&pool, "reativar", None).await, 0);
}
