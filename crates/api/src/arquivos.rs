//! Arquivos enviados: tipo pelo conteudo, nome so para exibicao e cabecalho de download.
use std::fmt::Write as _;

/// Tipo do arquivo pelos bytes iniciais (o `Content-Type` do cliente nao vale).
#[must_use]
pub fn tipo_real(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"%PDF-") {
        return Some("application/pdf");
    }
    if bytes.starts_with(b"\x89PNG") {
        return Some("image/png");
    }
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        return Some("image/jpeg");
    }
    let sem_bom = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let inicio = sem_bom
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(sem_bom.len());
    sem_bom[inicio..]
        .starts_with(b"<?xml")
        .then_some("application/xml")
}

/// Nome enviado, so para exibicao: sem caminho, sem controles, ate 200 caracteres.
#[must_use]
pub fn nome_exibicao(enviado: &str) -> String {
    let base = enviado.rsplit(['/', '\\']).next().unwrap_or_default();
    let limpo: String = base.chars().filter(|c| !c.is_control()).take(200).collect();
    let limpo = limpo.trim();
    if limpo.is_empty() {
        "arquivo".to_owned()
    } else {
        limpo.to_owned()
    }
}

/// `Content-Disposition` de download: `filename` em ASCII seguro (sem aspas, CR ou LF) e
/// `filename*` (RFC 5987) com o nome original em UTF-8 codificado.
#[must_use]
pub fn disposicao(nome: &str) -> String {
    let ascii: String = nome
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || " .-_()".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut codificado = String::with_capacity(nome.len());
    for b in nome.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            codificado.push(char::from(b));
        } else {
            let _ = write!(codificado, "%{b:02X}");
        }
    }
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{codificado}")
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn tipo_pelos_bytes() {
        assert_eq!(tipo_real(b"%PDF-1.7"), Some("application/pdf"));
        assert_eq!(tipo_real(b"\x89PNG\r\n"), Some("image/png"));
        assert_eq!(tipo_real(b"\xFF\xD8\xFF\xE0"), Some("image/jpeg"));
        assert_eq!(
            tipo_real(b"\xEF\xBB\xBF \n<?xml v"),
            Some("application/xml")
        );
        assert_eq!(tipo_real(b"<?xml"), Some("application/xml"));
        assert_eq!(tipo_real(b"MZ\x90"), None);
        assert_eq!(tipo_real(b"<html>"), None);
        assert_eq!(tipo_real(b"   "), None);
        assert_eq!(tipo_real(b""), None);
    }

    #[test]
    fn nome_sem_caminho_nem_controle() {
        assert_eq!(nome_exibicao("../../etc/passwd.pdf"), "passwd.pdf");
        assert_eq!(nome_exibicao("C:\\x\\a.pdf"), "a.pdf");
        assert_eq!(nome_exibicao("a\r\nb.pdf"), "ab.pdf");
        assert_eq!(nome_exibicao("pasta/"), "arquivo");
        assert_eq!(nome_exibicao(&"é".repeat(300)).chars().count(), 200);
    }

    #[test]
    fn disposicao_segura() {
        let d = disposicao("a\"b\r\nç.pdf");
        assert_eq!(
            d,
            "attachment; filename=\"a_b___.pdf\"; filename*=UTF-8''a%22b%0D%0A%C3%A7.pdf"
        );
        assert!(axum::http::HeaderValue::from_str(&d).is_ok());
    }
}
