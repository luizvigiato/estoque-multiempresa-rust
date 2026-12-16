pub mod auditoria;
pub mod colaboradores;
pub mod documentos;
pub mod empresa;
pub mod estoque;
pub mod ferias;
pub mod filiais;
pub mod notas;
pub mod painel;
pub mod parceiros;
pub mod perfis;
pub mod produtos;
pub mod qualidade;
pub mod relatorios;
pub mod saude;
pub mod transferencias;
pub mod usuarios;

use std::net::{IpAddr, SocketAddr};

use axum::{Extension, extract::ConnectInfo};
use dominio::erros::CodigoErro;

use crate::erro::ErroApi;

pub(crate) type Ip = Option<Extension<ConnectInfo<SocketAddr>>>;

pub(crate) fn ip_de(ip: &Ip) -> Option<IpAddr> {
    ip.as_ref().map(|Extension(ConnectInfo(a))| a.ip())
}

/// Texto obrigatorio (apos `trim`); devolve o texto aparado.
pub(crate) fn texto<'a>(v: &'a str, campo: &str) -> Result<&'a str, ErroApi> {
    let t = v.trim();
    if t.is_empty() {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, campo));
    }
    Ok(t)
}

/// Campo JSON que precisa ser objeto.
pub(crate) fn objeto(v: &serde_json::Value, campo: &str) -> Result<(), ErroApi> {
    if v.is_object() {
        Ok(())
    } else {
        Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, campo))
    }
}

/// Escapa `%`, `_` e `\` para uso literal em `LIKE`.
pub(crate) fn escapar_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Enum serde <-> texto do banco (`UNIDADE` / `snake_case`).
pub(crate) fn para_texto<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(crate) fn do_texto<T: serde::de::DeserializeOwned>(s: String) -> T {
    serde_json::from_value(serde_json::Value::String(s)).expect("valor do banco validado por CHECK")
}
