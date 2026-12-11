use axum::{Json, extract::State};
use serde_json::{Value, json};

use crate::{erro::ErroApi, estado::Estado};

/// Verifica que a API e o banco respondem.
#[utoipa::path(get, path = "/saude", responses((status = 200, description = "API e banco no ar")))]
pub async fn saude(State(estado): State<Estado>) -> Result<Json<Value>, ErroApi> {
    sqlx::query("SELECT 1").execute(&estado.pool).await?;
    Ok(Json(json!({ "status": "ok" })))
}
