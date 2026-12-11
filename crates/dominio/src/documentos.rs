//! Documentos brasileiros: CPF, CNPJ, EAN-13 e chave de acesso NF-e.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ErroDocumento {
    #[error("tamanho invalido")]
    Tamanho,
    #[error("digito verificador invalido")]
    DigitoVerificador,
    #[error("digitos repetidos")]
    Repetido,
    #[error("contem caracteres nao numericos")]
    NaoNumerico,
}

/// Remove a mascara (`.`, `-`, `/`, espacos) e exige so digitos.
fn limpar(s: &str) -> Result<Vec<u8>, ErroDocumento> {
    s.chars()
        .filter(|c| !matches!(c, '.' | '-' | '/') && !c.is_whitespace())
        .map(|c| {
            c.to_digit(10)
                .and_then(|d| u8::try_from(d).ok())
                .ok_or(ErroDocumento::NaoNumerico)
        })
        .collect()
}

fn texto(d: &[u8]) -> String {
    d.iter().map(|x| char::from(b'0' + x)).collect()
}

fn repetido(d: &[u8]) -> bool {
    d.iter().all(|x| *x == d[0])
}

/// Digito modulo 11: soma ponderada, resto < 2 vira 0.
fn dv11(digitos: impl Iterator<Item = u8>, pesos: impl Iterator<Item = u32>) -> u32 {
    let soma: u32 = digitos.zip(pesos).map(|(d, p)| u32::from(d) * p).sum();
    let r = soma % 11;
    if r < 2 { 0 } else { 11 - r }
}

fn cpf_dv(d: &[u8]) -> u32 {
    // d tem 9 ou 10 digitos; pesos decrescem de len+1 ate 2
    dv11(d.iter().copied(), (2..=11u32).rev().skip(10 - d.len()))
}

fn cnpj_dv(d: &[u8]) -> u32 {
    // d tem 12 ou 13 digitos; pesos 2..9 da direita para a esquerda
    dv11(d.iter().rev().copied(), (2..=9).cycle())
}

/// Valida tamanho e repeticao (se pedido); devolve os digitos.
fn preparar(s: &str, tam: usize, checar_repetido: bool) -> Result<Vec<u8>, ErroDocumento> {
    let d = limpar(s)?;
    if d.len() != tam {
        return Err(ErroDocumento::Tamanho);
    }
    if checar_repetido && repetido(&d) {
        return Err(ErroDocumento::Repetido);
    }
    Ok(d)
}

macro_rules! serde_string {
    ($t:ident) => {
        impl TryFrom<String> for $t {
            type Error = ErroDocumento;
            fn try_from(s: String) -> Result<Self, Self::Error> {
                Self::parse(&s)
            }
        }
        impl From<$t> for String {
            fn from(v: $t) -> String {
                v.0
            }
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cpf(String);

impl Cpf {
    pub fn parse(s: &str) -> Result<Self, ErroDocumento> {
        let d = preparar(s, 11, true)?;
        if cpf_dv(&d[..9]) != u32::from(d[9]) || cpf_dv(&d[..10]) != u32::from(d[10]) {
            return Err(ErroDocumento::DigitoVerificador);
        }
        Ok(Self(texto(&d)))
    }

    #[must_use]
    pub fn digitos(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn mascarado(&self) -> String {
        format!("***.{}.{}-**", &self.0[3..6], &self.0[6..9])
    }
}

impl fmt::Display for Cpf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = &self.0;
        write!(f, "{}.{}.{}-{}", &d[..3], &d[3..6], &d[6..9], &d[9..])
    }
}
serde_string!(Cpf);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cnpj(String);

impl Cnpj {
    pub fn parse(s: &str) -> Result<Self, ErroDocumento> {
        let d = preparar(s, 14, true)?;
        if cnpj_dv(&d[..12]) != u32::from(d[12]) || cnpj_dv(&d[..13]) != u32::from(d[13]) {
            return Err(ErroDocumento::DigitoVerificador);
        }
        Ok(Self(texto(&d)))
    }

    #[must_use]
    pub fn digitos(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn raiz(&self) -> &str {
        &self.0[..8]
    }
}

impl fmt::Display for Cnpj {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = &self.0;
        write!(
            f,
            "{}.{}.{}/{}-{}",
            &d[..2],
            &d[2..5],
            &d[5..8],
            &d[8..12],
            &d[12..]
        )
    }
}
serde_string!(Cnpj);

/// Digito EAN-13: pesos 1/3 alternados nos 12 primeiros.
fn ean_dv(d: &[u8]) -> u32 {
    let soma: u32 = d
        .iter()
        .enumerate()
        .map(|(i, x)| u32::from(*x) * if i % 2 == 0 { 1 } else { 3 })
        .sum();
    (10 - soma % 10) % 10
}

pub fn validar_ean13(s: &str) -> Result<(), ErroDocumento> {
    let d = preparar(s, 13, false)?;
    if ean_dv(&d[..12]) == u32::from(d[12]) {
        Ok(())
    } else {
        Err(ErroDocumento::DigitoVerificador)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ChaveNfe(String);

impl ChaveNfe {
    pub fn parse(s: &str) -> Result<Self, ErroDocumento> {
        let d = preparar(s, 44, false)?;
        if cnpj_dv(&d[..43]) != u32::from(d[43]) {
            return Err(ErroDocumento::DigitoVerificador);
        }
        Ok(Self(texto(&d)))
    }

    #[must_use]
    pub fn digitos(&self) -> &str {
        &self.0
    }
}
serde_string!(ChaveNfe);

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn cpf_valido() {
        assert_eq!(
            Cpf::parse("529.982.247-25").unwrap().digitos(),
            "52998224725"
        );
    }
    #[test]
    fn cpf_dv_errado() {
        assert_eq!(
            Cpf::parse("52998224724"),
            Err(ErroDocumento::DigitoVerificador)
        );
    }
    #[test]
    fn cpf_repetido() {
        assert_eq!(Cpf::parse("111.111.111-11"), Err(ErroDocumento::Repetido));
    }
    #[test]
    fn cpf_mascarado() {
        assert_eq!(
            Cpf::parse("52998224725").unwrap().mascarado(),
            "***.982.247-**"
        );
    }
    #[test]
    fn cpf_display() {
        assert_eq!(
            Cpf::parse("52998224725").unwrap().to_string(),
            "529.982.247-25"
        );
    }
    #[test]
    fn cnpj_valido_e_raiz() {
        let c = Cnpj::parse("11.222.333/0001-81").unwrap();
        assert_eq!(c.raiz(), "11222333");
        assert_eq!(c.to_string(), "11.222.333/0001-81");
    }
    #[test]
    fn cnpj_dv_errado() {
        assert_eq!(
            Cnpj::parse("11222333000180"),
            Err(ErroDocumento::DigitoVerificador)
        );
    }
    #[test]
    fn cnpj_tamanho() {
        assert_eq!(Cnpj::parse("123"), Err(ErroDocumento::Tamanho));
    }
    #[test]
    fn ean_valido() {
        assert!(validar_ean13("7891000315507").is_ok());
    }
    #[test]
    fn ean_invalido() {
        assert_eq!(
            validar_ean13("7891000315508"),
            Err(ErroDocumento::DigitoVerificador)
        );
    }
    // DV calculado = 7 (o exemplo do brief terminava em 6, que nao fecha)
    #[test]
    fn chave_nfe_valida() {
        assert!(ChaveNfe::parse("35200714200166000187550010000000071000000077").is_ok());
    }
    #[test]
    fn chave_nfe_dv_errado() {
        assert_eq!(
            ChaveNfe::parse("35200714200166000187550010000000071000000078"),
            Err(ErroDocumento::DigitoVerificador)
        );
    }
    #[test]
    fn letras_rejeitadas() {
        assert_eq!(Cpf::parse("5299822472a"), Err(ErroDocumento::NaoNumerico));
    }
    #[test]
    fn serde_valida_ao_desserializar() {
        let c: Cpf = serde_json::from_str("\"52998224725\"").unwrap();
        assert_eq!(serde_json::to_string(&c).unwrap(), "\"52998224725\"");
        assert!(serde_json::from_str::<Cpf>("\"52998224724\"").is_err());
    }
}
