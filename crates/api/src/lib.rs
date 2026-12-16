//! API HTTP do estoque.
pub mod arquivos;
pub mod auditoria;
pub mod auth;
pub mod config;
pub mod db;
pub mod erro;
pub mod estado;
pub mod estoque;
pub mod openapi;
pub mod pdf;
pub mod rotas;

use std::time::Duration;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::{HeaderValue, StatusCode, header},
    routing::{delete, get, post, put},
};
use dominio::erros::CodigoErro;
use erro::ErroApi;
use estado::Estado;
use tower_http::{set_header::SetResponseHeaderLayer, timeout::TimeoutLayer, trace::TraceLayer};
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

pub fn app(estado: Estado) -> Router {
    // Gera o hash ficticio agora, nao no primeiro login com e-mail desconhecido.
    std::sync::LazyLock::force(&auth::rotas::HASH_FICTICIO);
    // Documentacao so quando pedida: em producao nao entrega o mapa da API.
    let rotas = if estado.docs {
        roteador().merge(SwaggerUi::new("/docs").url("/openapi.json", openapi::ApiDoc::openapi()))
    } else {
        roteador()
    };
    rotas
        .fallback(|| async { ErroApi::novo(CodigoErro::NaoEncontrado) })
        .method_not_allowed_fallback(|| async { ErroApi::novo(CodigoErro::MetodoNaoPermitido) })
        // Explicito (igual ao padrao do axum): uma nota com 500 itens e series cabe com folga.
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(erro::camada_panico())
        // Navegador nao reinterpreta o JSON como HTML/script.
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(estado)
}

#[expect(clippy::too_many_lines, reason = "tabela de rotas")]
fn roteador() -> Router<Estado> {
    Router::new()
        .route("/saude", get(rotas::saude::saude))
        .route("/auth/login", post(auth::rotas::login))
        .route("/auth/logout", post(auth::rotas::logout))
        .route("/auth/eu", get(auth::rotas::eu))
        .route("/auth/senha", post(auth::rotas::trocar_senha))
        .route("/auth/2fa", post(auth::dois_fatores::segundo_fator))
        .route(
            "/auth/2fa/iniciar",
            post(auth::dois_fatores::iniciar_ativacao),
        )
        .route(
            "/auth/2fa/confirmar",
            post(auth::dois_fatores::confirmar_ativacao),
        )
        .route("/auth/2fa/desativar", post(auth::dois_fatores::desativar))
        .route(
            "/usuarios/{id}/2fa/remover",
            post(auth::dois_fatores::remover),
        )
        .route("/auditoria", get(rotas::auditoria::listar))
        .route("/auditoria/verificar", get(rotas::auditoria::verificar))
        .route(
            "/empresa",
            get(rotas::empresa::obter).put(rotas::empresa::atualizar),
        )
        .route(
            "/empresa/qualidade",
            get(rotas::empresa::obter_qualidade).put(rotas::empresa::atualizar_qualidade),
        )
        .route(
            "/filiais",
            get(rotas::filiais::listar).post(rotas::filiais::criar),
        )
        .route("/filiais/{id}", put(rotas::filiais::atualizar))
        .route(
            "/produtos",
            get(rotas::produtos::listar).post(rotas::produtos::criar),
        )
        .route(
            "/produtos/{id}",
            get(rotas::produtos::obter).put(rotas::produtos::atualizar),
        )
        .route("/produtos/{id}/minimo", put(rotas::produtos::minimo))
        .route(
            "/parceiros",
            get(rotas::parceiros::listar).post(rotas::parceiros::criar),
        )
        .route(
            "/parceiros/{id}",
            get(rotas::parceiros::obter).put(rotas::parceiros::atualizar),
        )
        .route("/parceiros/{id}/situacao", post(rotas::parceiros::situacao))
        .route(
            "/parceiros/{id}/produtos",
            get(rotas::parceiros::produtos).put(rotas::parceiros::definir_produtos),
        )
        .route(
            "/parceiros/{id}/avaliacoes",
            get(rotas::qualidade::avaliacoes).post(rotas::qualidade::avaliar),
        )
        .route("/parceiros/{id}/qualidade", get(rotas::qualidade::obter))
        .route(
            "/parceiros/{id}/qualidade/historico",
            get(rotas::qualidade::historico),
        )
        .route("/fornecedores/qualidade", get(rotas::qualidade::ranking))
        .route(
            "/notas",
            get(rotas::notas::listar).post(rotas::notas::criar),
        )
        .route("/notas/{id}", get(rotas::notas::obter))
        .route("/notas/{id}/estornar", post(rotas::notas::estornar))
        .route("/documentos", get(rotas::documentos::listar))
        .route("/documentos/vencendo", get(rotas::documentos::vencendo))
        .route("/documentos/{id}", delete(rotas::documentos::remover))
        .route(
            "/documentos/{id}/conteudo",
            get(rotas::documentos::conteudo),
        )
        .route("/estoque/saldos", get(rotas::estoque::saldos))
        .route("/estoque/lotes", get(rotas::estoque::lotes))
        .route("/estoque/series", get(rotas::estoque::series))
        .route("/estoque/ajustes", post(rotas::estoque::ajustar))
        .route(
            "/estoque/em-transito",
            get(rotas::transferencias::em_transito),
        )
        .route(
            "/transferencias",
            get(rotas::transferencias::listar).post(rotas::transferencias::criar),
        )
        .route("/transferencias/{id}", get(rotas::transferencias::obter))
        .route(
            "/transferencias/{id}/receber",
            post(rotas::transferencias::receber),
        )
        .route(
            "/transferencias/{id}/cancelar",
            post(rotas::transferencias::cancelar),
        )
        .route(
            "/produtos/{id}/linha-do-tempo",
            get(rotas::estoque::linha_do_tempo),
        )
        .route(
            "/perfis",
            get(rotas::perfis::listar).post(rotas::perfis::criar),
        )
        .route(
            "/perfis/{id}",
            put(rotas::perfis::atualizar).delete(rotas::perfis::excluir),
        )
        .route(
            "/usuarios",
            get(rotas::usuarios::listar).post(rotas::usuarios::criar),
        )
        .route(
            "/usuarios/{id}/atribuicoes",
            put(rotas::usuarios::atribuicoes),
        )
        .route("/usuarios/{id}/desativar", post(rotas::usuarios::desativar))
        .route("/usuarios/{id}/reativar", post(rotas::usuarios::reativar))
        .route(
            "/usuarios/{id}/senha",
            post(rotas::usuarios::redefinir_senha),
        )
        .route(
            "/colaboradores",
            get(rotas::colaboradores::listar).post(rotas::colaboradores::criar),
        )
        .route(
            "/colaboradores/{id}",
            get(rotas::colaboradores::obter).put(rotas::colaboradores::atualizar),
        )
        .route(
            "/colaboradores/{id}/situacao",
            post(rotas::colaboradores::situacao),
        )
        .route(
            "/colaboradores/{id}/sensiveis",
            get(rotas::colaboradores::ver_sensiveis).put(rotas::colaboradores::atualizar_sensiveis),
        )
        .route(
            "/colaboradores/{id}/ferias",
            get(rotas::ferias::listar).post(rotas::ferias::registrar),
        )
        .route("/ferias/{id}/cancelar", post(rotas::ferias::cancelar))
        .route("/relatorios/{tipo}", get(rotas::relatorios::relatorio))
        .route("/painel", get(rotas::painel::painel))
        // Cliente lento ou consulta presa nao seguram conexao e transacao para sempre.
        // So vale para as rotas acima: o envio de documento tem prazo proprio.
        .route_layer(prazo(30))
        .route(
            "/documentos",
            // Unico corpo grande da API: arquivo de ate 10 MB mais os campos, em link lento.
            post(rotas::documentos::criar)
                .route_layer(DefaultBodyLimit::max(11 * 1024 * 1024))
                .route_layer(prazo(120)),
        )
}

fn prazo(segundos: u64) -> TimeoutLayer {
    TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, Duration::from_secs(segundos))
}
