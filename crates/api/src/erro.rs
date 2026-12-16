//! Erro padronizado da API: sempre JSON `{"codigo": "...", "campo": ...}`.
use axum::{
    extract::{FromRequest, FromRequestParts, Request},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use dominio::erros::CodigoErro;
use serde_json::json;

#[derive(Debug)]
pub struct ErroApi {
    pub codigo: CodigoErro,
    pub campo: Option<String>,
}

impl ErroApi {
    #[must_use]
    pub fn novo(codigo: CodigoErro) -> Self {
        Self {
            codigo,
            campo: None,
        }
    }

    #[must_use]
    pub fn com_campo(codigo: CodigoErro, campo: impl Into<String>) -> Self {
        Self {
            codigo,
            campo: Some(campo.into()),
        }
    }

    fn status(&self) -> StatusCode {
        match self.codigo {
            CodigoErro::NaoAutenticado | CodigoErro::CredenciaisInvalidas => {
                StatusCode::UNAUTHORIZED
            }
            CodigoErro::UsuarioBloqueado => StatusCode::LOCKED,
            CodigoErro::PermissaoNegada
            | CodigoErro::FilialSemAcesso
            | CodigoErro::SenhaExpirada => StatusCode::FORBIDDEN,
            CodigoErro::NaoEncontrado => StatusCode::NOT_FOUND,
            CodigoErro::MetodoNaoPermitido => StatusCode::METHOD_NOT_ALLOWED,
            CodigoErro::Conflito => StatusCode::CONFLICT,
            CodigoErro::DadosInvalidos
            | CodigoErro::EstoqueSaldoInsuficiente
            | CodigoErro::FilialObrigatoria
            | CodigoErro::FornecedorIndisponivel
            | CodigoErro::RelatorioGrandeDemais => StatusCode::UNPROCESSABLE_ENTITY,
            CodigoErro::Interno => StatusCode::INTERNAL_SERVER_ERROR,
            CodigoErro::ServidorOcupado | CodigoErro::Indisponivel => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            CodigoErro::ArquivoGrandeDemais => StatusCode::PAYLOAD_TOO_LARGE,
            CodigoErro::MuitasTentativas => StatusCode::TOO_MANY_REQUESTS,
        }
    }
}

impl IntoResponse for ErroApi {
    fn into_response(self) -> Response {
        let corpo = json!({ "codigo": self.codigo, "campo": self.campo });
        (self.status(), axum::Json(corpo)).into_response()
    }
}

/// Restricao `UNIQUE` -> campo apontado no `CONFLITO`.
pub const CAMPOS_UNICOS: &[(&str, &str)] = &[
    ("produto_empresa_id_codigo_key", "codigo"),
    ("produto_empresa_id_ean_key", "ean"),
    ("parceiro_empresa_id_documento_key", "documento"),
    ("colaborador_empresa_id_cpf_key", "cpf"),
    // Dois usuarios criados ao mesmo tempo para o mesmo colaborador.
    ("usuario_colaborador_id_key", "colaborador_id"),
    ("usuario_empresa_email_unico", "email"),
    (
        "nota_empresa_id_parceiro_id_tipo_serie_numero_key",
        "numero",
    ),
    ("nota_empresa_id_chave_key", "chave"),
    // Corrida de entradas criando a mesma serie; `no_item` faz virar `itens[i].series`.
    ("serie_empresa_id_produto_id_numero_key", "series"),
];

impl From<sqlx::Error> for ErroApi {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::RowNotFound => Self::novo(CodigoErro::NaoEncontrado),
            sqlx::Error::Database(d) if d.code().as_deref() == Some("23505") => Self {
                codigo: CodigoErro::Conflito,
                campo: CAMPOS_UNICOS
                    .iter()
                    .find(|(r, _)| d.constraint() == Some(*r))
                    .map(|(_, c)| (*c).to_owned()),
            },
            // Deadlock ou falha de serializacao: o cliente pode repetir.
            sqlx::Error::Database(d) if matches!(d.code().as_deref(), Some("40P01" | "40001")) => {
                Self::novo(CodigoErro::Conflito)
            }
            // CHECK do saldo (o trigger do livro-razao barra saida sem saldo). Outras
            // violacoes de CHECK sao falha de validacao da API e seguem como INTERNO.
            sqlx::Error::Database(d)
                if d.code().as_deref() == Some("23514")
                    && matches!(
                        d.constraint(),
                        Some("saldo_nao_negativo" | "saldo_lote_nao_negativo")
                    ) =>
            {
                Self::novo(CodigoErro::EstoqueSaldoInsuficiente)
            }
            // Classe 22: dado recusado pelo banco (ex.: byte nulo em texto, 22021/22P05; data
            // fora do alcance do `date`, 22008).
            sqlx::Error::Database(d) if d.code().is_some_and(|c| c.starts_with("22")) => {
                Self::novo(CodigoErro::DadosInvalidos)
            }
            _ => {
                tracing::error!(erro = %e, "erro de banco");
                Self::novo(CodigoErro::Interno)
            }
        }
    }
}

/// Corpo JSON de entrada; qualquer rejeicao vira 422 `DADOS_INVALIDOS`.
pub struct Json<T>(pub T);

impl<S: Send + Sync, T: serde::de::DeserializeOwned> FromRequest<S> for Json<T> {
    type Rejection = ErroApi;

    async fn from_request(req: Request, estado: &S) -> Result<Self, ErroApi> {
        axum::Json::<T>::from_request(req, estado)
            .await
            .map(|axum::Json(v)| Self(v))
            .map_err(|_| ErroApi::novo(CodigoErro::DadosInvalidos))
    }
}

/// Query string de entrada; qualquer rejeicao vira 422 `DADOS_INVALIDOS`.
pub struct Query<T>(pub T);

impl<S: Send + Sync, T: serde::de::DeserializeOwned> FromRequestParts<S> for Query<T> {
    type Rejection = ErroApi;

    async fn from_request_parts(
        partes: &mut axum::http::request::Parts,
        estado: &S,
    ) -> Result<Self, ErroApi> {
        axum::extract::Query::<T>::from_request_parts(partes, estado)
            .await
            .map(|axum::extract::Query(v)| Self(v))
            .map_err(|_| ErroApi::novo(CodigoErro::DadosInvalidos))
    }
}

/// Parametro de caminho; rejeicao vira 404 `NAO_ENCONTRADO` (id malformado equivale a inexistente).
pub struct Path<T>(pub T);

impl<S: Send + Sync, T: serde::de::DeserializeOwned + Send> FromRequestParts<S> for Path<T> {
    type Rejection = ErroApi;

    async fn from_request_parts(
        partes: &mut axum::http::request::Parts,
        estado: &S,
    ) -> Result<Self, ErroApi> {
        axum::extract::Path::<T>::from_request_parts(partes, estado)
            .await
            .map(|axum::extract::Path(v)| Self(v))
            .map_err(|_| ErroApi::novo(CodigoErro::NaoEncontrado))
    }
}

type Panico = Box<dyn std::any::Any + Send + 'static>;

fn resposta_panico(_: Panico) -> Response {
    tracing::error!("panico em handler");
    ErroApi::novo(CodigoErro::Interno).into_response()
}

/// Panico em handler vira 500 `{"codigo":"INTERNO"}` em vez de derrubar a conexao.
#[must_use]
pub fn camada_panico() -> tower_http::catch_panic::CatchPanicLayer<fn(Panico) -> Response> {
    tower_http::catch_panic::CatchPanicLayer::custom(resposta_panico as fn(Panico) -> Response)
}
