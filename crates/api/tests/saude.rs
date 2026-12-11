mod comum;

use api::{app, estado::Estado};
use axum::http::{Method, StatusCode};
use comum::chamar;
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrations = "./migrations")]
async fn saude_ok(pool: PgPool) {
    let a = app(Estado { pool });
    let (s, v) = chamar(&a, Method::GET, "/saude", None, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v, json!({"status": "ok"}));
}

#[sqlx::test(migrations = "./migrations")]
async fn openapi_lista_saude(pool: PgPool) {
    let a = app(Estado { pool });
    let (s, v) = chamar(&a, Method::GET, "/openapi.json", None, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["paths"]["/saude"].is_object());
}
