//! DTOs de autenticacao (`/auth/login`, `/auth/eu`).
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::permissoes::Permissao;

/// Sem `Debug` de proposito: carrega a senha em texto.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PedidoLogin {
    /// CNPJ da empresa, com ou sem mascara.
    pub cnpj: String,
    pub email: String,
    pub senha: String,
}

/// Sem `Debug` de proposito: carrega o token da sessao.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RespostaLogin {
    pub token: String,
    pub expira_em: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EuUsuario {
    pub id: Uuid,
    pub email: String,
    pub nome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EuEmpresa {
    pub id: Uuid,
    pub nome_fantasia: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EuAtribuicao {
    pub filial_id: Option<Uuid>,
    pub filial_nome: Option<String>,
    pub perfil: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub permissoes: Vec<Permissao>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RespostaEu {
    pub usuario: EuUsuario,
    pub empresa: EuEmpresa,
    pub atribuicoes: Vec<EuAtribuicao>,
}
