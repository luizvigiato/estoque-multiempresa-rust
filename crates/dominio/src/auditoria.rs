//! DTOs da trilha de auditoria (`/auditoria`, `/auditoria/verificar`).
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Filtros de `GET /auditoria` (query string).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct FiltroAuditoria {
    pub entidade: Option<String>,
    pub entidade_id: Option<String>,
    pub usuario_id: Option<Uuid>,
    /// Inclusivo (RFC 3339).
    pub de: Option<DateTime<Utc>>,
    /// Inclusivo (RFC 3339).
    pub ate: Option<DateTime<Utc>>,
    /// Cursor: so eventos com id menor que este.
    pub antes_de_id: Option<i64>,
    /// Padrao 50; valores fora de 1..=200 sao ajustados ao intervalo.
    pub limite: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemAuditoria {
    pub id: i64,
    pub criado_em: DateTime<Utc>,
    pub usuario_id: Option<Uuid>,
    pub usuario_email: Option<String>,
    pub acao: String,
    pub entidade: String,
    pub entidade_id: String,
    pub antes: Option<Value>,
    pub depois: Option<Value>,
    pub ip: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PaginaAuditoria {
    pub itens: Vec<ItemAuditoria>,
    /// Passe como `antes_de_id` para a proxima pagina; nulo na ultima.
    pub proximo: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ResultadoVerificacao {
    pub valida: bool,
    pub primeiro_invalido: Option<i64>,
}
