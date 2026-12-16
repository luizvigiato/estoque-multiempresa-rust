//! Inicio: cartoes do painel (`GET /painel`) da filial ativa; cada cartao abre a tela
//! relacionada ja filtrada (quando ela esta no menu do usuario).
use super::shell::{Shell, modelo};
use crate::estado::{
    Tela,
    erros::{Efeito, tratar_erro},
    menu::itens_menu,
};
use crate::formato::decimal_para_texto;
use crate::{AppWindow, CartaoPainel, EstoqueUi, PainelUi, ParceirosUi, TransferenciasUi};
use dominio::relatorios::Painel;
use rust_decimal::Decimal;
use slint::{ComponentHandle, SharedString};

/// `CartaoPainel.tipo` (ordem dos cartoes na tela).
const ABAIXO_MINIMO: i32 = 0;
const VENCENDO: i32 = 1;
const TRANSFERENCIAS: i32 = 2;
const DOCUMENTOS: i32 = 3;
const CLASSE_C: i32 = 4;

pub(crate) fn conectar(s: &Shell, janela: &AppWindow) {
    let g = janela.global::<PainelUi>();
    g.on_abrir(s.com(abrir));
    let recarregar = s.com(|s, j, ()| carregar(s, j));
    g.on_recarregar(move || recarregar(()));
}

/// Cartoes visiveis (`None` = sem permissao: some); `navega` se a tela relacionada esta no menu.
fn cartoes(p: &Painel, menu: &[Tela]) -> Vec<CartaoPainel> {
    [
        (ABAIXO_MINIMO, p.abaixo_minimo, Tela::Estoque),
        (VENCENDO, p.vencendo_30_dias, Tela::Estoque),
        (
            TRANSFERENCIAS,
            p.transferencias_pendentes,
            Tela::Transferencias,
        ),
        (DOCUMENTOS, p.documentos_vencendo, Tela::Parceiros),
        (CLASSE_C, p.fornecedores_classe_c, Tela::Parceiros),
    ]
    .into_iter()
    .filter_map(|(tipo, valor, tela)| {
        let valor = valor?;
        Some(CartaoPainel {
            tipo,
            valor: decimal_para_texto(Decimal::from(valor), 0).into(),
            destaque: valor > 0,
            navega: menu.contains(&tela),
        })
    })
    .collect()
}

/// Carrega o painel da filial ativa. Limpa antes: numeros de outra filial nunca aparecem.
pub(crate) fn carregar(s: &Shell, j: &AppWindow) {
    let g = j.global::<PainelUi>();
    g.set_cartoes(modelo(Vec::new()));
    g.set_erro(SharedString::new());
    let (cliente, seq, menu) = {
        let mut e = s.estado.borrow_mut();
        let Some(menu) = e.sessao.as_ref().map(itens_menu) else {
            return;
        };
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.seq_painel += 1;
        (cliente, e.seq_painel, menu)
    };
    g.set_carregando(true);
    // O erro fica no proprio painel (discreto), nao no aviso da janela.
    s.carregar(async move { Ok(cliente.painel().await) }, move |s, j, r| {
        if s.estado.borrow().seq_painel != seq {
            return; // outra filial ou recarga depois desta
        }
        let g = j.global::<PainelUi>();
        g.set_carregando(false);
        match r {
            Ok(p) => g.set_cartoes(modelo(cartoes(&p, &menu))),
            Err(e) => {
                let (chave, _, efeito) = tratar_erro(&e);
                if efeito == Efeito::EncerrarSessao {
                    s.aviso_de_erro(j, &e);
                } else {
                    g.set_erro(chave.into());
                }
            }
        }
    });
}

/// Abre a tela do cartao com o filtro correspondente (pela navegacao normal do menu).
fn abrir(_: &Shell, j: &AppWindow, tipo: i32) {
    let tela = match tipo {
        ABAIXO_MINIMO | VENCENDO => {
            let g = j.global::<EstoqueUi>();
            g.set_aba(0);
            g.set_busca(SharedString::new());
            // shortcut: o Estoque nao tem visao de lotes por validade; "vencendo" abre os
            // saldos sem filtro. Filtrar quando a tela ganhar a lista de lotes.
            g.set_so_abaixo(tipo == ABAIXO_MINIMO);
            crate::Tela::Estoque
        }
        TRANSFERENCIAS => {
            let g = j.global::<TransferenciasUi>();
            g.set_aba(1); // recebidas
            g.set_situacao(1); // em transito
            crate::Tela::Transferencias
        }
        _ => {
            // shortcut: Parceiros nao filtra por documento vencendo nem por classe; abre so os
            // fornecedores (a classe aparece na lista).
            let g = j.global::<ParceirosUi>();
            g.set_busca(SharedString::new());
            g.set_papel(1); // fornecedores
            g.set_filtro_situacao(0);
            crate::Tela::Parceiros
        }
    };
    j.invoke_navegar(tela);
}

/// Fim de sessao.
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<PainelUi>();
    g.set_cartoes(modelo(Vec::new()));
    g.set_carregando(false);
    g.set_erro(SharedString::new());
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn cartoes_sem_permissao_somem_e_maior_que_zero_destaca() {
        let p = Painel {
            abaixo_minimo: Some(1234),
            vencendo_30_dias: Some(0),
            transferencias_pendentes: Some(2),
            documentos_vencendo: None,
            fornecedores_classe_c: None,
        };
        let c = cartoes(&p, &[Tela::Inicio, Tela::Estoque]);
        let v: Vec<_> = c
            .iter()
            .map(|c| (c.tipo, c.valor.as_str(), c.destaque, c.navega))
            .collect();
        assert_eq!(
            v,
            [
                (ABAIXO_MINIMO, "1.234", true, true),
                (VENCENDO, "0", false, true),
                (TRANSFERENCIAS, "2", true, false),
            ]
        );
    }
}
