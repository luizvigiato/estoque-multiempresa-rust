//! Numeros, moeda e datas no formato pt-BR (logica pura).
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;

// Formatacao de saida mora no dominio (a API usa a mesma nos relatorios).
pub use dominio::formato::{decimal_para_texto, moeda};
use std::str::FromStr;

/// Grupos de milhar validos: 1 a 3 digitos sem zero a esquerda, depois grupos de exatamente 3
/// (`1.234.567`).
fn milhares_validos(s: &str) -> bool {
    let mut grupos = s.split('.');
    let primeiro = grupos.next().unwrap_or_default();
    (1..=3).contains(&primeiro.len())
        && primeiro.bytes().all(|b| b.is_ascii_digit())
        && (primeiro.len() == 1 || !primeiro.starts_with('0'))
        && grupos.all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit()))
}

fn so_digitos(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Decimal digitado pelo usuario, com `-` inicial opcional (use em ajustes, que tem sinal; para
/// quantidades e precos use `decimal_positivo_de_texto`). Regra, sem adivinhar:
/// - com virgula: a virgula e o separador decimal e os pontos da parte inteira sao milhar
///   (`1.234,56`);
/// - sem virgula e 2 ou mais pontos: pontos de milhar (`1.234.567`);
/// - sem virgula e um unico ponto: separador decimal, sempre (`1.500` = 1,5; `0.125`).
///
/// Recusa vazio, letras, mais de uma virgula e milhar mal agrupado.
#[must_use]
pub fn decimal_de_texto(s: &str) -> Option<Decimal> {
    let t = s.trim();
    let (neg, t) = t.strip_prefix('-').map_or((false, t), |r| (true, r));
    let (inteira, frac) = match t.split_once(',') {
        Some((i, f)) => (i, Some(f)),
        None if t.matches('.').count() == 1 => t.split_once('.').map(|(i, f)| (i, Some(f)))?,
        None => (t, None),
    };
    let inteira = if inteira.contains('.') {
        if !milhares_validos(inteira) {
            return None;
        }
        inteira.replace('.', "")
    } else {
        inteira.to_owned()
    };
    if !so_digitos(&inteira) || frac.is_some_and(|f| !so_digitos(f)) {
        return None;
    }
    let d = Decimal::from_str(&format!("{inteira}.{}", frac.unwrap_or("0"))).ok()?;
    Some(if neg { -d } else { d })
}

/// Como `decimal_de_texto`, mas so valores maiores que zero e sem sinal: quantidades e precos.
#[must_use]
pub fn decimal_positivo_de_texto(s: &str) -> Option<Decimal> {
    if s.trim_start().starts_with('-') {
        return None;
    }
    decimal_de_texto(s).filter(|d| *d > Decimal::ZERO)
}

/// Valor para campo editavel: sem milhar, virgula decimal, sem zeros a direita (`1500`,
/// `2,5`); `decimal_de_texto` le de volta o mesmo valor (um ponto de milhar viraria decimal).
#[must_use]
pub fn decimal_para_campo(d: Decimal) -> String {
    d.normalize().to_string().replace('.', ",")
}

/// Data `dd/mm/aaaa` (ou `aaaa-mm-dd`), com ano de 4 digitos.
#[must_use]
pub fn data_de_texto(s: &str) -> Option<NaiveDate> {
    let t = s.trim();
    NaiveDate::parse_from_str(t, "%d/%m/%Y")
        .or_else(|_| NaiveDate::parse_from_str(t, "%Y-%m-%d"))
        .ok()
        // `%Y` aceita "26": ano de dois digitos seria o ano 26.
        .filter(|d| (1900..=9999).contains(&d.year()))
}

#[cfg(test)]
mod testes {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn decimal_aceita_virgula_e_milhar() {
        for (t, d) in [
            ("10,5", dec!(10.5)),
            ("1.234,56", dec!(1234.56)),
            ("1.234,5", dec!(1234.5)),
            ("10.5", dec!(10.5)),
            ("0.5", dec!(0.5)),
            ("0.125", dec!(0.125)),
            ("1.500", dec!(1.5)),
            ("1.234", dec!(1.234)),
            ("0,125", dec!(0.125)),
            ("1.234.567", dec!(1234567)),
            ("1234.5678", dec!(1234.5678)),
            ("1234.567", dec!(1234.567)),
            (" 7 ", dec!(7)),
            ("0,001", dec!(0.001)),
            ("-3,5", dec!(-3.5)),
        ] {
            assert_eq!(decimal_de_texto(t), Some(d), "{t}");
        }
    }

    #[test]
    fn decimal_recusa_lixo() {
        for t in [
            "",
            " ",
            "abc",
            "1a",
            "1,2,3",
            "1,2.3",
            "12.34.5",
            "1.23.456",
            "1234.567.890",
            "1.2345,6",
            ",5",
            "5,",
            "--1",
            "1e3",
            "1.,5",
            "5.",
            "R$ 10",
            "0.000.1",
            "000.123,4",
        ] {
            assert_eq!(decimal_de_texto(t), None, "{t}");
        }
    }

    #[test]
    fn decimal_positivo_recusa_zero_e_sinal() {
        assert_eq!(decimal_positivo_de_texto("1.500"), Some(dec!(1.5)));
        for t in ["0", "0,00", "-1", " -1,5", "abc", ""] {
            assert_eq!(decimal_positivo_de_texto(t), None, "{t}");
        }
    }

    #[test]
    fn decimal_para_campo_volta_igual() {
        for q in [
            dec!(1000),
            dec!(1500),
            dec!(2.5),
            dec!(0.125),
            dec!(1234567.8901),
            dec!(-3.50),
        ] {
            assert_eq!(decimal_de_texto(&decimal_para_campo(q)), Some(q), "{q}");
        }
        assert_eq!(decimal_para_campo(dec!(1500.000)), "1500");
        assert_eq!(decimal_para_campo(dec!(2.50)), "2,5");
    }

    #[test]
    fn data_de_texto_aceita_dois_formatos() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 11);
        assert_eq!(data_de_texto(" 11/12/2026 "), d);
        assert_eq!(data_de_texto("2026-12-11"), d);
        assert_eq!(data_de_texto("11/12/26"), None);
        assert_eq!(data_de_texto("31/02/2026"), None);
    }
}
