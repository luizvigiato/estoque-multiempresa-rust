//! Tela Transferencias contra a API real em processo: envio da Matriz com lote e series,
//! troca da filial do cabecalho e recebimento parcial com justificativa na Loja Norte
//! (um `#[test]` por binario; cancelamento e rascunho em `ui_transferencias_cancelar.rs`).
mod comum;

use app::{ErroCampo, ItensUi, Tela, TransferenciasUi, config::Config, telas::shell};
use comum::transferencias::{
    EMAIL, SENHA, adicionar, cenario, editar, nova_com_p1, ocioso, saldo, selecionar_filial,
};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use rust_decimal_macros::dec;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

#[sqlx::test(migrations = "../api/migrations")]
async fn envia_e_recebe_em_outra_filial(pool: PgPool) {
    let c = cenario(pool).await;
    let url = c.url.clone();

    let (url, matriz, norte) = tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        i_slint_backend_testing::init_integration_test_with_system_time();
        let j = comum::nova_janela();
        // A busca por elementos ignora o que esta fora da area visivel: janela alta.
        j.window().set_size(slint::LogicalSize::new(1200.0, 2400.0));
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
        let erro = j.global::<ErroCampo>();
        j.invoke_entrar(comum::CNPJ.into(), EMAIL.into(), SENHA.into());
        ocioso(&j);
        selecionar_filial(&j, "Matriz");
        j.invoke_navegar(Tela::Transferencias);
        ocioso(&j);
        assert!(!t.get_sem_filial());
        assert!(t.get_pode_transferir());
        assert_eq!(t.get_linhas().row_count(), 0);

        // Nova: destino obrigatorio; P-1, L-1 (lote FEFO) e S-1 (series marcadas).
        nova_com_p1(&j);
        assert!(
            !j.global::<ItensUi>().get_com_valor(),
            "transferencia sem valor"
        );
        t.set_destino(-1);
        t.invoke_enviar();
        assert_eq!(erro.get_campo(), "destino_id");
        t.set_destino(0);
        adicionar(&j, "L-1");
        editar(&j, 1, |i| i.quantidade = "2".into());
        adicionar(&j, "S-1");
        for numero in ["SN-1", "SN-2"] {
            let caixas: Vec<_> = ElementHandle::find_by_accessible_label(&j, numero)
                .filter(|e| e.accessible_role() == Some(AccessibleRole::Checkbox))
                .collect();
            assert_eq!(caixas.len(), 1, "{numero}");
            caixas[0].invoke_accessible_default_action();
        }
        t.invoke_enviar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "TRANSFERENCIA_ENVIADA");
        assert!(!t.get_editando());
        let linhas: Vec<_> = t.get_linhas().iter().collect();
        assert_eq!(linhas.len(), 1);
        assert_eq!(
            (linhas[0].filial.as_str(), linhas[0].situacao),
            ("Loja Norte", 0)
        );
        assert!(
            linhas[0].itens.contains("Produto P-1 (4)"),
            "{}",
            linhas[0].itens
        );

        // Na origem: cancela, nao recebe.
        t.set_selecionada(0);
        t.invoke_abrir_detalhe();
        assert!(t.get_detalhe_aberto());
        assert!(t.get_pode_cancelar() && !t.get_pode_receber());
        assert_eq!(t.get_detalhe_itens().row_count(), 3);
        t.set_detalhe_aberto(false);

        // Troca a filial do cabecalho: na Loja Norte a transferencia e recebida.
        selecionar_filial(&j, "Loja Norte");
        assert_eq!(j.get_tela_atual(), Tela::Transferencias);
        assert_eq!(
            t.get_linhas().row_count(),
            0,
            "nada enviado pela Loja Norte"
        );
        t.set_aba(1);
        t.invoke_filtrar();
        ocioso(&j);
        let linhas: Vec<_> = t.get_linhas().iter().collect();
        assert_eq!(linhas.len(), 1);
        assert_eq!(linhas[0].filial, "Matriz");
        // Filtro de situacao: nada recebido ainda.
        t.set_situacao(2);
        t.invoke_filtrar();
        ocioso(&j);
        assert_eq!(t.get_linhas().row_count(), 0);
        t.set_situacao(1);
        t.invoke_filtrar();
        ocioso(&j);
        assert_eq!(t.get_linhas().row_count(), 1);

        t.set_selecionada(0);
        t.invoke_abrir_detalhe();
        assert!(t.get_pode_receber() && !t.get_pode_cancelar());
        t.invoke_abrir_recebimento();
        ocioso(&j);
        assert!(t.get_recebimento_aberto());
        let itens: Vec<_> = t.get_recebimento_itens().iter().collect();
        assert_eq!(itens.len(), 3);
        // Pre-preenchido com o enviado; series todas marcadas.
        let p1 = itens
            .iter()
            .position(|i| i.produto.contains("P-1"))
            .unwrap();
        let s1 = itens.iter().position(|i| i.serie).unwrap();
        assert_eq!(itens[p1].recebida, "4");
        assert!(itens[s1].series.iter().all(|s| s.marcada));
        assert!(!t.get_com_falta());

        let receber = |i: usize, f: &dyn Fn(&mut app::ItemRecebimentoUi)| {
            let m = t.get_recebimento_itens();
            let mut item = m.row_data(i).unwrap();
            f(&mut item);
            m.set_row_data(i, item);
            t.invoke_recebimento_editado();
        };
        // Mais que o enviado: barrado no app.
        receber(p1, &|i| i.recebida = "5".into());
        t.invoke_receber();
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            (
                format!("itens[{p1}].quantidade_recebida").as_str(),
                "RECEBIDA_MAIOR"
            )
        );
        // Fracao em UN: barrada no app, na linha.
        receber(p1, &|i| i.recebida = "2,5".into());
        t.invoke_receber();
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            (
                format!("itens[{p1}].quantidade_recebida").as_str(),
                "QUANTIDADE_INTEIRA"
            )
        );
        // Falta 1 UN de P-1 (R$ 2) e SN-2 (R$ 100): justificativa obrigatoria.
        receber(p1, &|i| i.recebida = "3".into());
        receber(s1, &|i| {
            let s = i.series.row_data(1).unwrap();
            i.series.set_row_data(
                1,
                app::ItemSerie {
                    marcada: false,
                    ..s
                },
            );
        });
        assert!(t.get_com_falta());
        assert_eq!(t.get_perda(), "R$ 102,00");
        t.invoke_receber();
        assert_eq!(erro.get_campo(), "justificativa_perda");
        assert!(!j.get_ocupado());
        t.set_justificativa("Avaria no transporte".into());
        t.invoke_receber();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "TRANSFERENCIA_RECEBIDA");
        assert!(!t.get_recebimento_aberto());
        assert_eq!(t.get_detalhe().situacao, 1);
        assert!(!t.get_pode_receber());
        assert!(
            t.get_detalhe_itens().iter().any(|i| i.perda),
            "item com falta destacado"
        );
        // A lista (filtro "Em transito") ja nao tem a transferencia.
        assert_eq!(t.get_linhas().row_count(), 0);
        (url, c.matriz, c.norte)
    })
    .await
    .unwrap();

    assert_eq!(saldo(&url, matriz, "P-1").await, dec!(6));
    assert_eq!(saldo(&url, norte, "P-1").await, dec!(3));
    assert_eq!(saldo(&url, norte, "L-1").await, dec!(2));
    assert_eq!(saldo(&url, norte, "S-1").await, dec!(1));
}
