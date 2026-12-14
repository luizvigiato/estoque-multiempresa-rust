mod comum;

use api::{app, estado::Estado};
use axum::http::{Method, StatusCode};
use comum::chamar;
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrations = "./migrations")]
async fn saude_ok(pool: PgPool) {
    let a = app(Estado::novo(pool));
    let (s, v) = chamar(&a, Method::GET, "/saude", None, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v, json!({"status": "ok"}));
}

#[sqlx::test(migrations = "./migrations")]
async fn openapi_lista_saude(pool: PgPool) {
    let a = app(Estado::novo(pool));
    let (s, v) = chamar(&a, Method::GET, "/openapi.json", None, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["paths"]["/saude"].is_object());
}

#[sqlx::test(migrations = "./migrations")]
async fn openapi_tem_dtos_do_dominio(pool: PgPool) {
    let a = app(Estado::novo(pool));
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
