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

const FALLBACK: &str = "Erro inesperado.";

fn chave(c: dominio::erros::CodigoErro) -> String {
    serde_json::to_value(c)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn todas_mensagens_de_erro_cobertas() {
    use dominio::erros::CodigoErro::*;
    let j = janela();
    let m = j.global::<app::Mensagens>();
    let mut erros: Vec<String> = [
        NaoAutenticado,
        CredenciaisInvalidas,
        UsuarioBloqueado,
        PermissaoNegada,
        FilialSemAcesso,
        NaoEncontrado,
        MetodoNaoPermitido,
        Conflito,
        DadosInvalidos,
        Interno,
    ]
    .map(chave)
    .into();
    erros.extend(
        [
            "REDE",
            "INESPERADO",
            "URL_INVALIDA",
            "PERFIL_EM_USO",
            "FALHA_AO_SALVAR",
        ]
        .map(String::from),
    );
    for k in &erros {
        let t = m.invoke_erro(k.as_str().into());
        assert!(!t.is_empty() && t != FALLBACK, "erro sem mensagem: {k}");
    }
    for k in [
        "CONEXAO_OK",
        "CONFIG_SALVA",
        "SALVO",
        "EXCLUIDO",
        "FILIAL_ATIVA_TROCADA",
    ] {
        let t = m.invoke_texto(k.into());
        assert!(!t.is_empty() && t != FALLBACK, "aviso sem mensagem: {k}");
    }
    for k in [
        "SENHA_CURTA",
        "FILIAL_INATIVA",
        "DATA_INVALIDA",
        "PERIODO_INVALIDO",
    ] {
        let t = m.invoke_campo(k.into());
        assert!(!t.is_empty() && t != FALLBACK, "campo sem mensagem: {k}");
    }
    assert_eq!(m.invoke_erro("QUALQUER".into()), FALLBACK);
}

/// Pares (msgctxt, msgid) com o msgstr de um arquivo .po/.pot (aspas simples, sem multilinha).
fn pares(txt: &str) -> Vec<(String, String, String)> {
    let valor = |l: &str, p: &str| {
        l.strip_prefix(p)
            .map(|r| r.trim().trim_matches('"').to_owned())
    };
    let (mut ctx, mut id, mut out) = (String::new(), None::<String>, vec![]);
    for l in txt.lines() {
        if let Some(v) = valor(l, "msgctxt ") {
            ctx = v;
        } else if let Some(v) = valor(l, "msgid ") {
            id = Some(v);
        } else if let Some(v) = valor(l, "msgstr ") {
            if let Some(i) = id.take().filter(|i| !i.is_empty()) {
                out.push((std::mem::take(&mut ctx), i, v));
            }
            ctx.clear();
        }
    }
    out
}

#[test]
fn catalogo_en_cobre_todo_o_pot() {
    let base = concat!(env!("CARGO_MANIFEST_DIR"), "/lang/");
    let pot = pares(&std::fs::read_to_string(format!("{base}estoque.pot")).unwrap());
    let en = pares(&std::fs::read_to_string(format!("{base}en/LC_MESSAGES/app.po")).unwrap());
    assert!(pot.len() > 10);
    for (c, i, _) in &pot {
        let t = en.iter().find(|(c2, i2, _)| c2 == c && i2 == i);
        assert!(
            t.is_some_and(|(_, _, s)| !s.is_empty()),
            "sem traducao en: [{c}] {i}"
        );
    }
}
