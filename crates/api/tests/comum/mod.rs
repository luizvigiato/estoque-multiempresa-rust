#![allow(dead_code)] // cada binario de teste usa um subconjunto

use sqlx::PgPool;
use uuid::Uuid;

/// Insere empresa e filial matriz como superusuario (fora do RLS).
pub async fn criar_empresa_teste(pool: &PgPool, cnpj: &str) -> (Uuid, Uuid) {
    let empresa: Uuid = sqlx::query_scalar(
        "INSERT INTO empresa (razao_social, nome_fantasia, cnpj, regime_tributario) \
         VALUES ('Razao', 'Fantasia', $1, 'simples') RETURNING id",
    )
    .bind(cnpj)
    .fetch_one(pool)
    .await
    .unwrap();
    let filial: Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj, matriz) VALUES ($1, 'Matriz', $2, true) RETURNING id",
    )
    .bind(empresa)
    .bind(cnpj)
    .fetch_one(pool)
    .await
    .unwrap();
    (empresa, filial)
}

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

/// Chama a API em memoria; corpo vazio vira `Value::Null`.
pub async fn chamar(
    app: &Router,
    metodo: Method,
    uri: &str,
    token: Option<&str>,
    filial: Option<Uuid>,
    corpo: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(metodo).uri(uri);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    if let Some(f) = filial {
        req = req.header("x-filial-id", f.to_string());
    }
    let corpo = match corpo {
        Some(v) => {
            req = req.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = app.clone().oneshot(req.body(corpo).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, json)
}
