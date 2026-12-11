//! Tela Empresa: `GET /empresa` ao abrir, `PUT /empresa` ao salvar.
use super::{formatar_cnpj, shell::Shell};
use crate::{AppWindow, EmpresaUi};
use dominio::cadastros::{EmpresaEntrada, EmpresaSaida};
use slint::{ComponentHandle, SharedString};

/// Codigos na ordem do `ComboBox` da tela.
const REGIMES: [&str; 3] = ["simples", "presumido", "real"];

/// Indice do `ComboBox`; -1 se o codigo for desconhecido.
fn indice_regime(codigo: &str) -> i32 {
    REGIMES
        .iter()
        .position(|r| *r == codigo)
        .and_then(|i| i32::try_from(i).ok())
        .unwrap_or(-1)
}

/// PUT a partir da tela; endereco, contatos e regime desconhecido vem de `atual`.
fn entrada(
    atual: &EmpresaSaida,
    razao_social: &str,
    nome_fantasia: &str,
    inscricao_estadual: &str,
    regime: i32,
) -> EmpresaEntrada {
    let ie = inscricao_estadual.trim();
    EmpresaEntrada {
        razao_social: razao_social.trim().to_owned(),
        nome_fantasia: nome_fantasia.trim().to_owned(),
        inscricao_estadual: (!ie.is_empty()).then(|| ie.to_owned()),
        regime_tributario: usize::try_from(regime)
            .ok()
            .and_then(|i| REGIMES.get(i))
            .map_or_else(|| atual.regime_tributario.clone(), |r| (*r).to_owned()),
        endereco: atual.endereco.clone(),
        contatos: atual.contatos.clone(),
    }
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let salvar = s.com(|s, j, ()| salvar(s, j));
    j.global::<EmpresaUi>().on_salvar(move || salvar(()));
}

pub(crate) fn carregar(s: &Shell) {
    let Some(c) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    s.carregar(async move { c.empresa().await }, mostrar);
}

fn mostrar(s: &Shell, j: &AppWindow, e: EmpresaSaida) {
    let g = j.global::<EmpresaUi>();
    g.set_razao_social(e.razao_social.as_str().into());
    g.set_nome_fantasia(e.nome_fantasia.as_str().into());
    g.set_inscricao_estadual(e.inscricao_estadual.as_deref().unwrap_or_default().into());
    g.set_cnpj(formatar_cnpj(&e.cnpj).into());
    g.set_regime(indice_regime(&e.regime_tributario));
    g.set_carregada(true);
    s.estado.borrow_mut().empresa = Some(e);
}

fn salvar(s: &Shell, j: &AppWindow) {
    let g = j.global::<EmpresaUi>();
    let (cliente, pedido) = {
        let estado = s.estado.borrow();
        let (Some(cliente), Some(atual)) = (estado.cliente_sessao(), estado.empresa.as_ref())
        else {
            return;
        };
        let pedido = entrada(
            atual,
            &g.get_razao_social(),
            &g.get_nome_fantasia(),
            &g.get_inscricao_estadual(),
            g.get_regime(),
        );
        (cliente, pedido)
    };
    s.enviar(
        &["razao_social", "nome_fantasia", "inscricao_estadual"],
        async move { cliente.atualizar_empresa(&pedido).await },
        |s, j, e| {
            // O cabecalho mostra o nome fantasia da sessao.
            j.set_nome_empresa(e.nome_fantasia.as_str().into());
            if let Some(sessao) = s.estado.borrow_mut().sessao.as_mut() {
                sessao.eu.empresa.nome_fantasia.clone_from(&e.nome_fantasia);
            }
            mostrar(s, j, e);
            j.set_aviso("SALVO".into());
        },
    );
}

/// Esquece os dados (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<EmpresaUi>();
    for set in [
        EmpresaUi::set_razao_social,
        EmpresaUi::set_nome_fantasia,
        EmpresaUi::set_inscricao_estadual,
        EmpresaUi::set_cnpj,
    ] {
        set(&g, SharedString::new());
    }
    g.set_regime(-1);
    g.set_carregada(false);
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    fn empresa() -> EmpresaSaida {
        EmpresaSaida {
            id: uuid::Uuid::nil(),
            razao_social: "Razao".into(),
            nome_fantasia: "Fantasia".into(),
            cnpj: "11222333000181".into(),
            inscricao_estadual: Some("123".into()),
            regime_tributario: "presumido".into(),
            endereco: json!({"cidade": "X"}),
            contatos: json!({"tel": "1"}),
            criado_em: chrono::Utc::now(),
        }
    }

    #[test]
    fn regime_ida_e_volta() {
        for (i, r) in REGIMES.iter().enumerate() {
            let i = i32::try_from(i).unwrap();
            assert_eq!(indice_regime(r), i);
            assert_eq!(entrada(&empresa(), "a", "b", "", i).regime_tributario, *r);
        }
        assert_eq!(indice_regime("outro"), -1);
        assert_eq!(
            entrada(&empresa(), "a", "b", "", -1).regime_tributario,
            "presumido"
        );
    }

    #[test]
    fn entrada_preserva_endereco_e_ie_vazia_vira_none() {
        let e = entrada(&empresa(), " Nova ", "Loja", "  ", 0);
        assert_eq!(e.razao_social, "Nova");
        assert_eq!(e.inscricao_estadual, None);
        assert_eq!(e.endereco, json!({"cidade": "X"}));
        assert_eq!(e.contatos, json!({"tel": "1"}));
    }
}
