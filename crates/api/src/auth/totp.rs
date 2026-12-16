//! TOTP (RFC 6238 sobre HOTP, RFC 4226): HMAC-SHA1, 6 digitos, passo de 30 s, tolerancia
//! de um passo para cada lado. Tambem os codigos de recuperacao (so o SHA-256 vai ao banco).
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const PASSO_SEGUNDOS: u64 = 30;
const DIGITOS: u32 = 6;
/// Segredo de 160 bits (tamanho recomendado pela RFC 4226 para HMAC-SHA1).
pub const TAMANHO_SEGREDO: usize = 20;
pub const CODIGOS_RECUPERACAO: usize = 8;

const ALFABETO: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// HOTP com `digitos` casas (o RFC 6238 publica vetores de 8).
fn hotp(segredo: &[u8], contador: u64, digitos: u32) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(segredo).expect("HMAC aceita qualquer chave");
    mac.update(&contador.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let i = usize::from(h[19] & 0x0f);
    let n = u32::from_be_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]) & 0x7fff_ffff;
    n % 10u32.pow(digitos)
}

/// Codigo de 6 digitos (com zeros a esquerda) do `passo`.
#[must_use]
pub fn codigo(segredo: &[u8], passo: u64) -> String {
    format!("{:06}", hotp(segredo, passo, DIGITOS))
}

/// Passo de 30 s do relogio do servidor.
#[must_use]
pub fn passo_atual() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        / PASSO_SEGUNDOS
}

/// `true` se `digitado` tem a forma de um codigo TOTP (6 digitos, espacos ignorados).
#[must_use]
pub fn parece_totp(digitado: &str) -> bool {
    let n = normalizar(digitado);
    n.len() == DIGITOS as usize && n.bytes().all(|b| b.is_ascii_digit())
}

/// Passo do codigo aceito: um de `agora - 1 ..= agora + 1` e maior que `ultimo` (o mesmo
/// codigo nao vale duas vezes). Compara em tempo constante e testa as tres janelas sempre.
#[must_use]
pub fn conferir(segredo: &[u8], digitado: &str, agora: u64, ultimo: Option<u64>) -> Option<u64> {
    if !parece_totp(digitado) {
        return None;
    }
    let digitado = normalizar(digitado);
    let mut aceito = None;
    for passo in agora.saturating_sub(1)..=agora + 1 {
        let igual: bool = codigo(segredo, passo)
            .as_bytes()
            .ct_eq(digitado.as_bytes())
            .into();
        if igual && ultimo.is_none_or(|u| passo > u) {
            aceito = Some(passo);
        }
    }
    aceito
}

/// Base32 (RFC 4648) sem `=`: o formato que os aplicativos autenticadores leem.
#[must_use]
pub fn base32(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let (mut acumulado, mut bits) = (0u32, 0u32);
    for &b in bytes {
        acumulado = (acumulado << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            s.push(char::from(ALFABETO[((acumulado >> bits) & 31) as usize]));
        }
    }
    if bits > 0 {
        s.push(char::from(
            ALFABETO[((acumulado << (5 - bits)) & 31) as usize],
        ));
    }
    s
}

/// Percent-encoding de um componente da URI (so os nao reservados passam).
fn uri_componente(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// URI `otpauth://totp/...` para o QR do aplicativo autenticador.
#[must_use]
pub fn uri(emissor: &str, conta: &str, segredo_base32: &str) -> String {
    let emissor = uri_componente(emissor);
    format!(
        "otpauth://totp/{emissor}:{}?secret={segredo_base32}&issuer={emissor}\
         &algorithm=SHA1&digits={DIGITOS}&period={PASSO_SEGUNDOS}",
        uri_componente(conta)
    )
}

/// Maiusculas, sem espacos nem hifens: `abcd-efgh` e `ABCDEFGH` sao o mesmo codigo.
fn normalizar(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Codigo de recuperacao: 10 bytes aleatorios = 16 caracteres base32 (80 bits), em grupos
/// de 4 (`ABCD-EFGH-IJKL-MNOP`).
#[must_use]
pub fn novo_codigo_recuperacao() -> String {
    let s = base32(&rand::random::<[u8; 10]>());
    let grupos: Vec<&str> = (0..4).map(|i| &s[i * 4..i * 4 + 4]).collect();
    grupos.join("-")
}

/// SHA-256 do codigo normalizado. Sem Argon2: com 80 bits aleatorios nao ha dicionario
/// nem forca bruta viavel contra o hash (ao contrario de uma senha escolhida por gente).
#[must_use]
pub fn hash_recuperacao(codigo: &str) -> Vec<u8> {
    Sha256::digest(normalizar(codigo).as_bytes()).to_vec()
}

#[cfg(test)]
mod testes {
    use super::*;

    /// RFC 6238, apendice B (SHA-1, 8 digitos, T0 = 0, X = 30).
    #[test]
    fn vetores_rfc_6238_sha1() {
        let segredo = b"12345678901234567890";
        for (t, esperado) in [
            (59u64, 94_287_082u32),
            (1_111_111_109, 7_081_804),
            (1_111_111_111, 14_050_471),
            (1_234_567_890, 89_005_924),
            (2_000_000_000, 69_279_037),
            (20_000_000_000, 65_353_130),
        ] {
            assert_eq!(hotp(segredo, t / PASSO_SEGUNDOS, 8), esperado, "T={t}");
        }
        // RFC 4226, apendice D: HOTP de 6 digitos, contadores 0 e 9.
        assert_eq!(codigo(segredo, 0), "755224");
        assert_eq!(codigo(segredo, 9), "520489");
    }

    #[test]
    fn janela_e_reuso() {
        let s = b"12345678901234567890";
        let agora = 1000;
        let c = codigo(s, agora);
        assert_eq!(conferir(s, &c, agora, None), Some(agora));
        assert_eq!(
            conferir(s, &c, agora + 1, None),
            Some(agora),
            "um passo atras"
        );
        assert_eq!(
            conferir(s, &c, agora - 1, None),
            Some(agora),
            "um passo a frente"
        );
        assert_eq!(conferir(s, &c, agora + 2, None), None, "fora da janela");
        assert_eq!(
            conferir(s, &c, agora, Some(agora)),
            None,
            "mesmo passo de novo"
        );
        assert_eq!(
            conferir(s, &c, agora, Some(agora + 1)),
            None,
            "passo anterior"
        );
        let espacado = format!("{} {}", &c[..3], &c[3..]);
        assert_eq!(conferir(s, &espacado, agora, None), Some(agora));
        assert_eq!(conferir(s, "12345", agora, None), None);
        assert_eq!(conferir(s, "12345a", agora, None), None);
    }

    /// RFC 4648, secao 10.
    #[test]
    fn base32_rfc_4648() {
        for (entrada, esperado) in [
            ("", ""),
            ("f", "MY"),
            ("fo", "MZXQ"),
            ("foo", "MZXW6"),
            ("foob", "MZXW6YQ"),
            ("fooba", "MZXW6YTB"),
            ("foobar", "MZXW6YTBOI"),
        ] {
            assert_eq!(base32(entrada.as_bytes()), esperado);
        }
    }

    #[test]
    fn recuperacao_normalizada() {
        let c = novo_codigo_recuperacao();
        assert_eq!(c.len(), 19);
        assert_ne!(c, novo_codigo_recuperacao());
        let sem_hifen = c.replace('-', "").to_lowercase();
        assert_eq!(hash_recuperacao(&c), hash_recuperacao(&sem_hifen));
        assert!(!parece_totp(&c));
    }

    #[test]
    fn uri_codifica_rotulo() {
        let u = uri("Loja & Cia", "ana@x.com", "ABC");
        assert_eq!(
            u,
            "otpauth://totp/Loja%20%26%20Cia:ana%40x.com?secret=ABC&issuer=Loja%20%26%20Cia\
             &algorithm=SHA1&digits=6&period=30"
        );
    }
}
