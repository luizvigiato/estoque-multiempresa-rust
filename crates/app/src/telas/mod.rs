//! Ligacao Rust <-> Slint: callbacks da UI disparam tarefas no runtime tokio.
pub mod auditoria;
pub mod colaboradores;
pub mod documentos;
pub mod dois_fatores;
pub mod empresa;
pub mod estoque;
pub mod filiais;
pub mod inicio;
pub mod itens;
pub mod notas;
pub mod parceiros;
pub mod perfis;
pub mod produtos;
pub mod relatorios;
pub mod senha;
pub mod shell;
pub mod transferencias;
pub mod usuarios;

use crate::{AppWindow, Tela};
use dominio::documentos::{Cnpj, Cpf};
use shell::Shell;
use slint::{Timer, TimerMode};
use std::{rc::Rc, time::Duration};

const PAUSA_BUSCA: Duration = Duration::from_millis(400);

/// Callbacks da busca de uma tela: `(agora, pausada)`. `agora` (Enter ou filtro) cancela a
/// pausa e chama `carregar`; `pausada` (digitando) chama depois de uma pausa. So carrega se
/// a tela atual ainda for uma de `telas` (a pausa pode vencer depois de sair dela).
pub(crate) fn busca_com_pausa(
    s: &Shell,
    telas: &'static [Tela],
    carregar: fn(&Shell, &AppWindow),
) -> (impl Fn() + 'static, impl Fn() + 'static) {
    let pausa = Rc::new(Timer::default());
    let buscar = Rc::new(s.com(move |s, j, ()| {
        if telas.contains(&j.get_tela_atual()) {
            carregar(s, j);
        }
    }));
    let agora = {
        let (pausa, buscar) = (pausa.clone(), buscar.clone());
        move || {
            pausa.stop();
            buscar(());
        }
    };
    let pausada = move || {
        let buscar = buscar.clone();
        pausa.start(TimerMode::SingleShot, PAUSA_BUSCA, move || buscar(()));
    };
    (agora, pausada)
}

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
