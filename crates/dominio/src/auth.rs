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
    /// 2FA TOTP ativo.
    #[serde(default)]
    pub dois_fatores: bool,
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

/// `POST /auth/login` de usuario com 2FA (status 202): a senha conferiu; falta o codigo em
/// `POST /auth/2fa`. Sem `Debug` de proposito: o desafio vale como meia credencial.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DesafioLogin {
    pub desafio: String,
    pub expira_em: DateTime<Utc>,
}

/// `POST /auth/2fa`: codigo de 6 digitos do aplicativo ou um codigo de recuperacao.
/// Sem `Debug` de proposito.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CodigoDoisFatores {
    pub desafio: String,
    pub codigo: String,
}

/// `POST /auth/2fa/iniciar`: segredo em base32 e a URI `otpauth://` (para QR). Sem `Debug`.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct InicioDoisFatores {
    pub segredo: String,
    pub uri: String,
}

/// `POST /auth/2fa/confirmar`. Sem `Debug` de proposito.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConfirmacaoDoisFatores {
    pub codigo: String,
}

/// Codigos de recuperacao, mostrados uma vez so. Sem `Debug` de proposito.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CodigosRecuperacao {
    pub codigos: Vec<String>,
}

/// Senha atual: `POST /auth/2fa/iniciar` e `POST /auth/2fa/desativar`. Sem `Debug` de proposito.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SenhaDoisFatores {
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
