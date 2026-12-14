//! Notas, saldos, movimentacoes e transferencias.
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::fornecedores::{ConferenciaEntrada, ConferenciaSaida};
use crate::produtos::Unidade;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TipoNota {
    Entrada,
    Saida,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TipoMovimentacao {
    Entrada,
    Saida,
    Ajuste,
    TransferenciaSaida,
    TransferenciaEntrada,
    PerdaTransito,
    Estorno,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SituacaoTransferencia {
    Pendente,
    Recebida,
    Cancelada,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LoteEntrada {
    pub codigo: String,
    pub validade: Option<NaiveDate>,
}

/// Em entrada usa `lote` (cria/acha o lote); em saida usa `lote_id`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemNotaEntrada {
    pub produto_id: Uuid,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub quantidade: Decimal,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub valor_unitario: Decimal,
    pub lote: Option<LoteEntrada>,
    pub lote_id: Option<Uuid>,
    #[serde(default)]
    pub series: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotaEntrada {
    pub tipo: TipoNota,
    pub numero: String,
    pub serie: String,
    pub chave: Option<String>,
    pub emissao: NaiveDate,
    pub parceiro_id: Uuid,
    pub observacao: Option<String>,
    /// Obrigatoria em nota de entrada, proibida em saida.
    #[serde(default)]
    pub conferencia: Option<ConferenciaEntrada>,
    pub itens: Vec<ItemNotaEntrada>,
}

/// Item de nota; em `NotaSaida.itens` vem ordenado por produto e lote.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemNotaSaida {
    pub produto_id: Uuid,
    pub produto_descricao: String,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub quantidade: Decimal,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub valor_unitario: Decimal,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub custo_unitario: Decimal,
    pub lote_codigo: Option<String>,
    pub validade: Option<NaiveDate>,
    pub series: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotaSaida {
    pub id: Uuid,
    pub tipo: TipoNota,
    pub numero: String,
    pub serie: String,
    pub chave: Option<String>,
    pub emissao: NaiveDate,
    pub parceiro_id: Uuid,
    pub parceiro_nome: String,
    pub filial_id: Uuid,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub total: Decimal,
    pub estornada: bool,
    pub criado_em: DateTime<Utc>,
    pub conferencia: Option<ConferenciaSaida>,
    pub itens: Vec<ItemNotaSaida>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotaResumo {
    pub id: Uuid,
    pub tipo: TipoNota,
    pub numero: String,
    pub serie: String,
    pub chave: Option<String>,
    pub emissao: NaiveDate,
    pub parceiro_id: Uuid,
    pub parceiro_nome: String,
    pub filial_id: Uuid,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub total: Decimal,
    pub estornada: bool,
    pub criado_em: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PaginaNotas {
    pub itens: Vec<NotaResumo>,
    pub proximo: Option<Uuid>,
}

/// Filtro de `GET /notas` (paginacao por cursor `antes_de_id`, do mais recente ao mais antigo).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema, utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct FiltroNotas {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tipo: Option<TipoNota>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub de: Option<NaiveDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ate: Option<NaiveDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antes_de_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limite: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EstornoEntrada {
    pub justificativa: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SaldoSaida {
    pub produto_id: Uuid,
    pub codigo: String,
    pub descricao: String,
    pub unidade: Unidade,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub quantidade: Decimal,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub custo_medio: Decimal,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub valor: Decimal,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub minimo: Option<Decimal>,
    pub abaixo_minimo: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LoteSaldo {
    pub lote_id: Uuid,
    pub codigo: String,
    pub validade: Option<NaiveDate>,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub quantidade: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AjusteEntrada {
    pub produto_id: Uuid,
    /// Com sinal, diferente de zero.
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub quantidade: Decimal,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub custo_unitario: Option<Decimal>,
    pub lote_id: Option<Uuid>,
    pub lote: Option<LoteEntrada>,
    #[serde(default)]
    pub series: Vec<String>,
    pub justificativa: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MovimentacaoSaida {
    pub id: Uuid,
    pub tipo: TipoMovimentacao,
    pub filial_id: Uuid,
    pub filial_nome: String,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub quantidade: Decimal,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub custo_unitario: Decimal,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub valor: Decimal,
    pub lote_codigo: Option<String>,
    pub series: Vec<String>,
    pub nota_id: Option<Uuid>,
    pub transferencia_id: Option<Uuid>,
    pub justificativa: Option<String>,
    pub usuario_email: Option<String>,
    pub criado_em: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemTransferenciaEntrada {
    pub produto_id: Uuid,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub quantidade: Decimal,
    pub lote_id: Option<Uuid>,
    #[serde(default)]
    pub series: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TransferenciaEntrada {
    pub destino_id: Uuid,
    pub itens: Vec<ItemTransferenciaEntrada>,
    pub observacao: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemTransferenciaSaida {
    pub item_id: Uuid,
    pub produto_id: Uuid,
    pub produto_descricao: String,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub quantidade: Decimal,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub quantidade_recebida: Option<Decimal>,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub custo_unitario: Decimal,
    pub lote_codigo: Option<String>,
    pub series: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TransferenciaSaida {
    pub id: Uuid,
    pub origem_id: Uuid,
    pub origem_nome: String,
    pub destino_id: Uuid,
    pub destino_nome: String,
    pub situacao: SituacaoTransferencia,
    pub criado_em: DateTime<Utc>,
    pub recebido_em: Option<DateTime<Utc>>,
    pub itens: Vec<ItemTransferenciaSaida>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemRecebimento {
    pub item_id: Uuid,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub quantidade_recebida: Decimal,
    #[serde(default)]
    pub series_recebidas: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecebimentoEntrada {
    pub itens: Vec<ItemRecebimento>,
    pub justificativa_perda: Option<String>,
}

#[cfg(test)]
mod testes {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn decimal_trafega_como_string() {
        let s = SaldoSaida {
            produto_id: Uuid::nil(),
            codigo: "A".into(),
            descricao: "A".into(),
            unidade: Unidade::Kg,
            quantidade: dec!(10.5),
            custo_medio: dec!(1),
            valor: dec!(10.5),
            minimo: None,
            abaixo_minimo: false,
        };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["quantidade"], "10.5");
        assert!(v["minimo"].is_null());
        let volta: SaldoSaida = serde_json::from_value(v).unwrap();
        assert_eq!(volta.quantidade, dec!(10.5));
    }

    #[test]
    fn decimal_numero_json_recusado() {
        let item = |q: serde_json::Value| {
            serde_json::from_value::<ItemRecebimento>(serde_json::json!({
                "item_id": Uuid::nil(), "quantidade_recebida": q
            }))
        };
        assert!(item(serde_json::json!(0.1)).is_err());
        assert!(item(serde_json::json!(1)).is_err());
        assert_eq!(
            item(serde_json::json!("0.1")).unwrap().quantidade_recebida,
            dec!(0.1)
        );
        let ajuste = serde_json::json!({
            "produto_id": Uuid::nil(), "quantidade": "1", "custo_unitario": 0.1, "justificativa": "j"
        });
        assert!(serde_json::from_value::<AjusteEntrada>(ajuste).is_err());
    }

    #[test]
    fn decimal_opcional_ausente_vira_none() {
        let v = serde_json::json!({
            "produto_id": Uuid::nil(), "codigo": "A", "descricao": "A", "unidade": "UN",
            "quantidade": "1", "custo_medio": "1", "valor": "1", "abaixo_minimo": false
        });
        assert!(
            serde_json::from_value::<SaldoSaida>(v)
                .unwrap()
                .minimo
                .is_none()
        );
        let v = serde_json::json!({
            "item_id": Uuid::nil(), "produto_id": Uuid::nil(), "produto_descricao": "A",
            "quantidade": "1", "custo_unitario": "1", "lote_codigo": null, "series": []
        });
        let item: ItemTransferenciaSaida = serde_json::from_value(v).unwrap();
        assert!(item.quantidade_recebida.is_none());
    }

    #[test]
    fn tipo_movimentacao_snake_case() {
        let v = serde_json::to_value(TipoMovimentacao::TransferenciaSaida).unwrap();
        assert_eq!(v, "transferencia_saida");
    }

    #[test]
    fn filtro_omite_vazios() {
        let v = serde_json::to_value(FiltroNotas::default()).unwrap();
        assert_eq!(v, serde_json::json!({}));
    }
}

/// Filtro de `GET /estoque/saldos`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema, utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct FiltroSaldos {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub busca: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abaixo_minimo: Option<bool>,
}

/// Lado da filial ativa em `GET /transferencias`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Direcao {
    Enviadas,
    Recebidas,
}

/// Filtro de `GET /transferencias`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema, utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct FiltroTransferencias {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub situacao: Option<SituacaoTransferencia>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direcao: Option<Direcao>,
}
