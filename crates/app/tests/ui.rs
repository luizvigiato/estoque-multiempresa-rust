//! Smoke da UI sem display (`i-slint-backend-testing`).
use app::{AppWindow, Tela, Tema, config::Config, telas::shell};
use slint::ComponentHandle;
use std::path::PathBuf;

/// Caminho de config inexistente (nunca a config real do usuario).
fn caminho_tmp() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("config.json");
    (d, p)
}

fn janela() -> AppWindow {
    i_slint_backend_testing::init_no_event_loop();
    AppWindow::new().unwrap()
}

#[test]
fn janela_inicia_na_configuracao() {
    let j = janela();
    assert_eq!(j.get_tela_atual(), Tela::Configuracao);
    let rt = tokio::runtime::Runtime::new().unwrap();
    shell::conectar(&j, rt.handle().clone(), None, caminho_tmp().1);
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
    shell::conectar(&j, rt.handle().clone(), Some(c), caminho_tmp().1);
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
    shell::conectar(&j, rt.handle().clone(), Some(c), caminho_tmp().1);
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

#[test]
fn tema_nao_grava_config_antes_de_salvar_servidor() {
    let j = janela();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (_d, caminho) = caminho_tmp();
    shell::conectar(&j, rt.handle().clone(), None, caminho.clone());
    j.invoke_alternar_tema();
    assert!(j.global::<Tema>().get_escuro());
    assert!(!caminho.exists(), "primeira execucao: tema so em memoria");

    j.invoke_salvar_config("http://localhost:9999".into());
    assert_eq!(j.get_tela_atual(), Tela::Login);
    let salva = Config::carregar_de(&caminho);
    assert_eq!(salva.url_api, "http://localhost:9999");
    assert_eq!(salva.tema, app::config::Tema::Escuro);
}

#[test]
fn rotulo_acao_e_entidade_traduzem_codigos_da_api() {
    use app::{
        AuditoriaUi,
        telas::auditoria::{ACOES, ENTIDADES},
    };
    let j = janela();
    let g = j.global::<AuditoriaUi>();
    assert_eq!(g.invoke_rotulo_acao("criar".into()), "Criação");
    for a in ACOES {
        assert_ne!(g.invoke_rotulo_acao(a.into()), a, "{a}");
    }
    for e in ENTIDADES {
        assert_ne!(g.invoke_rotulo_entidade(e.into()), e, "{e}");
    }
    // Codigo desconhecido (API mais nova): mostra o codigo cru.
    assert_eq!(g.invoke_rotulo_acao("nova_acao".into()), "nova_acao");
}
