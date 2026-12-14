mod comum;

use api::{app, auth::Autenticado, estado::Estado};
use axum::{
    extract::FromRequestParts,
    http::{Method, Request, StatusCode},
};
use comum::{adicionar_atribuicao, chamar, criar_empresa_teste, criar_usuario_teste, login};
use dominio::permissoes::Permissao;
use sqlx::PgPool;
use uuid::Uuid;

const EMAIL: &str = "ana@exemplo.com";
const SENHA: &str = "senha-forte-123";

async fn nova_filial(pool: &PgPool, empresa: Uuid, nome: &str, cnpj: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(empresa)
    .bind(nome)
    .bind(cnpj)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn autenticar(
    estado: &Estado,
    token: &str,
    filial: Uuid,
) -> Result<Autenticado, api::erro::ErroApi> {
    let req = Request::builder()
        .header("authorization", format!("Bearer {token}"))
        .header("x-filial-id", filial.to_string())
        .body(())
        .unwrap();
    let (mut parts, ()) = req.into_parts();
    Autenticado::from_request_parts(&mut parts, estado).await
}

#[sqlx::test(migrations = "./migrations")]
async fn eu_lista_atribuicoes(pool: PgPool) {
    let (empresa, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    let u = criar_usuario_teste(
        &pool,
        empresa,
        EMAIL,
        SENHA,
        &["produto.ver", "inexistente.x"],
        None,
    )
    .await;
    adicionar_atribuicao(&pool, empresa, u, &["estoque.ajustar"], Some(matriz)).await;
    let a = app(Estado::novo(pool));
    let token = login(&a, EMAIL, SENHA).await;
    let (s, v) = chamar(&a, Method::GET, "/auth/eu", Some(&token), None, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["atribuicoes"].as_array().unwrap().len(), 2);
    assert_eq!(v["usuario"]["email"], EMAIL);
    assert_eq!(v["empresa"]["nome_fantasia"], "Fantasia");
    let globais = v["atribuicoes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["filial_id"].is_null())
        .unwrap();
    assert_eq!(globais["permissoes"], serde_json::json!(["produto.ver"]));
}

#[sqlx::test(migrations = "./migrations")]
async fn filial_sem_atribuicao_403(pool: PgPool) {
    let (empresa, x) = criar_empresa_teste(&pool, "11222333000181").await;
    let y = nova_filial(&pool, empresa, "Y", "45723174000110").await;
    let (_, outra) = criar_empresa_teste(&pool, "99999999000191").await;
    criar_usuario_teste(&pool, empresa, EMAIL, SENHA, &["produto.ver"], Some(x)).await;
    let a = app(Estado::novo(pool));
    let token = login(&a, EMAIL, SENHA).await;
    for f in [y, outra] {
        let (s, v) = chamar(&a, Method::GET, "/auth/eu", Some(&token), Some(f), None).await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        assert_eq!(v["codigo"], "FILIAL_SEM_ACESSO");
    }
    let (s, _) = chamar(&a, Method::GET, "/auth/eu", Some(&token), Some(x), None).await;
    assert_eq!(s, StatusCode::OK);
    // cabecalho malformado
    let req = Request::builder()
        .uri("/auth/eu")
        .header("authorization", format!("Bearer {token}"))
        .header("x-filial-id", "lixo")
        .body(axum::body::Body::empty())
        .unwrap();
    let r = tower::ServiceExt::oneshot(a.clone(), req).await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn permissao_por_filial(pool: PgPool) {
    let (empresa, x) = criar_empresa_teste(&pool, "11222333000181").await;
    let y = nova_filial(&pool, empresa, "Y", "45723174000110").await;
    let u = criar_usuario_teste(&pool, empresa, EMAIL, SENHA, &["estoque.ajustar"], Some(x)).await;
    adicionar_atribuicao(&pool, empresa, u, &["produto.ver"], Some(y)).await;
    let estado = Estado::novo(pool);
    let a = app(estado.clone());
    let token = login(&a, EMAIL, SENHA).await;
    let em_x = autenticar(&estado, &token, x).await.unwrap();
    assert!(em_x.exigir(Permissao::EstoqueAjustar).is_ok());
    let em_y = autenticar(&estado, &token, y).await.unwrap();
    assert!(!em_y.permissoes.contains(&Permissao::EstoqueAjustar));
    assert!(em_y.exigir(Permissao::EstoqueAjustar).is_err());
}
