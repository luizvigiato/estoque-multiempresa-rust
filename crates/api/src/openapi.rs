//! Documentacao `OpenAPI`; novas rotas entram em `paths(...)`.
use utoipa::OpenApi;

#[derive(OpenApi)]
#[openapi(paths(crate::rotas::saude::saude))]
pub struct ApiDoc;
