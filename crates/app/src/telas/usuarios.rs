//! Tela Usuarios: lista (`GET /usuarios`, com perfis e filiais para os resumos e opcoes),
//! novo (`POST`), atribuicoes (`PUT /usuarios/{id}/atribuicoes`, substitui todas) e
//! desativar/reativar (`POST /usuarios/{id}/desativar|reativar`).
use super::shell::{Shell, erro_campo, modelo};
use crate::{AppWindow, ErroCampo, LinhaAtribuicao, LinhaUsuario, UsuariosUi};
use dominio::{
    cadastros::{
        AtribuicaoEntrada, AtribuicaoSaida, AtribuicoesEntrada, FilialSaida, UsuarioEntrada,
        UsuarioSaida,
    },
    documentos::Cpf,
};
use slint::{ComponentHandle, Model, SharedString};
use uuid::Uuid;

/// Minimo da API para a senha.
const SENHA_MINIMA: usize = 10;

/// "Perfil (todas) · Perfil (Filial)", globais primeiro; `todas` vem traduzido da UI.
#[must_use]
pub fn resumo_atribuicoes(
    atrs: &[AtribuicaoSaida],
    filiais: &[FilialSaida],
    todas: &str,
) -> String {
    let mut atrs: Vec<_> = atrs.iter().collect();
    atrs.sort_by_key(|a| a.filial_id.is_some());
    atrs.iter()
        .map(|a| {
            let filial = a.filial_id.map_or(todas, |id| {
                filiais
                    .iter()
                    .find(|f| f.id == id)
                    .map_or("?", |f| f.nome.as_str())
            });
            format!("{} ({filial})", a.perfil_nome)
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Linha da tabela; `proprio` (usuario da sessao) esconde "Desativar".
#[must_use]
pub fn linha_do_usuario(
    u: &UsuarioSaida,
    eu: Uuid,
    filiais: &[FilialSaida],
    todas: &str,
) -> LinhaUsuario {
    LinhaUsuario {
        id: u.id.to_string().into(),
        nome: u.nome.as_str().into(),
        email: u.email.as_str().into(),
        ativo: u.ativo,
        resumo: resumo_atribuicoes(&u.atribuicoes, filiais, todas).into(),
        proprio: u.id == eu,
    }
}

/// Indices da UI -> atribuicoes (filial 0 = todas), sem pares repetidos; `None` = indice invalido.
fn atribuicoes_da_ui(
    linhas: &[LinhaAtribuicao],
    filiais: &[FilialSaida],
    perfis: &[Uuid],
) -> Option<Vec<AtribuicaoEntrada>> {
    let mut v: Vec<AtribuicaoEntrada> = Vec::new();
    for l in linhas {
        let filial_id = match usize::try_from(l.filial).ok()? {
            0 => None,
            i => Some(filiais.get(i - 1)?.id),
        };
        let perfil_id = *perfis.get(usize::try_from(l.perfil).ok()?)?;
        if !v
            .iter()
            .any(|a| a.filial_id == filial_id && a.perfil_id == perfil_id)
        {
            v.push(AtribuicaoEntrada {
                filial_id,
                perfil_id,
            });
        }
    }
    Some(v)
}

/// Opcoes de filial das atribuicoes: so as ativas (indice da UI - 1).
fn filiais_ativas(filiais: &[FilialSaida]) -> Vec<FilialSaida> {
    filiais.iter().filter(|f| f.ativa).cloned().collect()
}

fn indice(i: Option<usize>) -> i32 {
    i.and_then(|i| i32::try_from(i).ok()).unwrap_or(-1)
}

/// CPF com mascara se valido; senao o texto como veio.
fn formatar_cpf(s: &str) -> String {
    Cpf::parse(s).map_or_else(|_| s.to_owned(), |c| c.to_string())
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<UsuariosUi>();
    let novo = s.com(|_, j, ()| {
        j.global::<ErroCampo>().set_campo(SharedString::new());
        let g = j.global::<UsuariosUi>();
        g.set_id(SharedString::new());
        g.set_nome(SharedString::new());
        g.set_cpf(SharedString::new());
        g.set_email(SharedString::new());
        g.set_senha(SharedString::new());
        g.set_proprio(false);
        g.set_atribuicoes(modelo(Vec::new()));
        g.set_dialogo_aberto(true);
    });
    g.on_novo(move || novo(()));
    g.on_editar_atribuicoes(s.com(editar_atribuicoes));
    let adicionar = s.com(|_, j, ()| {
        let g = j.global::<UsuariosUi>();
        let mut v: Vec<_> = g.get_atribuicoes().iter().collect();
        v.push(LinhaAtribuicao {
            filial: 0,
            perfil: 0,
        });
        g.set_atribuicoes(modelo(v));
    });
    g.on_adicionar_atribuicao(move || adicionar(()));
    g.on_remover_atribuicao(s.com(|_, j, i: i32| {
        let g = j.global::<UsuariosUi>();
        let mut v: Vec<_> = g.get_atribuicoes().iter().collect();
        if let Some(i) = usize::try_from(i).ok().filter(|i| *i < v.len()) {
            v.remove(i);
            g.set_atribuicoes(modelo(v));
        }
    }));
    let salvar = s.com(|s, j, ()| salvar(s, j));
    g.on_salvar(move || salvar(()));
    let alternar = s.com(|s, j, ()| alternar_situacao(s, j));
    g.on_alternar_situacao(move || alternar(()));
    g.on_formatar_cpf(|t| formatar_cpf(&t).into());
}

fn editar_atribuicoes(s: &Shell, j: &AppWindow, linha: LinhaUsuario) {
    let e = s.estado.borrow();
    let Some(usuario) = e
        .usuarios
        .iter()
        .find(|u| u.id.to_string() == linha.id.as_str())
    else {
        return;
    };
    let ativas = filiais_ativas(&e.filiais);
    let linhas = usuario
        .atribuicoes
        .iter()
        .map(|a| LinhaAtribuicao {
            filial: a.filial_id.map_or(0, |id| {
                indice(ativas.iter().position(|f| f.id == id).map(|i| i + 1))
            }),
            perfil: indice(e.perfis.iter().position(|p| p.id == a.perfil_id)),
        })
        .collect();
    j.global::<ErroCampo>().set_campo(SharedString::new());
    let g = j.global::<UsuariosUi>();
    g.set_id(linha.id);
    g.set_nome(linha.nome);
    g.set_proprio(linha.proprio);
    g.set_atribuicoes(modelo(linhas));
    g.set_dialogo_aberto(true);
}

/// Usuarios, perfis e filiais juntos: resumos e opcoes dos combos dependem dos tres.
pub(crate) fn carregar(s: &Shell) {
    let Some(c) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    s.carregar(
        async move { tokio::try_join!(c.usuarios(), c.perfis(), c.filiais()) },
        |s, j, (usuarios, perfis, filiais)| {
            let mut e = s.estado.borrow_mut();
            e.usuarios = usuarios;
            e.perfis = perfis;
            e.filiais = filiais;
            mostrar(&e, j);
        },
    );
}

fn mostrar(e: &super::shell::Estado, j: &AppWindow) {
    let Some(eu) = e.sessao.as_ref().map(|s| s.eu.usuario.id) else {
        return;
    };
    let g = j.global::<UsuariosUi>();
    let todas = g.get_rotulo_todas();
    g.set_linhas(modelo(
        e.usuarios
            .iter()
            .map(|u| linha_do_usuario(u, eu, &e.filiais, &todas))
            .collect(),
    ));
    g.set_selecionada(-1);
    let filiais = std::iter::once(g.get_rotulo_todas_filiais())
        .chain(
            filiais_ativas(&e.filiais)
                .iter()
                .map(|f| f.nome.as_str().into()),
        )
        .collect();
    g.set_opcoes_filiais(modelo(filiais));
    g.set_opcoes_perfis(modelo(
        e.perfis.iter().map(|p| p.nome.as_str().into()).collect(),
    ));
}

fn salvar(s: &Shell, j: &AppWindow) {
    let g = j.global::<UsuariosUi>();
    let (cliente, atribuicoes, eu) = {
        let estado = s.estado.borrow();
        let Some(cliente) = estado.cliente_sessao() else {
            return;
        };
        let perfis: Vec<Uuid> = estado.perfis.iter().map(|p| p.id).collect();
        let linhas: Vec<_> = g.get_atribuicoes().iter().collect();
        let atribuicoes = atribuicoes_da_ui(&linhas, &filiais_ativas(&estado.filiais), &perfis);
        let eu = estado.sessao.as_ref().map(|s| s.eu.usuario.id);
        (cliente, atribuicoes, eu)
    };
    let Some(atribuicoes) = atribuicoes else {
        return erro_campo(j, "atribuicoes", "DADOS_INVALIDOS");
    };
    let concluir = |s: &Shell, j: &AppWindow, _: UsuarioSaida| {
        let g = j.global::<UsuariosUi>();
        g.set_dialogo_aberto(false);
        g.set_senha(SharedString::new());
        j.set_aviso("SALVO".into());
        carregar(s);
    };
    if let Ok(id) = g.get_id().parse::<Uuid>() {
        let pedido = AtribuicoesEntrada { atribuicoes };
        s.enviar(
            &["atribuicoes"],
            async move { cliente.atualizar_atribuicoes(id, &pedido).await },
            move |s, j, u| {
                if Some(id) == eu {
                    recarregar_sessao(s);
                }
                concluir(s, j, u);
            },
        );
        return;
    }
    let cpf = g.get_cpf();
    let Ok(cpf) = Cpf::parse(&cpf) else {
        return erro_campo(j, "cpf", "DADOS_INVALIDOS");
    };
    if g.get_senha().chars().count() < SENHA_MINIMA {
        return erro_campo(j, "senha", "SENHA_CURTA");
    }
    let pedido = UsuarioEntrada {
        nome: g.get_nome().trim().to_owned(),
        cpf: cpf.digitos().to_owned(),
        email: g.get_email().trim().to_owned(),
        senha: g.get_senha().into(),
        atribuicoes,
    };
    s.enviar(
        &["nome", "cpf", "email", "senha", "atribuicoes"],
        async move { cliente.criar_usuario(&pedido).await },
        concluir,
    );
}

/// Atribuicoes do proprio usuario mudaram: relê `/auth/eu` (perfis, filiais e menu).
/// Se a filial ativa saiu, avisa e recarrega a tela com a nova filial.
fn recarregar_sessao(s: &Shell) {
    let Some(c) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    s.carregar(async move { c.eu().await }, |s, j, eu| {
        let trocou = s.estado.borrow_mut().sessao.as_mut().is_some_and(|sessao| {
            sessao.eu = eu;
            sessao.garantir_filial_ativa()
        });
        s.mostrar_sessao(j);
        if trocou {
            j.set_aviso("FILIAL_ATIVA_TROCADA".into());
            s.carregar_tela(j);
        }
    });
}

fn alternar_situacao(s: &Shell, j: &AppWindow) {
    let g = j.global::<UsuariosUi>();
    let linha = usize::try_from(g.get_selecionada())
        .ok()
        .and_then(|i| g.get_linhas().row_data(i));
    let (Some(linha), Some(cliente)) = (linha, s.estado.borrow().cliente_sessao()) else {
        return;
    };
    let Ok(id) = linha.id.parse::<Uuid>() else {
        return;
    };
    if linha.proprio && linha.ativo {
        return; // a UI nao oferece; a API tambem recusa
    }
    s.enviar(
        &[],
        async move {
            if linha.ativo {
                cliente.desativar_usuario(id).await
            } else {
                cliente.reativar_usuario(id).await
            }
        },
        |s, j, _| {
            j.global::<UsuariosUi>().set_confirmar_situacao(false);
            j.set_aviso("SALVO".into());
            carregar(s);
        },
    );
}

/// Esquece os dados e fecha os dialogos (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<UsuariosUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_senha(SharedString::new());
    g.set_dialogo_aberto(false);
    g.set_confirmar_situacao(false);
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    fn filial(nome: &str) -> FilialSaida {
        FilialSaida {
            id: Uuid::new_v4(),
            nome: nome.into(),
            cnpj: String::new(),
            endereco: json!({}),
            matriz: false,
            ativa: true,
        }
    }

    fn atrib(filial_id: Option<Uuid>, perfil: &str) -> AtribuicaoSaida {
        AtribuicaoSaida {
            filial_id,
            perfil_id: Uuid::new_v4(),
            perfil_nome: perfil.into(),
        }
    }

    fn usuario(atribuicoes: Vec<AtribuicaoSaida>) -> UsuarioSaida {
        UsuarioSaida {
            id: Uuid::new_v4(),
            nome: "Ana".into(),
            email: "ana@x.com".into(),
            ativo: true,
            atribuicoes,
        }
    }

    #[test]
    fn resumo_atribuicoes_global_primeiro() {
        let x = filial("Filial X");
        let atrs = [
            atrib(Some(x.id), "Estoquista"),
            atrib(None, "Administrador"),
        ];
        assert_eq!(
            resumo_atribuicoes(&atrs, &[x], "todas"),
            "Administrador (todas) · Estoquista (Filial X)"
        );
        assert_eq!(resumo_atribuicoes(&[], &[], "todas"), "");
    }

    #[test]
    fn nao_oferece_desativar_a_si_mesmo() {
        let u = usuario(vec![]);
        let propria = linha_do_usuario(&u, u.id, &[], "todas");
        assert!(propria.proprio && propria.ativo);
        let outra = linha_do_usuario(&u, Uuid::new_v4(), &[], "todas");
        assert!(!outra.proprio);
        assert_eq!(outra.email, "ana@x.com");
    }

    #[test]
    fn atribuicoes_da_ui_mapeia_e_remove_repetidas() {
        let f = filial("F");
        let p = Uuid::new_v4();
        let l = |filial, perfil| LinhaAtribuicao { filial, perfil };
        let v = atribuicoes_da_ui(&[l(0, 0), l(1, 0), l(0, 0)], std::slice::from_ref(&f), &[p])
            .unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].filial_id, v[0].perfil_id), (None, p));
        assert_eq!(v[1].filial_id, Some(f.id));
        assert!(atribuicoes_da_ui(&[l(2, 0)], std::slice::from_ref(&f), &[p]).is_none());
        assert!(atribuicoes_da_ui(&[l(0, -1)], &[f], &[p]).is_none());
    }

    #[test]
    fn cpf_formatado_quando_valido() {
        assert_eq!(formatar_cpf("52998224725"), "529.982.247-25");
        assert_eq!(formatar_cpf("123"), "123");
    }
}
