//! Fornecedores: situacao, conferencia de recebimento, avaliacao e qualidade (funcoes puras).
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::permissoes::Permissao;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SituacaoFornecedor {
    EmHomologacao,
    Ativo,
    Bloqueado,
    Inativo,
}

/// Permissao exigida para a transicao, ou `None` se proibida.
///
/// | de \ para     | em_homologacao | ativo     | bloqueado | inativo   |
/// |---------------|----------------|-----------|-----------|-----------|
/// | em_homologacao| -              | editar    | bloquear  | -         |
/// | ativo         | -              | -         | bloquear  | editar    |
/// | bloqueado     | -              | bloquear  | -         | bloquear  |
/// | inativo       | -              | editar    | -         | -         |
#[must_use]
pub fn transicao(de: SituacaoFornecedor, para: SituacaoFornecedor) -> Option<Permissao> {
    use SituacaoFornecedor::{Ativo, Bloqueado, EmHomologacao, Inativo};
    match (de, para) {
        (EmHomologacao | Inativo, Ativo) | (Ativo, Inativo) => Some(Permissao::FornecedorEditar),
        // Sair do bloqueio (para ativo ou inativo) exige a mesma permissao de bloquear:
        // senao bloqueado -> inativo -> ativo contornaria o bloqueio so com `fornecedor.editar`.
        (EmHomologacao | Ativo, Bloqueado) | (Bloqueado, Ativo | Inativo) => {
            Some(Permissao::FornecedorBloquear)
        }
        _ => None,
    }
}

/// Bloquear, ou sair do bloqueio, exige motivo.
#[must_use]
pub fn exige_motivo(de: SituacaoFornecedor, para: SituacaoFornecedor) -> bool {
    para == SituacaoFornecedor::Bloqueado || de == SituacaoFornecedor::Bloqueado
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SituacaoEntrada {
    pub situacao: SituacaoFornecedor,
    pub motivo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConferenciaEntrada {
    pub data_prevista: Option<NaiveDate>,
    pub data_recebida: NaiveDate,
    pub quantidade_conforme: bool,
    pub sem_avaria: bool,
    pub observacao: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConferenciaSaida {
    pub data_prevista: NaiveDate,
    pub data_recebida: NaiveDate,
    pub quantidade_conforme: bool,
    pub sem_avaria: bool,
    pub no_prazo: bool,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub nota: Decimal,
    pub observacao: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AvaliacaoEntrada {
    pub preco: u8,
    pub atendimento: u8,
    pub documentacao: u8,
    pub comentario: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AvaliacaoSaida {
    pub id: Uuid,
    pub preco: u8,
    pub atendimento: u8,
    pub documentacao: u8,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub nota: Decimal,
    pub comentario: Option<String>,
    pub avaliado_por_email: String,
    pub criado_em: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConfigQualidade {
    /// Peso da nota automatica na final, 0-100.
    pub peso_automatico: u8,
    /// Janela do calculo, 1-36 meses.
    pub janela_meses: u8,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub limite_a: Decimal,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub limite_b: Decimal,
    /// Abaixo disso sugere-se bloquear o fornecedor.
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub limite_alerta: Decimal,
}

impl Default for ConfigQualidade {
    fn default() -> Self {
        Self {
            peso_automatico: 60,
            janela_meses: 12,
            // 2 casas, como o numeric(5,2) devolve um valor gravado.
            limite_a: Decimal::new(8000, 2),
            limite_b: Decimal::new(6000, 2),
            limite_alerta: Decimal::new(5000, 2),
        }
    }
}

impl ConfigQualidade {
    /// Devolve o nome do primeiro campo invalido.
    ///
    /// # Errors
    /// Campo fora da faixa, limite com mais de 2 casas ou `limite_a <= limite_b`.
    pub fn validar(&self) -> Result<(), &'static str> {
        // Mais de 2 casas seria arredondado no numeric(5,2) do banco.
        let faixa =
            |d: Decimal| (Decimal::ZERO..=Decimal::from(100)).contains(&d) && d.scale() <= 2;
        if self.peso_automatico > 100 {
            return Err("peso_automatico");
        }
        if !(1..=36).contains(&self.janela_meses) {
            return Err("janela_meses");
        }
        if !faixa(self.limite_a) || self.limite_a <= self.limite_b {
            return Err("limite_a");
        }
        if !faixa(self.limite_b) {
            return Err("limite_b");
        }
        if !faixa(self.limite_alerta) {
            return Err("limite_alerta");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum Classe {
    A,
    B,
    C,
}

/// 2 casas, metade para longe do zero (medias de nota).
#[must_use]
pub fn arredondar(d: Decimal) -> Decimal {
    d.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// Media dos tres criterios (0 ou 100 cada), 2 casas.
#[must_use]
pub fn nota_conferencia(conforme: bool, sem_avaria: bool, no_prazo: bool) -> Decimal {
    let n = [conforme, sem_avaria, no_prazo]
        .iter()
        .filter(|b| **b)
        .count();
    arredondar(Decimal::from(n * 100) / Decimal::from(3))
}

/// `((preco + atendimento + documentacao) / 3 - 1) / 4 * 100`, 2 casas.
#[must_use]
pub fn nota_avaliacao(a: &AvaliacaoEntrada) -> Decimal {
    let soma =
        Decimal::from(u32::from(a.preco) + u32::from(a.atendimento) + u32::from(a.documentacao));
    // (soma/3 - 1) / 4 * 100 = (soma - 3) * 100 / 12
    arredondar((soma - Decimal::from(3)) * Decimal::from(100) / Decimal::from(12))
}

/// `auto * peso + manual * (1 - peso)`; se so uma existe, vale 100%.
#[must_use]
pub fn nota_final(
    auto: Option<Decimal>,
    manual: Option<Decimal>,
    peso_automatico: u8,
) -> Option<Decimal> {
    let peso = Decimal::from(peso_automatico);
    match (auto, manual) {
        (Some(a), Some(m)) => Some(arredondar(
            (a * peso + m * (Decimal::from(100) - peso)) / Decimal::from(100),
        )),
        (Some(n), None) | (None, Some(n)) => Some(n),
        (None, None) => None,
    }
}

#[must_use]
pub fn classe(nota: Decimal, cfg: &ConfigQualidade) -> Classe {
    if nota >= cfg.limite_a {
        Classe::A
    } else if nota >= cfg.limite_b {
        Classe::B
    } else {
        Classe::C
    }
}

/// Abaixo do limite de alerta sugere-se bloquear; sem nota, sem alerta.
#[must_use]
pub fn sugerir_bloqueio(nota: Option<Decimal>, cfg: &ConfigQualidade) -> bool {
    nota.is_some_and(|n| n < cfg.limite_alerta)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct QualidadeFornecedor {
    pub parceiro_id: Uuid,
    pub nome: String,
    pub situacao: SituacaoFornecedor,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub nota_automatica: Option<Decimal>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub nota_manual: Option<Decimal>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub nota: Option<Decimal>,
    pub classe: Option<Classe>,
    pub conferencias: i64,
    pub avaliacoes: i64,
    pub sugerir_bloqueio: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MesQualidade {
    /// "2026-12".
    pub mes: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub nota: Option<Decimal>,
    pub classe: Option<Classe>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TipoEntidadeDocumento {
    Parceiro,
    Nota,
    Colaborador,
    /// Foto do produto: tipo `foto`, PNG ou JPEG ate 2 MB, uma ativa por produto.
    Produto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DocumentoSaida {
    pub id: Uuid,
    pub entidade: TipoEntidadeDocumento,
    pub entidade_id: Uuid,
    /// Ex.: "certidao", "contrato", "`xml_nfe`".
    pub tipo: String,
    pub nome_arquivo: String,
    pub content_type: String,
    pub tamanho: i64,
    pub sha256: String,
    pub validade: Option<NaiveDate>,
    pub enviado_por_email: String,
    pub criado_em: DateTime<Utc>,
}

#[cfg(test)]
mod testes {
    use super::SituacaoFornecedor::{Ativo, Bloqueado, EmHomologacao, Inativo};
    use super::*;
    use rust_decimal_macros::dec;

    fn av(p: u8, a: u8, d: u8) -> AvaliacaoEntrada {
        AvaliacaoEntrada {
            preco: p,
            atendimento: a,
            documentacao: d,
            comentario: None,
        }
    }

    #[test]
    fn homologar_exige_editar() {
        assert_eq!(
            transicao(EmHomologacao, Ativo),
            Some(Permissao::FornecedorEditar)
        );
    }

    #[test]
    fn bloquear_exige_bloquear() {
        assert_eq!(
            transicao(Ativo, Bloqueado),
            Some(Permissao::FornecedorBloquear)
        );
        assert_eq!(
            transicao(Bloqueado, Ativo),
            Some(Permissao::FornecedorBloquear)
        );
        assert!(exige_motivo(Ativo, Bloqueado) && exige_motivo(Bloqueado, Ativo));
        assert!(!exige_motivo(Ativo, Inativo));
    }

    #[test]
    fn transicao_proibida() {
        assert_eq!(transicao(Inativo, Bloqueado), None);
        assert_eq!(transicao(Ativo, EmHomologacao), None);
        assert_eq!(transicao(Ativo, Ativo), None);
        assert_eq!(
            transicao(Bloqueado, Inativo),
            Some(Permissao::FornecedorBloquear)
        );
    }

    #[test]
    fn nota_conferencia_media() {
        assert_eq!(nota_conferencia(true, true, false), dec!(66.67));
        assert_eq!(nota_conferencia(true, true, true), dec!(100.00));
        assert_eq!(nota_conferencia(false, false, false), dec!(0.00));
    }

    #[test]
    fn nota_avaliacao_escala() {
        assert_eq!(nota_avaliacao(&av(5, 5, 5)), dec!(100.00));
        assert_eq!(nota_avaliacao(&av(1, 1, 1)), dec!(0.00));
        assert_eq!(nota_avaliacao(&av(3, 4, 5)), dec!(75.00));
    }

    #[test]
    fn nota_final_pesos() {
        assert_eq!(
            nota_final(Some(dec!(80)), Some(dec!(50)), 60),
            Some(dec!(68.00))
        );
        assert_eq!(nota_final(None, Some(dec!(50)), 60), Some(dec!(50.00)));
        assert_eq!(nota_final(None, None, 60), None);
    }

    #[test]
    fn classe_limites() {
        let c = ConfigQualidade::default();
        assert_eq!(classe(dec!(80), &c), Classe::A);
        assert_eq!(classe(dec!(79.99), &c), Classe::B);
        assert_eq!(classe(dec!(60), &c), Classe::B);
        assert_eq!(classe(dec!(59.99), &c), Classe::C);
    }

    #[test]
    fn alerta_abaixo_do_limite() {
        let c = ConfigQualidade::default();
        assert!(sugerir_bloqueio(Some(dec!(49.99)), &c));
        assert!(!sugerir_bloqueio(Some(dec!(50)), &c));
        assert!(!sugerir_bloqueio(None, &c));
    }

    #[test]
    fn config_invalida() {
        assert!(ConfigQualidade::default().validar().is_ok());
        let base = ConfigQualidade::default;
        let c = ConfigQualidade {
            limite_a: dec!(60),
            ..base()
        };
        assert_eq!(c.validar(), Err("limite_a"));
        let c = ConfigQualidade {
            peso_automatico: 101,
            ..base()
        };
        assert_eq!(c.validar(), Err("peso_automatico"));
        let c = ConfigQualidade {
            janela_meses: 0,
            ..base()
        };
        assert_eq!(c.validar(), Err("janela_meses"));
        // Mais de 2 casas arredondaria no numeric(5,2) e poderia furar limite_a > limite_b.
        let c = ConfigQualidade {
            limite_a: dec!(60.004),
            limite_b: dec!(60.001),
            ..base()
        };
        assert_eq!(c.validar(), Err("limite_a"));
        let c = ConfigQualidade {
            limite_b: dec!(60.001),
            ..base()
        };
        assert_eq!(c.validar(), Err("limite_b"));
        let c = ConfigQualidade {
            limite_alerta: dec!(50.125),
            ..base()
        };
        assert_eq!(c.validar(), Err("limite_alerta"));
    }

    #[test]
    fn config_padrao_com_duas_casas() {
        let c = ConfigQualidade::default();
        assert_eq!(serde_json::to_value(&c).unwrap()["limite_a"], "80.00");
        assert_eq!(c.limite_b.to_string(), "60.00");
        assert_eq!(c.limite_alerta.to_string(), "50.00");
    }

    #[test]
    fn situacao_snake_case() {
        assert_eq!(
            serde_json::to_string(&EmHomologacao).unwrap(),
            "\"em_homologacao\""
        );
    }
}
