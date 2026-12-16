//! Smoke da UI sem display (`i-slint-backend-testing`).
mod comum;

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
    comum::nova_janela()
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
        ..Config::default()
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

#[test]
fn rotulos_de_relatorio_traduzem_codigos_da_api() {
    use app::{
        RelatoriosUi,
        telas::relatorios::{COLUNAS, TIPOS},
    };
    let j = janela();
    let g = j.global::<RelatoriosUi>();
    for c in COLUNAS {
        assert_ne!(
            g.invoke_rotulo_coluna(c.into(), "reserva".into()),
            "reserva",
            "{c}"
        );
    }
    // Codigo desconhecido (API mais nova): mostra o rotulo que veio da API.
    assert_eq!(g.invoke_rotulo_coluna("novo".into(), "Novo".into()), "Novo");
    for i in 0..TIPOS.len() {
        let i = i32::try_from(i).unwrap();
        assert_ne!(g.invoke_titulo(i), "", "{i}");
        assert_ne!(g.invoke_descricao(i), "", "{i}");
    }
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
    use dominio::erros::CodigoErro::{self, *};
    // Exaustivo: uma variante nova quebra a compilacao ate entrar na lista abaixo.
    let _ = |c: CodigoErro| match c {
        NaoAutenticado
        | CredenciaisInvalidas
        | UsuarioBloqueado
        | PermissaoNegada
        | FilialSemAcesso
        | NaoEncontrado
        | MetodoNaoPermitido
        | Conflito
        | DadosInvalidos
        | Interno
        | EstoqueSaldoInsuficiente
        | FilialObrigatoria
        | ServidorOcupado
        | MuitasTentativas
        | FornecedorIndisponivel
        | ArquivoGrandeDemais
        | RelatorioGrandeDemais
        | SenhaExpirada
        | Indisponivel => (),
    };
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
        EstoqueSaldoInsuficiente,
        FilialObrigatoria,
        ServidorOcupado,
        MuitasTentativas,
        FornecedorIndisponivel,
        ArquivoGrandeDemais,
        RelatorioGrandeDemais,
        SenhaExpirada,
        Indisponivel,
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
            "DESAFIO_VENCIDO",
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
        "SENHA_TROCADA",
        "SENHA_REDEFINIDA",
        "DOIS_FATORES_ATIVADO",
        "DOIS_FATORES_DESATIVADO",
        "DOIS_FATORES_REMOVIDO",
    ] {
        let t = m.invoke_texto(k.into());
        assert!(!t.is_empty() && t != FALLBACK, "aviso sem mensagem: {k}");
    }
    for k in [
        "SENHA_CURTA",
        "SENHA_TAMANHO",
        "SENHA_IGUAL",
        "SENHAS_DIFERENTES",
        "SENHA_ATUAL_ERRADA",
        "CODIGO_6_DIGITOS",
        "CODIGO_INVALIDO",
        "RECUPERACAO_INVALIDA",
        "FILIAL_INATIVA",
        "DATA_INVALIDA",
        "PERIODO_INVALIDO",
    ] {
        let t = m.invoke_campo(k.into());
        assert!(!t.is_empty() && t != FALLBACK, "campo sem mensagem: {k}");
    }
    assert_eq!(m.invoke_erro("QUALQUER".into()), FALLBACK);
}

/// Entradas (msgctxt, msgid, msgstr[]) de um .po/.pot: junta linhas de continuacao
/// e formas plurais (`msgstr[n]`); ignora o cabecalho (msgid vazio) e comentarios.
fn pares(txt: &str) -> Vec<(String, String, Vec<String>)> {
    // Entrada atual: [msgctxt, msgid, msgstr...]; `campo` = indice da que recebe continuacoes.
    let (mut e, mut campo, mut out) = (vec![String::new(); 2], None::<usize>, vec![]);
    for l in txt.lines().map(str::trim).chain([""]) {
        if l.is_empty() {
            if !e[1].is_empty() {
                let s = e.split_off(2);
                out.push((std::mem::take(&mut e[0]), std::mem::take(&mut e[1]), s));
            }
            e = vec![String::new(); 2];
            campo = None;
            continue;
        }
        if !l.starts_with('"') {
            let chave = l.split(' ').next().unwrap_or_default();
            campo = match chave {
                "msgctxt" => Some(0),
                "msgid" => Some(1),
                k if k == "msgstr" || k.starts_with("msgstr[") => {
                    e.push(String::new());
                    Some(e.len() - 1)
                }
                _ => None, // comentarios e msgid_plural
            };
        }
        if let Some(c) = campo {
            // Conteudo entre a primeira e a ultima aspa da linha.
            let v = l.find('"').map_or("", |i| &l[i..]);
            e[c].push_str(
                v.strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .unwrap_or(""),
            );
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
    assert!(
        pot.iter()
            .any(|(_, i, _)| i.starts_with("A cadeia de hashes")
                && i.ends_with("anteriores estão íntegros.")),
        "msgid em varias linhas nao foi lido"
    );
    assert!(
        pot.iter()
            .any(|(_, i, s)| i == "{n} permissão" && s.len() == 2),
        "entrada plural nao foi lida"
    );
    for (c, i, _) in &pot {
        let t = en.iter().find(|(c2, i2, _)| c2 == c && i2 == i);
        assert!(
            t.is_some_and(|(_, _, s)| !s.is_empty() && s.iter().all(|s| !s.is_empty())),
            "sem traducao en: [{c}] {i}"
        );
    }
}

#[test]
fn catalogo_en_traduz_em_execucao() {
    let j = janela();
    slint::select_bundled_translation("en").unwrap();
    assert_eq!(
        j.global::<app::Mensagens>().invoke_erro("REDE".into()),
        "Could not connect to the server. Check the address and network."
    );
}
