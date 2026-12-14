//! Produtos, parceiros e regras de quantidade.
use crate::fornecedores::SituacaoFornecedor;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "UPPERCASE")]
pub enum Unidade {
    Un,
    Cx,
    Pc,
    Kg,
    G,
    L,
    Ml,
    M,
}

impl Unidade {
    #[must_use]
    pub fn fracionavel(self) -> bool {
        matches!(self, Self::Kg | Self::G | Self::L | Self::Ml | Self::M)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Rastreio {
    Nenhum,
    Lote,
    Serie,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ErroQuantidade {
    #[error("quantidade deve ser maior que zero")]
    NaoPositiva,
    #[error("quantidade aceita no maximo 4 casas decimais")]
    CasasDemais,
    #[error("unidade nao fracionavel exige quantidade inteira")]
    Fracionada,
}

pub fn validar_quantidade(q: Decimal, u: Unidade) -> Result<(), ErroQuantidade> {
    if q <= Decimal::ZERO {
        Err(ErroQuantidade::NaoPositiva)
    } else if q.normalize().scale() > 4 {
        Err(ErroQuantidade::CasasDemais)
    } else if !u.fracionavel() && !q.fract().is_zero() {
        Err(ErroQuantidade::Fracionada)
    } else {
        Ok(())
    }
}

#[must_use]
pub fn validar_ncm(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProdutoEntrada {
    pub codigo: String,
    pub ean: Option<String>,
    pub descricao: String,
    pub unidade: Unidade,
    pub ncm: Option<String>,
    pub categoria: Option<String>,
    pub fornecedor_principal_id: Option<Uuid>,
    pub rastreio: Rastreio,
    pub ativo: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProdutoSaida {
    pub id: Uuid,
    pub codigo: String,
    pub ean: Option<String>,
    pub descricao: String,
    pub unidade: Unidade,
    pub ncm: Option<String>,
    pub categoria: Option<String>,
    pub fornecedor_principal_id: Option<Uuid>,
    pub rastreio: Rastreio,
    pub ativo: bool,
    pub criado_em: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ParceiroEntrada {
    pub documento: String,
    pub nome: String,
    pub fornecedor: bool,
    pub cliente: bool,
    pub endereco: Value,
    pub contatos: Value,
    pub ativo: bool,
    /// 0-365.
    #[serde(default)]
    pub prazo_entrega_dias: Option<i32>,
    /// 0-365.
    #[serde(default)]
    pub prazo_pagamento_dias: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ParceiroSaida {
    pub id: Uuid,
    pub documento: String,
    /// "cpf" ou "cnpj".
    pub tipo_documento: String,
    pub nome: String,
    pub fornecedor: bool,
    pub cliente: bool,
    pub endereco: Value,
    pub contatos: Value,
    pub ativo: bool,
    pub prazo_entrega_dias: Option<i32>,
    pub prazo_pagamento_dias: Option<i32>,
    /// So fornecedor.
    pub situacao: Option<SituacaoFornecedor>,
    pub motivo_bloqueio: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MinimoEntrada {
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub quantidade: Decimal,
}

/// Filtro da listagem de produtos (paginacao por cursor de codigo).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema, utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct FiltroProdutos {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub busca: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ativos: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apos_codigo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limite: Option<i64>,
}

/// Filtro de `GET /parceiros`; `papel` e `fornecedor` ou `cliente`; `situacao` so casa fornecedores.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema, utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct FiltroParceiros {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub busca: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub papel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub situacao: Option<SituacaoFornecedor>,
}

#[cfg(test)]
mod testes {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn unidade_inteira_rejeita_fracao() {
        assert_eq!(
            validar_quantidade(dec!(1.5), Unidade::Un),
            Err(ErroQuantidade::Fracionada)
        );
        assert!(validar_quantidade(dec!(1.5), Unidade::Kg).is_ok());
        assert!(validar_quantidade(dec!(2.0), Unidade::Un).is_ok());
    }

    #[test]
    fn quantidade_zero_negativa_ou_5_casas_rejeitada() {
        assert!(validar_quantidade(dec!(0), Unidade::Kg).is_err());
        assert!(validar_quantidade(dec!(-1), Unidade::Kg).is_err());
        assert_eq!(
            validar_quantidade(dec!(0.00001), Unidade::Kg),
            Err(ErroQuantidade::CasasDemais)
        );
        assert!(validar_quantidade(dec!(0.1230), Unidade::Kg).is_ok());
        assert!(validar_quantidade(dec!(0.12300), Unidade::Kg).is_ok());
    }

    #[test]
    fn ncm_tem_8_digitos() {
        assert!(validar_ncm("12345678"));
        assert!(!validar_ncm("1234567"));
        assert!(!validar_ncm("1234567a"));
    }
}
