pub mod auditoria;
pub mod empresa;
pub mod filiais;
pub mod parceiros;
pub mod perfis;
pub mod produtos;
pub mod saude;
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
