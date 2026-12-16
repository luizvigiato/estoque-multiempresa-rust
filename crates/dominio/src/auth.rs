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
    /// Senha temporaria: a sessao so troca a senha (`POST /auth/senha`) ou sai.
    #[serde(default)]
    pub trocar_senha: bool,
}

/// Tamanho aceito para senha nova, em caracteres.
pub const SENHA_MIN: usize = 10;
pub const SENHA_MAX: usize = 128;

/// `true` se a senha nova cabe nos limites de tamanho.
#[must_use]
pub fn senha_valida(senha: &str) -> bool {
    (SENHA_MIN..=SENHA_MAX).contains(&senha.chars().count())
}

/// `POST /auth/senha`. Sem `Debug` de proposito: carrega senhas em texto.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TrocaSenha {
    pub atual: String,
    pub nova: String,
}

/// `POST /usuarios/{id}/senha`: senha temporaria. Sem `Debug` de proposito.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NovaSenha {
    pub senha: String,
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn limites_da_senha() {
        assert!(!senha_valida(&"a".repeat(9)));
        assert!(senha_valida(&"a".repeat(10)));
        assert!(
            senha_valida(&"ç".repeat(128)),
            "conta caracteres, nao bytes"
        );
        assert!(!senha_valida(&"a".repeat(129)));
    }
}
