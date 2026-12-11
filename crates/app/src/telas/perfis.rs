//! Tela Perfis: lista (`GET /perfis`), novo/edicao (`POST`/`PUT /perfis/{id}`) e exclusao
//! (`DELETE /perfis/{id}`; 409 = perfil em uso). Perfis padrao sao editaveis como os demais (a API permite).
use super::shell::{Shell, modelo};
use crate::cliente::ErroCliente;
use crate::{AppWindow, ItemPermissao, LinhaPerfil, PerfisUi};
use dominio::{
    cadastros::{PerfilEntrada, PerfilSaida},
    erros::CodigoErro,
    permissoes::Permissao,
};
use slint::{ComponentHandle, Model, SharedString};

/// Modulo = prefixo antes do ponto (`estoque.ajustar` -> `estoque`).
fn modulo(p: Permissao) -> &'static str {
    let s = p.as_str();
    s.split_once('.').map_or(s, |(m, _)| m)
}

/// Grupos por modulo na ordem da primeira aparicao (estavel).
#[must_use]
pub fn agrupar_permissoes_por_modulo(ps: &[Permissao]) -> Vec<(&'static str, Vec<Permissao>)> {
    let mut grupos: Vec<(&'static str, Vec<Permissao>)> = Vec::new();
    for &p in ps {
        match grupos.iter_mut().find(|(m, _)| *m == modulo(p)) {
            Some((_, v)) => v.push(p),
            None => grupos.push((modulo(p), vec![p])),
        }
    }
    grupos
}

fn linha_do_perfil(p: &PerfilSaida) -> LinhaPerfil {
    LinhaPerfil {
        id: p.id.to_string().into(),
        nome: p.nome.as_str().into(),
        permissoes: i32::try_from(p.permissoes.len()).unwrap_or(i32::MAX),
    }
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<PerfisUi>();
    let grupos = agrupar_permissoes_por_modulo(Permissao::todas());
    g.set_modulos(modelo(grupos.iter().map(|(m, _)| (*m).into()).collect()));
    let novo = s.com(|_, j, ()| abrir(j, "", "", &[]));
    g.on_novo(move || novo(()));
    g.on_editar(s.com(|s, j, l: LinhaPerfil| {
        let e = s.estado.borrow();
        if let Some(p) = e.perfis.iter().find(|p| p.id.to_string() == l.id.as_str()) {
            abrir(j, &l.id, &p.nome, &p.permissoes);
        }
    }));
    let salvar = s.com(|s, j, ()| salvar(s, j));
    g.on_salvar(move || salvar(()));
    let excluir = s.com(|s, j, ()| excluir(s, j));
    g.on_excluir(move || excluir(()));
}

/// Abre o dialogo com as permissoes agrupadas e as `marcadas` ligadas.
fn abrir(j: &AppWindow, id: &str, nome: &str, marcadas: &[Permissao]) {
    let itens = agrupar_permissoes_por_modulo(Permissao::todas())
        .into_iter()
        .flat_map(|(m, ps)| {
            ps.into_iter().map(move |p| ItemPermissao {
                codigo: p.as_str().into(),
                modulo: m.into(),
                marcada: marcadas.contains(&p),
            })
        })
        .collect();
    j.global::<crate::ErroCampo>()
        .set_campo(SharedString::new());
    let g = j.global::<PerfisUi>();
    g.set_id(id.into());
    g.set_nome(nome.into());
    g.set_permissoes(modelo(itens));
    g.set_dialogo_aberto(true);
}

pub(crate) fn carregar(s: &Shell) {
    let Some(c) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    s.carregar(async move { c.perfis().await }, |s, j, perfis| {
        let g = j.global::<PerfisUi>();
        g.set_linhas(modelo(perfis.iter().map(linha_do_perfil).collect()));
        g.set_selecionada(-1);
        s.estado.borrow_mut().perfis = perfis;
    });
}

fn salvar(s: &Shell, j: &AppWindow) {
    let Some(c) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    let g = j.global::<PerfisUi>();
    let pedido = PerfilEntrada {
        nome: g.get_nome().trim().to_owned(),
        permissoes: g
            .get_permissoes()
            .iter()
            .filter(|p| p.marcada)
            .map(|p| p.codigo.into())
            .collect(),
    };
    let id = g.get_id().parse().ok();
    s.enviar(
        &["nome", "permissoes"],
        async move {
            match id {
                Some(id) => c.atualizar_perfil(id, &pedido).await,
                None => c.criar_perfil(&pedido).await,
            }
        },
        |s, j, _| {
            j.global::<PerfisUi>().set_dialogo_aberto(false);
            j.set_aviso("SALVO".into());
            carregar(s);
        },
    );
}

fn excluir(s: &Shell, j: &AppWindow) {
    let g = j.global::<PerfisUi>();
    let id = usize::try_from(g.get_selecionada())
        .ok()
        .and_then(|i| g.get_linhas().row_data(i))
        .and_then(|l| l.id.parse().ok());
    let (Some(id), Some(cliente)) = (id, s.estado.borrow().cliente_sessao()) else {
        return;
    };
    s.enviar(
        &[],
        async move {
            // 409 aqui so pode ser "perfil em uso": vira aviso proprio.
            match cliente.excluir_perfil(id).await {
                Ok(()) => Ok(true),
                Err(ErroCliente::Api {
                    codigo: CodigoErro::Conflito,
                    ..
                }) => Ok(false),
                Err(e) => Err(e),
            }
        },
        |s, j, excluido| {
            j.global::<PerfisUi>().set_confirmar_exclusao(false);
            j.set_aviso(
                if excluido {
                    "EXCLUIDO"
                } else {
                    "PERFIL_EM_USO"
                }
                .into(),
            );
            carregar(s);
        },
    );
}

/// Esquece os dados e fecha os dialogos (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<PerfisUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_dialogo_aberto(false);
    g.set_confirmar_exclusao(false);
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn agrupar_permissoes_por_modulo_estavel() {
        let g = agrupar_permissoes_por_modulo(Permissao::todas());
        let modulos: Vec<_> = g.iter().map(|(m, _)| *m).collect();
        assert_eq!(
            modulos,
            [
                "empresa",
                "usuario",
                "auditoria",
                "produto",
                "estoque",
                "fornecedor",
                "rh",
                "relatorio"
            ]
        );
        assert_eq!(g.iter().map(|(_, v)| v.len()).sum::<usize>(), 16);
        assert_eq!(
            g[4].1,
            [
                Permissao::EstoqueEntrada,
                Permissao::EstoqueSaida,
                Permissao::EstoqueAjustar,
                Permissao::EstoqueTransferir
            ]
        );
        // Ordem de entrada embaralhada: grupos seguem a primeira aparicao.
        let g = agrupar_permissoes_por_modulo(&[
            Permissao::RhVer,
            Permissao::ProdutoVer,
            Permissao::RhEditar,
        ]);
        assert_eq!(
            g,
            [
                ("rh", vec![Permissao::RhVer, Permissao::RhEditar]),
                ("produto", vec![Permissao::ProdutoVer])
            ]
        );
    }
}
