pub mod auditoria;
pub mod empresa;
pub mod filiais;
pub mod perfis;
pub mod saude;
pub mod usuarios;

use std::net::{IpAddr, SocketAddr};

use axum::{Extension, extract::ConnectInfo};

pub(crate) type Ip = Option<Extension<ConnectInfo<SocketAddr>>>;

pub(crate) fn ip_de(ip: &Ip) -> Option<IpAddr> {
    ip.as_ref().map(|Extension(ConnectInfo(a))| a.ip())
}
