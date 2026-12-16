//! Painel do Inicio contra a API real em processo: cartoes com os numeros da filial ativa,
//! cartoes de fornecedor so com `fornecedor.ver`, troca de filial recarrega (sem mostrar
//! numeros da filial anterior) e cada cartao abre a tela relacionada ja filtrada.
mod comum;

use app::{
    CartaoPainel, EstoqueUi, PainelUi, ParceirosUi, Tela, TransferenciasUi, config::Config,
    telas::shell,
};
use comum::transferencias::{EMAIL, SENHA, api, cenario, ocioso, selecionar_filial};
use dominio::estoque::{ItemTransferenciaEntrada, TransferenciaEntrada};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use rust_decimal_macros::dec;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use uuid::Uuid;

/// `(tipo, valor, destaque)` dos cartoes na ordem da tela.
fn cartoes(j: &app::AppWindow) -> Vec<(i32, String, bool)> {
    j.global::<PainelUi>()
        .get_cartoes()
        .iter()
        .map(|c: CartaoPainel| (c.tipo, c.valor.to_string(), c.destaque))
        .collect()
}

/// Ativa o cartao pelo rotulo acessivel (como um leitor de tela ou o Enter faria).
fn abrir(j: &app::AppWindow, rotulo: &str) {
    let botoes: Vec<_> = ElementHandle::find_by_accessible_label(j, rotulo)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .collect();
    assert_eq!(botoes.len(), 1, "{rotulo}");
    botoes[0].invoke_accessible_default_action();
    ocioso(j);
}

#[sqlx::test(migrations = "../api/migrations")]
async fn painel_do_inicio(pool: PgPool) {
    let c = cenario(pool.clone()).await;
    let id = |codigo: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Uuid>("SELECT id FROM produto WHERE codigo = $1")
                .bind(codigo)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let (p1, l1) = (id("P-1").await, id("L-1").await);
    // Matriz: P-1 (10) e L-1 (5) abaixo do minimo; o lote A de L-1 vence em 10 dias.
    for (produto, minimo) in [(p1, 50), (l1, 100)] {
        sqlx::query(
            "INSERT INTO produto_minimo (empresa_id, filial_id, produto_id, quantidade) \
             SELECT empresa_id, $1, id, $3 FROM produto WHERE id = $2",
        )
        .bind(c.matriz)
        .bind(produto)
        .bind(minimo)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE lote SET validade = current_date + 10 WHERE codigo = 'A'")
        .execute(&pool)
        .await
        .unwrap();
    // Uma transferencia da Matriz para a Loja Norte, pendente de recebimento la.
    api(&c.url, c.matriz)
        .await
        .criar_transferencia(&TransferenciaEntrada {
            destino_id: c.norte,
            itens: vec![ItemTransferenciaEntrada {
                produto_id: p1,
                quantidade: dec!(1),
                lote_id: None,
                series: Vec::new(),
            }],
            observacao: None,
        })
        .await
        .unwrap();
    let url = c.url.clone();

    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        i_slint_backend_testing::init_integration_test_with_system_time();
        let j = comum::nova_janela();
        j.window().set_size(slint::LogicalSize::new(1200.0, 1600.0));
        shell::conectar(
            &j,
            rt.handle().clone(),
            Some(Config {
                url_api: url,
                ..Config::default()
            }),
            dir.path().join("c.json"),
        );
        let p = j.global::<PainelUi>();
        j.invoke_entrar(comum::CNPJ.into(), EMAIL.into(), SENHA.into());
        ocioso(&j);
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
        selecionar_filial(&j, "Matriz");
        assert!(!p.get_carregando());
        assert_eq!(p.get_erro(), "");
        // Valor > 0 em destaque; zero sem destaque (mas visivel).
        assert_eq!(
            cartoes(&j),
            [
                (0, "2".into(), true),
                (1, "1".into(), true),
                (2, "0".into(), false),
                (3, "0".into(), false),
                (4, "0".into(), false),
            ]
        );

        // Loja Norte: so produto.ver (sem cartoes de fornecedor). Ao trocar, os numeros da
        // Matriz somem na hora, antes da resposta.
        let norte = j
            .get_filiais()
            .iter()
            .position(|n| n == "Loja Norte")
            .unwrap();
        let norte = i32::try_from(norte).unwrap();
        j.set_filial_indice(norte);
        j.invoke_selecionar_filial(norte);
        assert!(p.get_carregando());
        assert_eq!(p.get_cartoes().row_count(), 0, "nada da Matriz");
        ocioso(&j);
        assert_eq!(
            cartoes(&j),
            [
                (0, "0".into(), false),
                (1, "0".into(), false),
                (2, "1".into(), true),
            ]
        );

        // Cartao -> tela filtrada: transferencias recebidas em transito.
        abrir(&j, "Transferências a receber: 1");
        assert_eq!(j.get_tela_atual(), Tela::Transferencias);
        let t = j.global::<TransferenciasUi>();
        assert_eq!((t.get_aba(), t.get_situacao()), (1, 1));
        assert_eq!(t.get_linhas().row_count(), 1);

        // Voltar ao Inicio recarrega; na Matriz, "abaixo do minimo" abre o Estoque filtrado.
        j.invoke_navegar(Tela::Inicio);
        ocioso(&j);
        assert_eq!(p.get_cartoes().row_count(), 3);
        selecionar_filial(&j, "Matriz");
        abrir(&j, "Produtos abaixo do mínimo: 2");
        assert_eq!(j.get_tela_atual(), Tela::Estoque);
        let e = j.global::<EstoqueUi>();
        assert!(e.get_so_abaixo());
        assert_eq!(e.get_linhas().row_count(), 2);

        // Fornecedores classe C -> Parceiros so com fornecedores.
        j.invoke_navegar(Tela::Inicio);
        ocioso(&j);
        abrir(&j, "Fornecedores classe C: 0");
        assert_eq!(j.get_tela_atual(), Tela::Parceiros);
        assert_eq!(j.global::<ParceirosUi>().get_papel(), 1);
    })
    .await
    .unwrap();
}
