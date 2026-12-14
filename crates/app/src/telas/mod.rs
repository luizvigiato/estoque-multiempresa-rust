//! Ligacao Rust <-> Slint: callbacks da UI disparam tarefas no runtime tokio.
pub mod auditoria;
pub mod empresa;
pub mod filiais;
pub mod parceiros;
pub mod perfis;
pub mod produtos;
pub mod shell;
pub mod usuarios;

use dominio::documentos::{Cnpj, Cpf};

/// CNPJ com mascara se valido; senao o texto como veio.
#[must_use]
pub fn formatar_cnpj(s: &str) -> String {
    Cnpj::parse(s).map_or_else(|_| s.to_owned(), |c| c.to_string())
}

/// CPF ou CNPJ com mascara se valido; senao o texto como veio.
#[must_use]
pub fn formatar_documento(s: &str) -> String {
    Cpf::parse(s).map_or_else(|_| formatar_cnpj(s), |c| c.to_string())
}
