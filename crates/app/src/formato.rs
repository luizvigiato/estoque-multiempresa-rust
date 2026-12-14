//! Numeros, moeda e datas no formato pt-BR (logica pura).
use chrono::{Datelike, NaiveDate};
use rust_decimal::{Decimal, RoundingStrategy};
use std::str::FromStr;

/// Grupos de milhar validos: 1 a 3 digitos, depois grupos de exatamente 3 (`1.234.567`).
fn milhares_validos(s: &str) -> bool {
    let mut grupos = s.split('.');
    let primeiro = grupos.next().unwrap_or_default();
    (1..=3).contains(&primeiro.len())
        && primeiro.bytes().all(|b| b.is_ascii_digit())
        && grupos.all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit()))
}

fn so_digitos(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Decimal digitado pelo usuario. pt-BR primeiro: com virgula, os pontos sao milhar
/// (`1.234,56`); sem virgula, `1.234` (ponto + exatamente 3 digitos, 1 a 3 antes) tambem e
/// milhar (= 1234), e qualquer outro ponto unico e separador decimal (`10.5`). Aceita `-`
/// inicial (ajustes tem sinal). Recusa vazio, letras, mais de uma virgula e milhar mal agrupado.
#[must_use]
pub fn decimal_de_texto(s: &str) -> Option<Decimal> {
    let t = s.trim();
    let (neg, t) = t.strip_prefix('-').map_or((false, t), |r| (true, r));
    let (inteira, frac) = match t.split_once(',') {
        Some((i, f)) => {
            if f.contains(',') || f.contains('.') || !so_digitos(f) {
                return None;
            }
            (i, f)
        }
        None => match t.split_once('.') {
            Some((i, f))
                if !(f.is_empty()
                    || f.contains('.')
                    || f.len() == 3 && (1..=3).contains(&i.len())) =>
            {
                (i, f)
            }
            _ => (t, ""),
        },
    };
    let inteira = if inteira.contains('.') {
        if !milhares_validos(inteira) {
            return None;
        }
        inteira.replace('.', "")
    } else {
        inteira.to_owned()
    };
    // Sem virgula e sem ponto decimal: `frac` vazio; com ponto decimal valido `frac` tem digitos.
    if !so_digitos(&inteira) || (!frac.is_empty() && !so_digitos(frac)) {
        return None;
    }
    let d = Decimal::from_str(&format!(
        "{inteira}.{}",
        if frac.is_empty() { "0" } else { frac }
    ))
    .ok()?;
    Some(if neg { -d } else { d })
}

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
            ("10.5", dec!(10.5)),
            ("1.234", dec!(1234)),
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
        ] {
            assert_eq!(decimal_de_texto(t), None, "{t}");
        }
    }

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
    fn data_de_texto_aceita_dois_formatos() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 11);
        assert_eq!(data_de_texto(" 11/12/2026 "), d);
        assert_eq!(data_de_texto("2026-12-11"), d);
        assert_eq!(data_de_texto("11/12/26"), None);
        assert_eq!(data_de_texto("31/02/2026"), None);
    }
}
