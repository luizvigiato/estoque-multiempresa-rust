mod comum;

use api::{app, estado::Estado};
use axum::http::{Method, StatusCode};
use comum::chamar;
use serde_json::json;
use sqlx::PgPool;

fn com_docs(pool: PgPool) -> Estado {
    Estado {
        docs: true,
        ..Estado::novo(pool)
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn docs_desligada_por_padrao(pool: PgPool) {
    let a = app(Estado::novo(pool));
    for uri in ["/openapi.json", "/docs/"] {
        let (s, _) = chamar(&a, Method::GET, uri, None, None, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{uri}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn respostas_com_nosniff(pool: PgPool) {
    use tower::ServiceExt;
    let a = app(Estado::novo(pool));
    for uri in ["/saude", "/nao-existe"] {
        let req = axum::http::Request::get(uri)
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = a.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.headers()["x-content-type-options"], "nosniff", "{uri}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn saude_ok(pool: PgPool) {
    let a = app(Estado::novo(pool));
    let (s, v) = chamar(&a, Method::GET, "/saude", None, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v, json!({"status": "ok"}));
}

#[sqlx::test(migrations = "./migrations")]
async fn openapi_lista_saude(pool: PgPool) {
    let a = app(com_docs(pool));
    let (s, v) = chamar(&a, Method::GET, "/openapi.json", None, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["paths"]["/saude"].is_object());
}

#[sqlx::test(migrations = "./migrations")]
async fn openapi_tem_dtos_do_dominio(pool: PgPool) {
    let a = app(com_docs(pool));
    let (_, v) = chamar(&a, Method::GET, "/openapi.json", None, None, None).await;
    let esquemas = &v["components"]["schemas"];
    for nome in [
        "PedidoLogin",
        "RespostaEu",
        "PaginaAuditoria",
        "ResultadoVerificacao",
        "PerfilSaida",
    ] {
        assert!(esquemas[nome].is_object(), "{nome} ausente");
    }
    assert_eq!(
        esquemas["PerfilSaida"]["properties"]["permissoes"]["items"]["type"],
        "string"
    );
    let params = v["paths"]["/auditoria"]["get"]["parameters"]
        .as_array()
        .unwrap();
    assert!(
        params
            .iter()
            .any(|p| p["name"] == "limite" && p["in"] == "query")
    );
}
