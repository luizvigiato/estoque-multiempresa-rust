//! Tela Parceiros: lista com busca e papel (`GET /parceiros`), cadastro (`POST`) e edicao
//! (`PUT /parceiros/{id}`, preservando endereco e contatos).
use super::{
    formatar_documento,
    shell::{Shell, erro_campo, modelo},
};
use crate::{AppWindow, LinhaParceiro, ParceirosUi};
use dominio::{
    documentos::{Cnpj, Cpf},
    permissoes::Permissao,
    produtos::{FiltroParceiros, ParceiroEntrada, ParceiroSaida},
};
use serde_json::json;
use slint::{ComponentHandle, SharedString, Timer, TimerMode};
use std::{rc::Rc, time::Duration};

/// Ordem de `ParceirosUi.opcoes-papel` (None = todos).
const PAPEIS: [Option<&str>; 3] = [None, Some("fornecedor"), Some("cliente")];
const PAUSA_BUSCA: Duration = Duration::from_millis(400);

/// Lista carregada e numero de sequencia (so a resposta mais recente e aceita).
#[derive(Default)]
pub(crate) struct Consulta {
    seq: u64,
    parceiros: Vec<ParceiroSaida>,
}

#[must_use]
pub fn linha_do_parceiro(p: &ParceiroSaida) -> LinhaParceiro {
    LinhaParceiro {
        id: p.id.to_string().into(),
        nome: p.nome.as_str().into(),
        documento: formatar_documento(&p.documento).into(),
        fornecedor: p.fornecedor,
        cliente: p.cliente,
        ativo: p.ativo,
    }
}

/// CPF (11 digitos) ou CNPJ (14) valido, so digitos; `None` = invalido.
fn documento(s: &str) -> Option<String> {
    Cpf::parse(s)
        .map(|c| c.digitos().to_owned())
        .or_else(|_| Cnpj::parse(s).map(|c| c.digitos().to_owned()))
        .ok()
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ParceirosUi>();
    let pausa = Rc::new(Timer::default());
    // A pausa pode vencer depois de sair da tela.
    let buscar = Rc::new(s.com(|s, j, ()| {
        if j.get_tela_atual() == crate::Tela::Parceiros {
            carregar(s, j);
        }
    }));
    g.on_buscar({
        let (pausa, buscar) = (pausa.clone(), buscar.clone());
        move || {
            pausa.stop();
            buscar(());
        }
    });
    g.on_busca_editada(move || {
        let buscar = buscar.clone();
        pausa.start(TimerMode::SingleShot, PAUSA_BUSCA, move || buscar(()));
    });
    let salvar = s.com(|s, j, ()| salvar(s, j));
    g.on_salvar(move || salvar(()));
    g.on_formatar_documento(|t| formatar_documento(&t).into());
}

pub(crate) fn carregar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ParceirosUi>();
    let (cliente, seq) = {
        let mut e = s.estado.borrow_mut();
        let Some(sessao) = &e.sessao else { return };
        g.set_pode_editar(
            sessao
                .permissoes_globais()
                .contains(&Permissao::FornecedorEditar),
        );
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.parceiros.seq += 1;
        (cliente, e.parceiros.seq)
    };
    let busca = g.get_busca().trim().to_owned();
    let filtro = FiltroParceiros {
        busca: (!busca.is_empty()).then_some(busca),
        papel: usize::try_from(g.get_papel())
            .ok()
            .and_then(|i| PAPEIS.get(i).copied().flatten())
            .map(str::to_owned),
    };
    s.carregar(
        async move { cliente.parceiros(&filtro).await },
        move |s, j, parceiros| {
            let mut e = s.estado.borrow_mut();
            if e.parceiros.seq != seq {
                return;
            }
            let g = j.global::<ParceirosUi>();
            g.set_linhas(modelo(parceiros.iter().map(linha_do_parceiro).collect()));
            g.set_selecionada(-1);
            e.parceiros.parceiros = parceiros;
        },
    );
}

fn salvar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ParceirosUi>();
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    let Some(doc) = documento(&g.get_documento()) else {
        return erro_campo(j, "documento", "DADOS_INVALIDOS");
    };
    let id = g.get_id();
    let existente = s
        .estado
        .borrow()
        .parceiros
        .parceiros
        .iter()
        .find(|p| p.id.to_string() == id.as_str())
        .cloned();
    if !id.is_empty() && existente.is_none() {
        return j.set_aviso("NAO_ENCONTRADO".into());
    }
    let pedido = ParceiroEntrada {
        documento: doc,
        nome: g.get_nome().trim().to_owned(),
        fornecedor: g.get_fornecedor(),
        cliente: g.get_cliente(),
        endereco: existente
            .as_ref()
            .map_or_else(|| json!({}), |p| p.endereco.clone()),
        contatos: existente
            .as_ref()
            .map_or_else(|| json!({}), |p| p.contatos.clone()),
        ativo: g.get_ativo(),
    };
    s.enviar(
        &["documento", "nome", "fornecedor"],
        async move {
            match existente {
                Some(atual) => cliente.atualizar_parceiro(atual.id, &pedido).await,
                None => cliente.criar_parceiro(&pedido).await,
            }
        },
        |s, j, _| {
            j.global::<ParceirosUi>().set_dialogo_aberto(false);
            j.set_aviso("SALVO".into());
            carregar(s, j);
        },
    );
}

/// Esquece dados e filtros e fecha o dialogo (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<ParceirosUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_busca(SharedString::new());
    g.set_papel(0);
    g.set_dialogo_aberto(false);
}

#[cfg(test)]
mod testes {
    use super::*;
    use uuid::Uuid;

    fn parceiro(documento: &str) -> ParceiroSaida {
        ParceiroSaida {
            id: Uuid::nil(),
            documento: documento.into(),
            tipo_documento: if documento.len() == 11 { "cpf" } else { "cnpj" }.into(),
            nome: "Ana".into(),
            fornecedor: false,
            cliente: true,
            endereco: json!({}),
            contatos: json!({}),
            ativo: true,
        }
    }

    #[test]
    fn linha_do_parceiro_mascara_documento() {
        let l = linha_do_parceiro(&parceiro("52998224725"));
        assert_eq!(l.documento, "529.982.247-25");
        assert!(l.cliente && !l.fornecedor && l.ativo);
        assert_eq!(
            linha_do_parceiro(&parceiro("11444777000161")).documento,
            "11.444.777/0001-61"
        );
        // Dado inesperado da API: mostra como veio.
        assert_eq!(linha_do_parceiro(&parceiro("123")).documento, "123");
    }

    #[test]
    fn documento_aceita_cpf_ou_cnpj_validos() {
        assert_eq!(documento("529.982.247-25").as_deref(), Some("52998224725"));
        assert_eq!(
            documento("11.444.777/0001-61").as_deref(),
            Some("11444777000161")
        );
        assert_eq!(documento("529.982.247-26"), None);
        assert_eq!(documento("11444777000162"), None);
        assert_eq!(documento(""), None);
    }
}
