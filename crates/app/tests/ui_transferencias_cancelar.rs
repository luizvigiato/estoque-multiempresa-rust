//! Transferencias: rascunho pede confirmacao antes de ser descartado, "Adicionar" em duplo
//! clique nao duplica a linha e cancelar na origem devolve o saldo (um `#[test]` por binario).
mod comum;

use app::{ItensUi, Tela, TransferenciasUi, config::Config, telas::shell};
use comum::transferencias::{EMAIL, SENHA, cenario, nova_com_p1, ocioso, saldo, selecionar_filial};
use rust_decimal_macros::dec;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

#[sqlx::test(migrations = "../api/migrations")]
async fn cancelar_volta_saldo(pool: PgPool) {
    let c = cenario(pool).await;
    let (url, matriz) = (c.url.clone(), c.matriz);

    let (url, enviada) = tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        i_slint_backend_testing::init_integration_test_with_system_time();
        let j = comum::nova_janela();
        shell::conectar(
            &j,
            rt.handle().clone(),
            Some(Config {
                url_api: url.clone(),
                ..Config::default()
            }),
            dir.path().join("c.json"),
        );
        let t = j.global::<TransferenciasUi>();
        let it = j.global::<ItensUi>();
        j.invoke_entrar(comum::CNPJ.into(), EMAIL.into(), SENHA.into());
        ocioso(&j);
        selecionar_filial(&j, "Matriz");
        j.invoke_navegar(Tela::Transferencias);
        ocioso(&j);

        // Duplo clique em "Adicionar": uma linha so.
        nova_com_p1(&j);
        it.invoke_adicionar_item();
        it.invoke_adicionar_item();
        ocioso(&j);
        assert_eq!(it.get_itens().row_count(), 2);

        // Rascunho com itens: Cancelar e sair da tela pedem confirmacao.
        it.invoke_cancelar();
        assert!(j.get_confirmar_descarte());
        j.set_confirmar_descarte(false);
        assert!(t.get_editando());
        j.invoke_navegar(Tela::Estoque);
        assert!(j.get_confirmar_descarte());
        assert_eq!(j.get_tela_atual(), Tela::Transferencias);
        j.set_confirmar_descarte(false);
        // Trocar de filial tambem: o seletor volta para a filial ativa.
        let matriz_indice = j.get_filial_indice();
        selecionar_filial(&j, "Loja Norte");
        assert!(j.get_confirmar_descarte());
        assert_eq!(j.get_filial_indice(), matriz_indice);
        j.set_confirmar_descarte(false);
        // Sair da sessao tambem pede confirmacao.
        j.invoke_sair();
        assert!(j.get_confirmar_descarte());
        assert_eq!(j.get_tela_atual(), Tela::Transferencias);
        j.set_confirmar_descarte(false);
        // Confirmado: descarta e navega.
        j.invoke_navegar(Tela::Estoque);
        j.invoke_descartar_rascunho();
        ocioso(&j);
        assert!(!j.get_confirmar_descarte());
        assert_eq!(j.get_tela_atual(), Tela::Estoque);
        j.invoke_navegar(Tela::Transferencias);
        ocioso(&j);
        assert!(!t.get_editando());

        // Sem itens, Cancelar fecha direto.
        t.invoke_nova();
        ocioso(&j);
        it.invoke_cancelar();
        assert!(!j.get_confirmar_descarte());
        assert!(!t.get_editando());

        nova_com_p1(&j);
        t.invoke_enviar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "TRANSFERENCIA_ENVIADA");
        let enviada = rt.block_on(saldo(&url, matriz, "P-1"));

        // Cancelar na origem com confirmacao.
        t.set_selecionada(0);
        t.invoke_abrir_detalhe();
        assert!(t.get_pode_cancelar());
        t.set_cancelamento_aberto(true);
        t.invoke_cancelar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "TRANSFERENCIA_CANCELADA");
        assert!(!t.get_cancelamento_aberto());
        assert_eq!(t.get_detalhe().situacao, 2);
        assert!(!t.get_pode_cancelar());
        assert_eq!(t.get_linhas().row_data(0).unwrap().situacao, 2);
        (url, enviada)
    })
    .await
    .unwrap();

    assert_eq!(enviada, dec!(6), "saiu da origem ao enviar");
    assert_eq!(
        saldo(&url, matriz, "P-1").await,
        dec!(10),
        "voltou ao cancelar"
    );
}
