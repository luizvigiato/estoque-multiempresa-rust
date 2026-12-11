//! Codigos de erro compartilhados entre a API e o app desktop.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CodigoErro {
    NaoAutenticado,
    CredenciaisInvalidas,
    UsuarioBloqueado,
    PermissaoNegada,
    FilialSemAcesso,
    NaoEncontrado,
    MetodoNaoPermitido,
    Conflito,
    DadosInvalidos,
    Interno,
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn serializa_em_screaming_snake_case() {
        let v = serde_json::to_string(&CodigoErro::FilialSemAcesso).unwrap();
        assert_eq!(v, "\"FILIAL_SEM_ACESSO\"");
    }
}
