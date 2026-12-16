//! Tela Usuarios: lista (`GET /usuarios`, com perfis e filiais para os resumos e opcoes),
//! novo (`POST`, a partir de um colaborador existente ou com nome e CPF), atribuicoes (`PUT /usuarios/{id}/atribuicoes`, substitui todas) e
//! desativar/reativar (`POST /usuarios/{id}/desativar|reativar`) e senha temporaria
//! (`POST /usuarios/{id}/senha`) e remover o 2FA (`POST /usuarios/{id}/2fa/remover`).
use super::shell::{Shell, erro_campo, modelo};
use crate::cliente::ErroCliente;
use crate::{AppWindow, ErroCampo, LinhaAtribuicao, LinhaUsuario, UsuariosUi};
use dominio::{
    auth::{NovaSenha, senha_valida},
    cadastros::{
        AtribuicaoEntrada, AtribuicaoSaida, AtribuicoesEntrada, FilialSaida, UsuarioEntrada,
        UsuarioSaida,
    },
    documentos::Cpf,
    erros::CodigoErro,
    permissoes::Permissao,
    rh::{ColaboradorSaida, FiltroColaboradores, SituacaoColaborador},
};
use slint::{ComponentHandle, Model, SharedString};
use uuid::Uuid;

/// Campos do usuario novo cujo erro da API destaca o campo.
const CAMPOS: &[&str] = &[
    "colaborador_id",
    "nome",
    "cpf",
    "email",
    "senha",
    "atribuicoes",
];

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
        dois_fatores: u.dois_fatores,
    }
}

/// Indices da UI -> atribuicoes (filial 0 = todas, `filiais` = so as ativas), sem pares
/// repetidos; erro = chave da mensagem (linha ainda em filial inativa ou indice invalido).
fn atribuicoes_da_ui(
    linhas: &[LinhaAtribuicao],
    filiais: &[FilialSaida],
    perfis: &[Uuid],
) -> Result<Vec<AtribuicaoEntrada>, &'static str> {
    if linhas.iter().any(|l| !l.filial_inativa.is_empty()) {
        return Err("FILIAL_INATIVA");
    }
    let invalido = "DADOS_INVALIDOS";
    let mut v: Vec<AtribuicaoEntrada> = Vec::new();
    for l in linhas {
        let filial_id = match usize::try_from(l.filial).map_err(|_| invalido)? {
            0 => None,
            i => Some(filiais.get(i - 1).ok_or(invalido)?.id),
        };
        let perfil_id = *usize::try_from(l.perfil)
            .ok()
            .and_then(|i| perfis.get(i))
            .ok_or(invalido)?;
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
    Ok(v)
}

/// Atribuicoes -> linhas do editor; filial inativa (fora das opcoes) fica sem indice e com o nome.
fn linhas_atribuicao(
    atrs: &[AtribuicaoSaida],
    filiais: &[FilialSaida],
    perfis: &[Uuid],
) -> Vec<LinhaAtribuicao> {
    let ativas = filiais_ativas(filiais);
    atrs.iter()
        .map(|a| {
            let posicao = a
                .filial_id
                .map(|id| ativas.iter().position(|f| f.id == id).map(|i| i + 1));
            let inativa = match (a.filial_id, posicao) {
                (Some(id), Some(None)) => filiais
                    .iter()
                    .find(|f| f.id == id)
                    .map_or("?", |f| f.nome.as_str()),
                _ => "",
            };
            LinhaAtribuicao {
                filial: posicao.map_or(0, indice),
                perfil: indice(perfis.iter().position(|p| *p == a.perfil_id)),
                filial_inativa: inativa.into(),
            }
        })
        .collect()
}

/// Opcoes de filial das atribuicoes: so as ativas (indice da UI - 1).
fn filiais_ativas(filiais: &[FilialSaida]) -> Vec<FilialSaida> {
    filiais.iter().filter(|f| f.ativa).cloned().collect()
}

fn indice(i: Option<usize>) -> i32 {
    i.and_then(|i| i32::try_from(i).ok()).unwrap_or(-1)
}

/// Colaboradores que podem ganhar usuario: sem usuario e nao desligados (a API confere de novo).
#[must_use]
pub fn colaboradores_livres(v: &[ColaboradorSaida]) -> Vec<&ColaboradorSaida> {
    v.iter()
        .filter(|c| c.usuario_id.is_none() && c.situacao != SituacaoColaborador::Desligado)
        .collect()
}

/// CPF com mascara se valido; senao o texto como veio.
fn formatar_cpf(s: &str) -> String {
    Cpf::parse(s).map_or_else(|_| s.to_owned(), |c| c.to_string())
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<UsuariosUi>();
    let novo = s.com(|s, j, ()| {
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
        carregar_livres(s, j);
    });
    g.on_novo(move || novo(()));
    g.on_editar_atribuicoes(s.com(editar_atribuicoes));
    let adicionar = s.com(|_, j, ()| {
        let g = j.global::<UsuariosUi>();
        let mut v: Vec<_> = g.get_atribuicoes().iter().collect();
        v.push(LinhaAtribuicao::default());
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
    let redefinir = s.com(|s, j, ()| redefinir_senha(s, j));
    g.on_redefinir_senha(move || redefinir(()));
    let remover = s.com(|s, j, ()| remover_2fa(s, j));
    g.on_remover_2fa(move || remover(()));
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
    let perfis: Vec<Uuid> = e.perfis.iter().map(|p| p.id).collect();
    let linhas = linhas_atribuicao(&usuario.atribuicoes, &e.filiais, &perfis);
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

/// Opcoes do combo "Colaborador": "Novo" e, com `rh.ver` em alguma atribuicao, os
/// colaboradores visiveis sem usuario. Sem `rh.ver` so "Novo" (a UI explica).
fn carregar_livres(s: &Shell, j: &AppWindow) {
    let g = j.global::<UsuariosUi>();
    let rotulo_novo = g.get_rotulo_novo_colaborador();
    g.set_opcoes_colaborador(modelo(vec![rotulo_novo.clone()]));
    g.set_colaborador(0);
    let (cliente, com_rh, seq) = {
        let mut e = s.estado.borrow_mut();
        e.seq_livres += 1;
        e.colaboradores_livres.clear();
        let com_rh = e.sessao.as_ref().is_some_and(|x| {
            x.eu.atribuicoes
                .iter()
                .any(|a| a.permissoes.contains(&Permissao::RhVer))
        });
        (e.cliente_sessao(), com_rh, e.seq_livres)
    };
    g.set_sem_rh(!com_rh);
    let (Some(cliente), true) = (cliente, com_rh) else {
        return;
    };
    s.carregar(
        async move { cliente.colaboradores(&FiltroColaboradores::default()).await },
        move |s, j, v| {
            let mut e = s.estado.borrow_mut();
            if e.seq_livres != seq {
                return;
            }
            let livres = colaboradores_livres(&v);
            j.global::<UsuariosUi>().set_opcoes_colaborador(modelo(
                std::iter::once(rotulo_novo)
                    .chain(
                        livres
                            .iter()
                            .map(|c| format!("{} ({})", c.nome, c.cpf_mascarado).into()),
                    )
                    .collect(),
            ));
            e.colaboradores_livres = livres.iter().map(|c| c.id).collect();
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
    let (cliente, atribuicoes, eu, colaborador_id) = {
        let estado = s.estado.borrow();
        let Some(cliente) = estado.cliente_sessao() else {
            return;
        };
        let perfis: Vec<Uuid> = estado.perfis.iter().map(|p| p.id).collect();
        let linhas: Vec<_> = g.get_atribuicoes().iter().collect();
        let atribuicoes = atribuicoes_da_ui(&linhas, &filiais_ativas(&estado.filiais), &perfis);
        let eu = estado.sessao.as_ref().map(|s| s.eu.usuario.id);
        // 0 = "Novo (nome e CPF)"; depois, os livres na ordem do combo.
        let colaborador_id = usize::try_from(g.get_colaborador() - 1)
            .ok()
            .and_then(|i| estado.colaboradores_livres.get(i))
            .copied();
        (cliente, atribuicoes, eu, colaborador_id)
    };
    let atribuicoes = match atribuicoes {
        Ok(v) => v,
        Err(chave) => return erro_campo(j, "atribuicoes", chave),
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
    let (nome, cpf) = if colaborador_id.is_some() {
        (None, None)
    } else {
        let Ok(cpf) = Cpf::parse(&g.get_cpf()) else {
            return erro_campo(j, "cpf", "DADOS_INVALIDOS");
        };
        (
            Some(g.get_nome().trim().to_owned()),
            Some(cpf.digitos().to_owned()),
        )
    };
    if g.get_senha().chars().count() < SENHA_MINIMA {
        return erro_campo(j, "senha", "SENHA_CURTA");
    }
    let pedido = UsuarioEntrada {
        nome,
        cpf,
        colaborador_id,
        email: g.get_email().trim().to_owned(),
        senha: g.get_senha().into(),
        atribuicoes,
    };
    s.enviar(
        CAMPOS,
        // O erro volta como valor: colaborador que deixou de estar livre tem mensagem propria.
        async move { Ok(cliente.criar_usuario(&pedido).await) },
        move |s, j, r| match r {
            Ok(u) => concluir(s, j, u),
            Err(ErroCliente::Api {
                codigo: CodigoErro::Conflito,
                campo: Some(c),
            }) if c == "colaborador_id" => {
                carregar_livres(s, j);
                erro_campo(j, "colaborador_id", "COLABORADOR_INDISPONIVEL");
            }
            Err(e) => s.erro_de_envio(j, &e, CAMPOS),
        },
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
        // Pode ter ganhado (ou perdido) a atribuicao global.
        s.carregar_filiais_da_empresa();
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

/// Senha temporaria digitada pelo administrador para o usuario selecionado.
fn redefinir_senha(s: &Shell, j: &AppWindow) {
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
    let pedido = NovaSenha {
        senha: g.get_temporaria().into(),
    };
    if !senha_valida(&pedido.senha) {
        return erro_campo(j, "temporaria", "SENHA_TAMANHO");
    }
    s.enviar(
        &[],
        async move { cliente.redefinir_senha(id, &pedido).await },
        |_, j, ()| {
            let g = j.global::<UsuariosUi>();
            g.set_redefinir_aberto(false);
            g.set_temporaria(SharedString::new());
            j.set_aviso("SENHA_REDEFINIDA".into());
        },
    );
}

/// Tira o 2FA do usuario selecionado (perdeu o celular e os codigos de recuperacao).
fn remover_2fa(s: &Shell, j: &AppWindow) {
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
    s.enviar(
        &[],
        async move { cliente.remover_2fa(id).await },
        |s, j, ()| {
            j.global::<UsuariosUi>().set_confirmar_remover_2fa(false);
            j.set_aviso("DOIS_FATORES_REMOVIDO".into());
            carregar(s);
        },
    );
}

/// Esquece os dados e fecha os dialogos (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<UsuariosUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_opcoes_colaborador(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_senha(SharedString::new());
    g.set_temporaria(SharedString::new());
    g.set_dialogo_aberto(false);
    g.set_confirmar_situacao(false);
    g.set_redefinir_aberto(false);
    g.set_confirmar_remover_2fa(false);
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
            dois_fatores: false,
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
        let l = |filial, perfil| LinhaAtribuicao {
            filial,
            perfil,
            ..Default::default()
        };
        let v = atribuicoes_da_ui(&[l(0, 0), l(1, 0), l(0, 0)], std::slice::from_ref(&f), &[p])
            .unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].filial_id, v[0].perfil_id), (None, p));
        assert_eq!(v[1].filial_id, Some(f.id));
        let invalido = Some("DADOS_INVALIDOS");
        assert_eq!(
            atribuicoes_da_ui(&[l(2, 0)], std::slice::from_ref(&f), &[p]).err(),
            invalido
        );
        assert_eq!(atribuicoes_da_ui(&[l(0, -1)], &[f], &[p]).err(), invalido);
    }

    #[test]
    fn atribuicao_em_filial_inativa_fica_marcada_e_bloqueia_salvar() {
        let ativa = filial("Matriz");
        let fechada = FilialSaida {
            ativa: false,
            ..filial("Fechada")
        };
        let filiais = [ativa.clone(), fechada.clone()];
        let (a1, a2) = (atrib(Some(ativa.id), "X"), atrib(Some(fechada.id), "Y"));
        let perfis = [a1.perfil_id, a2.perfil_id];
        let linhas = linhas_atribuicao(&[a1, a2], &filiais, &perfis);
        assert_eq!(
            (linhas[0].filial, linhas[0].filial_inativa.as_str()),
            (1, "")
        );
        assert_eq!(
            (linhas[1].filial, linhas[1].filial_inativa.as_str()),
            (-1, "Fechada")
        );
        let ativas = filiais_ativas(&filiais);
        assert_eq!(
            atribuicoes_da_ui(&linhas, &ativas, &perfis).err(),
            Some("FILIAL_INATIVA")
        );
        // Escolher outra filial na linha limpa a marca (feito pela UI) e libera o envio.
        let mut corrigida = linhas.clone();
        corrigida[1].filial = 0;
        corrigida[1].filial_inativa = SharedString::new();
        assert_eq!(
            atribuicoes_da_ui(&corrigida, &ativas, &perfis)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn livres_sem_usuario_e_nao_desligados() {
        let c = |nome: &str, usuario, situacao| ColaboradorSaida {
            id: Uuid::new_v4(),
            nome: nome.into(),
            cpf_mascarado: String::new(),
            nascimento: None,
            email: None,
            telefone: None,
            endereco: None,
            cargo: None,
            setor: None,
            filial_id: None,
            filial_nome: None,
            tipo_contrato: None,
            admissao: None,
            desligamento: None,
            situacao,
            usuario_id: usuario,
        };
        let v = [
            c("A", None, SituacaoColaborador::Ferias),
            c("B", Some(Uuid::new_v4()), SituacaoColaborador::Ativo),
            c("C", None, SituacaoColaborador::Desligado),
            c("D", None, SituacaoColaborador::Afastado),
        ];
        let nomes: Vec<_> = colaboradores_livres(&v)
            .iter()
            .map(|c| c.nome.as_str())
            .collect();
        assert_eq!(nomes, ["A", "D"]);
    }

    #[test]
    fn cpf_formatado_quando_valido() {
        assert_eq!(formatar_cpf("52998224725"), "529.982.247-25");
        assert_eq!(formatar_cpf("123"), "123");
    }
}
