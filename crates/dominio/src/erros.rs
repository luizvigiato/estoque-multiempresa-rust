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
    EstoqueSaldoInsuficiente,
    FilialObrigatoria,
    /// Sem vaga para verificar senha agora; o cliente pode repetir.
    ServidorOcupado,
    /// Excesso de pedidos de login vindos do mesmo IP.
    MuitasTentativas,
    /// Nota de entrada de fornecedor que nao esta ativo.
    FornecedorIndisponivel,
    /// Arquivo acima do limite de tamanho.
    ArquivoGrandeDemais,
    /// Relatorio acima de `relatorios::LIMITE_LINHAS` linhas.
    RelatorioGrandeDemais,
    /// Sessao com senha temporaria: so troca a senha ou sai.
    SenhaExpirada,
    /// Recurso desligado neste servidor (ex.: 2FA sem `API_CHAVE_2FA`).
    Indisponivel,
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn novos_codigos() {
        let v = serde_json::to_string(&CodigoErro::EstoqueSaldoInsuficiente).unwrap();
        assert_eq!(v, "\"ESTOQUE_SALDO_INSUFICIENTE\"");
        let v = serde_json::to_string(&CodigoErro::FilialObrigatoria).unwrap();
        assert_eq!(v, "\"FILIAL_OBRIGATORIA\"");
    }

    #[test]
    fn serializa_em_screaming_snake_case() {
        let v = serde_json::to_string(&CodigoErro::FilialSemAcesso).unwrap();
        assert_eq!(v, "\"FILIAL_SEM_ACESSO\"");
    }
}
