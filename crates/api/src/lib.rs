//! API HTTP do estoque.
pub mod auditoria;
pub mod config;
pub mod db;
pub mod erro;
pub mod estado;
pub mod openapi;
pub mod rotas;

use axum::{Router, routing::get};
use estado::Estado;
use tower_http::trace::TraceLayer;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

pub fn app(estado: Estado) -> Router {
    Router::new()
        .route("/saude", get(rotas::saude::saude))
        .merge(SwaggerUi::new("/docs").url("/openapi.json", openapi::ApiDoc::openapi()))
        .layer(TraceLayer::new_for_http())
        .with_state(estado)
}
