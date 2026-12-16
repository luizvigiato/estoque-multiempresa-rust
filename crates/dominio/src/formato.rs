//! Numeros e datas no formato pt-BR (saida para telas, relatorios e arquivos).
use chrono::NaiveDate;
use rust_decimal::{Decimal, RoundingStrategy};

/// `1234.5`, 2 casas -> `1.234,50` (arredonda se houver mais casas).
#[must_use]
pub fn decimal_para_texto(d: Decimal, casas: u32) -> String {
    let mut d = d.round_dp_with_strategy(casas, RoundingStrategy::MidpointAwayFromZero);
    d.rescale(casas);
    let texto = d.abs().to_string();
    let (inteira, frac) = texto.split_once('.').unwrap_or((&texto, ""));
    let mut agrupada = String::new();
    for (i, c) in inteira.chars().enumerate() {
        if i > 0 && (inteira.len() - i) % 3 == 0 {
            agrupada.push('.');
        }
        agrupada.push(c);
    }
    let sinal = if d.is_sign_negative() && !d.is_zero() {
        "-"
    } else {
        ""
    };
    if frac.is_empty() {
        format!("{sinal}{agrupada}")
    } else {
        format!("{sinal}{agrupada},{frac}")
    }
}

/// `R$ 1.234,50` (negativo: `-R$ 1,00`).
#[must_use]
pub fn moeda(d: Decimal) -> String {
    let t = decimal_para_texto(d, 2);
    t.strip_prefix('-')
        .map_or_else(|| format!("R$ {t}"), |r| format!("-R$ {r}"))
}

/// Quantidade sem zeros a direita, ate 4 casas (`1.234,5`).
#[must_use]
pub fn quantidade(q: Decimal) -> String {
    decimal_para_texto(q, q.normalize().scale().min(4))
}

/// `dd/mm/aaaa`.
#[must_use]
pub fn data(d: NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
}

#[cfg(test)]
mod testes {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn decimal_para_texto_agrupa_e_arredonda() {
        assert_eq!(decimal_para_texto(dec!(1234.5), 2), "1.234,50");
        assert_eq!(decimal_para_texto(dec!(1234567), 0), "1.234.567");
        assert_eq!(decimal_para_texto(dec!(0.12345), 4), "0,1235");
        assert_eq!(decimal_para_texto(dec!(-1234.5), 2), "-1.234,50");
        assert_eq!(decimal_para_texto(dec!(-0.001), 2), "0,00");
    }

    #[test]
    fn moeda_formata_ptbr() {
        assert_eq!(moeda(dec!(1234.5)), "R$ 1.234,50");
        assert_eq!(moeda(dec!(0)), "R$ 0,00");
        assert_eq!(moeda(dec!(-1)), "-R$ 1,00");
    }

    #[test]
    fn quantidade_e_data() {
        assert_eq!(quantidade(dec!(1234.5000)), "1.234,5");
        assert_eq!(quantidade(dec!(10)), "10");
        assert_eq!(quantidade(dec!(0.123456)), "0,1235");
        assert_eq!(
            data(NaiveDate::from_ymd_opt(2026, 1, 5).unwrap()),
            "05/01/2026"
        );
    }
}
