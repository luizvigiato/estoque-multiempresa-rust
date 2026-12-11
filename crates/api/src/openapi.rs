//! Documentacao `OpenAPI`; novas rotas entram em `paths(...)`.
use utoipa::{
    Modify, OpenApi,
    openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme},
};

struct EsquemaBearer;

impl Modify for EsquemaBearer {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        openapi
            .components
            .get_or_insert_default()
            .add_security_scheme(
                "bearer",
                SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build()),
            );
    }
}

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::rotas::saude::saude,
        crate::auth::rotas::login,
        crate::auth::rotas::logout,
        crate::auth::rotas::eu,
        crate::rotas::auditoria::listar,
        crate::rotas::auditoria::verificar,
        crate::rotas::empresa::obter,
        crate::rotas::empresa::atualizar,
        crate::rotas::filiais::listar,
        crate::rotas::filiais::criar,
        crate::rotas::filiais::atualizar,
        crate::rotas::perfis::listar,
        crate::rotas::perfis::criar,
        crate::rotas::perfis::atualizar,
        crate::rotas::perfis::excluir,
        crate::rotas::usuarios::listar,
        crate::rotas::usuarios::criar,
        crate::rotas::usuarios::atribuicoes,
        crate::rotas::usuarios::desativar,
        crate::rotas::usuarios::reativar,
    ),
    modifiers(&EsquemaBearer),
)]
pub struct ApiDoc;
