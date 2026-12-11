//! Tela Filiais: lista (`GET /filiais`), nova (`POST`) e edicao (`PUT /filiais/{id}`).
use super::{
    formatar_cnpj,
    shell::{Shell, erro_campo, modelo},
};
use crate::{AppWindow, FiliaisUi, LinhaFilial};
use dominio::{
    cadastros::{FilialAtualizacao, FilialEntrada, FilialSaida},
    documentos::Cnpj,
};
use slint::ComponentHandle;

#[must_use]
pub fn linha_da_filial(f: &FilialSaida) -> LinhaFilial {
    LinhaFilial {
        id: f.id.to_string().into(),
        nome: f.nome.as_str().into(),
        cnpj: formatar_cnpj(&f.cnpj).into(),
        matriz: f.matriz,
        ativa: f.ativa,
    }
}

/// Edicao preserva o endereco; a matriz nunca e enviada como inativa.
fn atualizacao(f: &FilialSaida, nome: &str, ativa: bool) -> FilialAtualizacao {
    FilialAtualizacao {
        nome: nome.trim().to_owned(),
        endereco: f.endereco.clone(),
        ativa: ativa || f.matriz,
    }
}

/// Nova filial com CNPJ validado localmente (com ou sem mascara); `None` = CNPJ invalido.
fn nova(nome: &str, cnpj: &str) -> Option<FilialEntrada> {
    Some(FilialEntrada {
        nome: nome.trim().to_owned(),
        cnpj: Cnpj::parse(cnpj).ok()?.digitos().to_owned(),
        endereco: serde_json::json!({}),
    })
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<FiliaisUi>();
    let salvar = s.com(|s, j, ()| salvar(s, j));
    g.on_salvar(move || salvar(()));
    g.on_formatar_cnpj(|t| formatar_cnpj(&t).into());
}

pub(crate) fn carregar(s: &Shell) {
    let Some(c) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    s.carregar(async move { c.filiais().await }, |s, j, filiais| {
        let g = j.global::<FiliaisUi>();
        g.set_linhas(modelo(filiais.iter().map(linha_da_filial).collect()));
        g.set_selecionada(-1);
        s.estado.borrow_mut().filiais = filiais;
    });
}

fn salvar(s: &Shell, j: &AppWindow) {
    let g = j.global::<FiliaisUi>();
    let Some(c) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    let concluir = |s: &Shell, j: &AppWindow, f: FilialSaida| {
        j.global::<FiliaisUi>().set_dialogo_aberto(false);
        // O seletor do cabecalho acompanha nome/situacao sem relogar.
        let trocou = s
            .estado
            .borrow_mut()
            .sessao
            .as_mut()
            .is_some_and(|sessao| sessao.aplicar_filial(&f));
        s.mostrar_sessao(j);
        j.set_aviso(
            if trocou {
                "FILIAL_ATIVA_TROCADA"
            } else {
                "SALVO"
            }
            .into(),
        );
        carregar(s);
    };
    let id = g.get_id();
    if id.is_empty() {
        let Some(pedido) = nova(&g.get_nome(), &g.get_cnpj()) else {
            return erro_campo(j, "cnpj", "DADOS_INVALIDOS");
        };
        s.enviar(
            &["nome", "cnpj"],
            async move { c.criar_filial(&pedido).await },
            concluir,
        );
        return;
    }
    let pedido = s
        .estado
        .borrow()
        .filiais
        .iter()
        .find(|f| f.id.to_string() == id.as_str())
        .map(|f| (f.id, atualizacao(f, &g.get_nome(), g.get_ativa())));
    let Some((id, pedido)) = pedido else {
        return j.set_aviso("NAO_ENCONTRADO".into());
    };
    s.enviar(
        &["nome"],
        async move { c.atualizar_filial(id, &pedido).await },
        concluir,
    );
}

/// Esquece os dados e fecha o dialogo (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<FiliaisUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_dialogo_aberto(false);
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

    fn filial(matriz: bool) -> FilialSaida {
        FilialSaida {
            id: Uuid::nil(),
            nome: "Centro".into(),
            cnpj: "11222333000181".into(),
            endereco: json!({"rua": "A"}),
            matriz,
            ativa: true,
        }
    }

    #[test]
    fn linha_formata_cnpj() {
        let l = linha_da_filial(&filial(true));
        assert_eq!(l.cnpj, "11.222.333/0001-81");
        assert_eq!(l.nome, "Centro");
        assert!(l.matriz && l.ativa);
        assert_eq!(l.id, Uuid::nil().to_string());
    }

    #[test]
    fn matriz_nao_desativavel() {
        let a = atualizacao(&filial(true), " Sede ", false);
        assert!(a.ativa, "matriz segue ativa");
        assert_eq!(a.nome, "Sede");
        assert_eq!(a.endereco, json!({"rua": "A"}));
        assert!(!atualizacao(&filial(false), "F", false).ativa);
    }

    #[test]
    fn nova_valida_cnpj_com_ou_sem_mascara() {
        assert_eq!(
            nova("F", "11.222.333/0002-62").unwrap().cnpj,
            "11222333000262"
        );
        assert_eq!(nova("F", "11222333000262").unwrap().endereco, json!({}));
        assert!(nova("F", "11.222.333/0002-63").is_none());
        assert!(nova("F", "").is_none());
    }
}
