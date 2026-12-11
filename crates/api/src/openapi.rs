//! Documentacao `OpenAPI`; novas rotas entram em `paths(...)`.
use utoipa::OpenApi;

#[derive(OpenApi)]
#[openapi(paths(
    crate::rotas::saude::saude,
    crate::auth::rotas::login,
    crate::auth::rotas::logout,
))]
pub struct ApiDoc;
