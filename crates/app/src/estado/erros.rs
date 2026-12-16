use crate::cliente::ErroCliente;
use dominio::erros::CodigoErro;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Efeito {
    Nenhum,
    EncerrarSessao,
    /// Sessao com senha temporaria (`SENHA_EXPIRADA`): vai para a troca obrigatoria.
    TrocarSenha,
}

/// `(chave para Mensagens.erro, campo, efeito)`.
#[must_use]
pub fn tratar_erro(e: &ErroCliente) -> (String, Option<String>, Efeito) {
    match e {
        ErroCliente::Api { codigo, campo } => (
            e.to_string(),
            campo.clone(),
            match codigo {
                CodigoErro::NaoAutenticado => Efeito::EncerrarSessao,
                CodigoErro::SenhaExpirada => Efeito::TrocarSenha,
                _ => Efeito::Nenhum,
            },
        ),
        _ => (e.to_string(), None, Efeito::Nenhum),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn nao_autenticado_encerra_sessao() {
        let e = ErroCliente::Api {
            codigo: CodigoErro::NaoAutenticado,
            campo: None,
        };
        assert_eq!(tratar_erro(&e).2, Efeito::EncerrarSessao);
    }

    #[test]
    fn senha_expirada_leva_a_troca() {
        let e = ErroCliente::Api {
            codigo: CodigoErro::SenhaExpirada,
            campo: None,
        };
        assert_eq!(tratar_erro(&e).2, Efeito::TrocarSenha);
    }

    #[test]
    fn mensagem_para_erro() {
        let (chave, campo, efeito) = tratar_erro(&ErroCliente::Rede);
        assert_eq!(
            (chave.as_str(), campo, efeito),
            ("REDE", None, Efeito::Nenhum)
        );
        let e = ErroCliente::Api {
            codigo: CodigoErro::Conflito,
            campo: Some("cnpj".into()),
        };
        assert_eq!(tratar_erro(&e).1.as_deref(), Some("cnpj"));
    }
}
