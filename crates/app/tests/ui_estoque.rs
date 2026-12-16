//! Tela Estoque contra a API real em processo: ajustes com e sem rastreio e linha do tempo
//! (um `#[test]` por binario; saldo insuficiente fica em `ui_estoque_insuficiente.rs`).
mod comum;

use app::{AppWindow, EstoqueUi, LinhaSaldo, Tela, cliente::Cliente, config::Config, telas::shell};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use dominio::{
    auth::PedidoLogin,
    estoque::{AjusteEntrada, LoteEntrada},
};
use rust_decimal_macros::dec;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-segura-123";

fn ocioso(j: &AppWindow) {
    esperar(j, |j| {
        let e = j.global::<EstoqueUi>();
        !j.get_ocupado() && !j.get_carregando() && !e.get_ajuste_carregando()
    });
}

fn saldos(j: &AppWindow) -> Vec<LinhaSaldo> {
    j.global::<EstoqueUi>().get_linhas().iter().collect()
}

fn selecionar(j: &AppWindow, codigo: &str) {
    let i = saldos(j).iter().position(|l| l.codigo == codigo).unwrap();
    j.global::<EstoqueUi>()
        .set_selecionada(i32::try_from(i).unwrap());
}

fn quantidade(j: &AppWindow, codigo: &str) -> String {
    saldos(j)
        .into_iter()
        .find(|l| l.codigo == codigo)
        .unwrap()
        .quantidade
        .into()
}

async fn produto(pool: &PgPool, emp: Uuid, codigo: &str, unidade: &str, rastreio: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, $2, 'Produto ' || $2, $3, $4) RETURNING id",
    )
    .bind(emp)
    .bind(codigo)
    .bind(unidade)
    .bind(rastreio)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn entrada(produto_id: Uuid, q: rust_decimal::Decimal) -> AjusteEntrada {
    AjusteEntrada {
        produto_id,
        quantidade: q,
        custo_unitario: Some(dec!(2.5)),
        lote_id: None,
        lote: None,
        series: Vec::new(),
        justificativa: "Saldo inicial".into(),
    }
}

#[sqlx::test(migrations = "../api/migrations")]
async fn ajuste_atualiza_saldo(pool: PgPool) {
    let (emp, filial) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(
        &pool,
        emp,
        "est@x.com",
        SENHA,
        &["produto.ver", "estoque.ajustar"],
        Some(filial),
    )
    .await;
    let simples = produto(&pool, emp, "P-1", "UN", "nenhum").await;
    let lote = produto(&pool, emp, "L-1", "KG", "lote").await;
    let serie = produto(&pool, emp, "S-1", "UN", "serie").await;
    produto(&pool, emp, "N-1", "UN", "nenhum").await;
    let url = subir_api(pool).await;

    // Saldos iniciais pela API: P-1 10 UN; L-1 com dois lotes (B vence primeiro); S-1 2 series.
    let anonimo = Cliente::novo(&url);
    let token = anonimo
        .login(&PedidoLogin {
            cnpj: comum::CNPJ.into(),
            email: "est@x.com".into(),
            senha: SENHA.into(),
        })
        .await
        .unwrap()
        .token;
    let api = anonimo.com_token(token).com_filial(Some(filial));
    api.ajustar(&entrada(simples, dec!(10))).await.unwrap();
    for (codigo, validade, q) in [("A", "2027-03-01", dec!(2.5)), ("B", "2027-01-10", dec!(1))] {
        api.ajustar(&AjusteEntrada {
            lote: Some(LoteEntrada {
                codigo: codigo.into(),
                validade: Some(validade.parse().unwrap()),
            }),
            ..entrada(lote, q)
        })
        .await
        .unwrap();
    }
    api.ajustar(&AjusteEntrada {
        series: vec!["SN-1".into(), "SN-2".into()],
        ..entrada(serie, dec!(2))
    })
    .await
    .unwrap();

    let api_lotes = api.clone();
    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        i_slint_backend_testing::init_integration_test_with_system_time();
        let j = comum::nova_janela();
        shell::conectar(
            &j,
            rt.handle().clone(),
            Some(Config {
                url_api: url,
                ..Config::default()
            }),
            dir.path().join("c.json"),
        );
        let e = j.global::<EstoqueUi>();
        j.invoke_entrar(comum::CNPJ.into(), "est@x.com".into(), SENHA.into());
        ocioso(&j);
        j.invoke_navegar(Tela::Estoque);
        ocioso(&j);
        assert!(!e.get_sem_filial());
        assert!(e.get_pode_ajustar());
        assert_eq!(saldos(&j).len(), 3);
        assert_eq!(quantidade(&j, "P-1"), "10");
        assert_eq!(quantidade(&j, "L-1"), "3,5");
        // 10 * 2,50 + 3,5 * 2,50 + 2 * 2,50
        assert_eq!(e.get_total(), "R$ 38,75");

        // Entrada simples: 5 UN.
        selecionar(&j, "P-1");
        e.invoke_abrir_ajuste();
        ocioso(&j);
        assert!(e.get_ajuste_aberto());
        assert_eq!(e.get_ajuste_rastreio(), 0);
        e.set_ajuste_entrada(true);
        e.set_ajuste_quantidade("5".into());
        e.set_ajuste_justificativa("Contagem".into());
        e.invoke_ajustar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "AJUSTE_SALVO");
        assert!(!e.get_ajuste_aberto());
        assert_eq!(quantidade(&j, "P-1"), "15");

        // Saida de lote: o primeiro FEFO (B) vem pre-selecionado.
        selecionar(&j, "L-1");
        e.invoke_abrir_ajuste();
        ocioso(&j);
        assert_eq!(e.get_ajuste_rastreio(), 1);
        let opcoes: Vec<String> = e.get_ajuste_opcoes_lote().iter().map(Into::into).collect();
        assert_eq!(opcoes.len(), 2);
        assert!(opcoes[0].starts_with("B · 10/01/2027"), "{opcoes:?}");
        assert_eq!(e.get_ajuste_lote(), 0);
        e.set_ajuste_entrada(false);
        e.set_ajuste_quantidade("0,5".into());
        e.set_ajuste_justificativa("Avaria".into());
        e.invoke_ajustar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "AJUSTE_SALVO");
        assert_eq!(quantidade(&j, "L-1"), "3");
        let restantes = rt.block_on(api_lotes.lotes(lote)).unwrap();
        let b = restantes.iter().find(|l| l.codigo == "B").unwrap();
        assert_eq!(b.quantidade, dec!(0.5));

        // Saida de serie: marca SN-2; a quantidade e o numero de series.
        selecionar(&j, "S-1");
        e.invoke_abrir_ajuste();
        ocioso(&j);
        assert_eq!(e.get_ajuste_rastreio(), 2);
        assert_eq!(e.get_ajuste_series().row_count(), 2);
        e.set_ajuste_entrada(false);
        e.set_ajuste_justificativa("Extravio".into());
        e.invoke_ajustar();
        assert_eq!(
            j.global::<app::ErroCampo>().get_campo(),
            "series",
            "nenhuma serie marcada"
        );
        e.invoke_marcar_serie(1, true);
        e.invoke_ajustar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "AJUSTE_SALVO");
        assert_eq!(quantidade(&j, "S-1"), "1");

        // Entrada de serie repetida e barrada no app.
        selecionar(&j, "S-1");
        e.invoke_abrir_ajuste();
        ocioso(&j);
        e.set_ajuste_entrada(true);
        e.set_ajuste_series_texto("SN-9, SN-8\nSN-9".into());
        e.set_ajuste_justificativa("Achado".into());
        e.invoke_ajustar();
        assert!(!j.get_ocupado());
        let erro = j.global::<app::ErroCampo>();
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("series", "SERIE_REPETIDA")
        );
        e.set_ajuste_aberto(false);

        // Linha do tempo de S-1, mais recente primeiro: saida de SN-2 e entrada das duas
        // series; filtro por SN-1.
        selecionar(&j, "S-1");
        e.invoke_abrir_tempo();
        ocioso(&j);
        assert!(e.get_tempo_aberto());
        let movs: Vec<_> = e.get_movimentos().iter().collect();
        assert_eq!(movs.len(), 2);
        assert_eq!(movs[1].tipo, "ajuste");
        assert_eq!(
            (movs[1].quantidade.as_str(), movs[1].positiva),
            ("+2", true)
        );
        assert_eq!(
            (movs[0].quantidade.as_str(), movs[0].positiva),
            ("-1", false)
        );
        assert_eq!(movs[0].series, "SN-2");
        assert_eq!(movs[0].justificativa, "Extravio");
        assert_eq!(movs[0].usuario, "est@x.com");
        assert_eq!(movs[1].valor, "R$ 5,00");
        e.set_tempo_serie("SN-1".into());
        e.invoke_filtrar_tempo();
        ocioso(&j);
        assert_eq!(e.get_movimentos().row_count(), 1);
        e.set_tempo_aberto(false);

        // Produto novo, sem saldo nem minimo: so aparece buscando; a entrada pede o custo.
        assert!(saldos(&j).iter().all(|l| l.codigo != "N-1"));
        e.set_busca("N-1".into());
        e.invoke_buscar();
        ocioso(&j);
        assert_eq!(saldos(&j).len(), 1);
        assert_eq!(quantidade(&j, "N-1"), "0");
        selecionar(&j, "N-1");
        e.invoke_abrir_ajuste();
        ocioso(&j);
        assert!(
            e.get_ajuste_pede_custo(),
            "sem custo medio: campo de custo visivel"
        );
        e.set_ajuste_entrada(true);
        e.set_ajuste_quantidade("7".into());
        e.set_ajuste_justificativa("Saldo inicial".into());
        e.invoke_ajustar();
        ocioso(&j);
        let erro = j.global::<app::ErroCampo>();
        assert_eq!(erro.get_campo(), "custo_unitario");
        assert!(e.get_ajuste_aberto());
        e.set_ajuste_custo("4,50".into());
        e.invoke_ajustar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "AJUSTE_SALVO");
        assert_eq!(quantidade(&j, "N-1"), "7");
        assert_eq!(saldos(&j)[0].valor, "R$ 31,50");
    })
    .await
    .unwrap();
}
