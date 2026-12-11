//! Erro padronizado da API: sempre JSON `{"codigo": "...", "campo": ...}`.
use axum::{
    Json,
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
            CodigoErro::PermissaoNegada | CodigoErro::FilialSemAcesso => StatusCode::FORBIDDEN,
            CodigoErro::NaoEncontrado => StatusCode::NOT_FOUND,
            CodigoErro::Conflito => StatusCode::CONFLICT,
            CodigoErro::DadosInvalidos => StatusCode::UNPROCESSABLE_ENTITY,
            CodigoErro::Interno => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for ErroApi {
    fn into_response(self) -> Response {
        let corpo = json!({ "codigo": self.codigo, "campo": self.campo });
        (self.status(), Json(corpo)).into_response()
    }
}

impl From<sqlx::Error> for ErroApi {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::RowNotFound => Self::novo(CodigoErro::NaoEncontrado),
            sqlx::Error::Database(d) if d.code().as_deref() == Some("23505") => {
                Self::novo(CodigoErro::Conflito)
            }
            _ => {
                tracing::error!(erro = %e, "erro de banco");
                Self::novo(CodigoErro::Interno)
            }
        }
    }
}
