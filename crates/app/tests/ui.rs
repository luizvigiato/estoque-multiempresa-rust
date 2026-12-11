//! Smoke da UI sem display (`i-slint-backend-testing`).
use app::{AppWindow, Tela, Tema, config::Config, telas::shell};
use slint::ComponentHandle;

fn janela() -> AppWindow {
    i_slint_backend_testing::init_no_event_loop();
    AppWindow::new().unwrap()
}

#[test]
fn janela_inicia_na_configuracao() {
    let j = janela();
    assert_eq!(j.get_tela_atual(), Tela::Configuracao);
    let rt = tokio::runtime::Runtime::new().unwrap();
    shell::conectar(&j, rt.handle().clone(), None);
    assert_eq!(j.get_tela_atual(), Tela::Configuracao);
    assert_eq!(j.get_url_api(), "http://localhost:8080");
}

#[test]
fn config_salva_inicia_no_login() {
    let j = janela();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let c = Config {
        url_api: "https://api.exemplo.com".into(),
        tema: app::config::Tema::Escuro,
    };
    shell::conectar(&j, rt.handle().clone(), Some(c));
    assert_eq!(j.get_tela_atual(), Tela::Login);
    assert!(j.global::<Tema>().get_escuro());
}

#[test]
fn url_invalida_volta_para_configuracao() {
    let j = janela();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let c = Config {
        url_api: "localhost:8080".into(),
        ..Config::default()
    };
    shell::conectar(&j, rt.handle().clone(), Some(c));
    assert_eq!(j.get_tela_atual(), Tela::Configuracao);
}

#[test]
fn tema_escuro_alterna() {
    let j = janela();
    let tema = j.global::<Tema>();
    let claro = tema.get_fundo();
    tema.set_escuro(true);
    assert_ne!(tema.get_fundo(), claro);
    tema.set_escuro(false);
    assert_eq!(tema.get_fundo(), claro);
}
