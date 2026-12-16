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
        crate::auth::rotas::trocar_senha,
        crate::auth::dois_fatores::segundo_fator,
        crate::auth::dois_fatores::iniciar_ativacao,
        crate::auth::dois_fatores::confirmar_ativacao,
        crate::auth::dois_fatores::desativar,
        crate::auth::dois_fatores::remover,
        crate::rotas::auditoria::listar,
        crate::rotas::auditoria::verificar,
        crate::rotas::empresa::obter,
        crate::rotas::empresa::atualizar,
        crate::rotas::empresa::obter_qualidade,
        crate::rotas::empresa::atualizar_qualidade,
        crate::rotas::filiais::listar,
        crate::rotas::filiais::criar,
        crate::rotas::filiais::atualizar,
        crate::rotas::produtos::listar,
        crate::rotas::produtos::obter,
        crate::rotas::produtos::criar,
        crate::rotas::produtos::atualizar,
        crate::rotas::produtos::minimo,
        crate::rotas::parceiros::listar,
        crate::rotas::parceiros::obter,
        crate::rotas::parceiros::criar,
        crate::rotas::parceiros::atualizar,
        crate::rotas::parceiros::situacao,
        crate::rotas::parceiros::produtos,
        crate::rotas::parceiros::definir_produtos,
        crate::rotas::qualidade::avaliacoes,
        crate::rotas::qualidade::avaliar,
        crate::rotas::qualidade::obter,
        crate::rotas::qualidade::historico,
        crate::rotas::qualidade::ranking,
        crate::rotas::notas::listar,
        crate::rotas::notas::obter,
        crate::rotas::notas::criar,
        crate::rotas::notas::estornar,
        crate::rotas::documentos::criar,
        crate::rotas::documentos::listar,
        crate::rotas::documentos::vencendo,
        crate::rotas::documentos::conteudo,
        crate::rotas::documentos::remover,
        crate::rotas::estoque::saldos,
        crate::rotas::estoque::lotes,
        crate::rotas::estoque::series,
        crate::rotas::estoque::ajustar,
        crate::rotas::estoque::linha_do_tempo,
        crate::rotas::transferencias::criar,
        crate::rotas::transferencias::listar,
        crate::rotas::transferencias::obter,
        crate::rotas::transferencias::em_transito,
        crate::rotas::transferencias::receber,
        crate::rotas::transferencias::cancelar,
        crate::rotas::perfis::listar,
        crate::rotas::perfis::criar,
        crate::rotas::perfis::atualizar,
        crate::rotas::perfis::excluir,
        crate::rotas::usuarios::listar,
        crate::rotas::usuarios::criar,
        crate::rotas::usuarios::atribuicoes,
        crate::rotas::usuarios::desativar,
        crate::rotas::usuarios::reativar,
        crate::rotas::usuarios::redefinir_senha,
        crate::rotas::colaboradores::listar,
        crate::rotas::colaboradores::obter,
        crate::rotas::colaboradores::criar,
        crate::rotas::colaboradores::atualizar,
        crate::rotas::colaboradores::situacao,
        crate::rotas::colaboradores::ver_sensiveis,
        crate::rotas::colaboradores::atualizar_sensiveis,
        crate::rotas::ferias::listar,
        crate::rotas::ferias::registrar,
        crate::rotas::ferias::cancelar,
        crate::rotas::relatorios::relatorio,
        crate::rotas::painel::painel,
    ),
    modifiers(&EsquemaBearer),
)]
pub struct ApiDoc;
