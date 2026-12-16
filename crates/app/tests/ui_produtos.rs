//! Telas Produtos e Parceiros contra a API real em processo (um `#[test]` por binario; o
//! caso do estoquista fica em `ui_produtos_estoquista.rs`).
mod comum;

use app::{
    AppWindow, ErroCampo, LinhaParceiro, LinhaProduto, ParceirosUi, ProdutosUi, Tela,
    cliente::Cliente, config::Config, telas::shell,
};
use comum::{
    adicionar_atribuicao, criar_empresa_teste, criar_usuario_teste, esperar, esperar_ms, subir_api,
};
use dominio::{
    auth::PedidoLogin,
    estoque::{ItemNotaEntrada, NotaEntrada, TipoNota},
    produtos::FiltroParceiros,
};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use rust_decimal_macros::dec;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

const SENHA: &str = "senha-segura-123";

fn iniciar(url: String, dir: &tempfile::TempDir, rt: &tokio::runtime::Runtime) -> AppWindow {
    i_slint_backend_testing::init_integration_test_with_system_time();
    let j = comum::nova_janela();
    let config = Config {
        url_api: url,
        ..Config::default()
    };
    shell::conectar(
        &j,
        rt.handle().clone(),
        Some(config),
        dir.path().join("c.json"),
    );
    j
}

fn ocioso(j: &AppWindow) {
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

fn entrar(j: &AppWindow, email: &str) {
    j.invoke_entrar(comum::CNPJ.into(), email.into(), SENHA.into());
    ocioso(j);
    assert_eq!(j.get_tela_atual(), Tela::Inicio, "login de {email}");
}

fn abrir(j: &AppWindow, tela: Tela) {
    j.invoke_navegar(tela);
    ocioso(j);
    assert_eq!(j.get_tela_atual(), tela);
}

fn produtos(j: &AppWindow) -> Vec<LinhaProduto> {
    j.global::<ProdutosUi>().get_linhas().iter().collect()
}

fn parceiros(j: &AppWindow) -> Vec<LinhaParceiro> {
    j.global::<ParceirosUi>().get_linhas().iter().collect()
}

fn botoes(j: &AppWindow, rotulo: &str) -> usize {
    ElementHandle::find_by_accessible_label(j, rotulo)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .count()
}

fn selecionar_filial(j: &AppWindow, indice: i32) {
    j.set_filial_indice(indice);
    j.invoke_selecionar_filial(indice);
    ocioso(j);
}

#[sqlx::test(migrations = "../api/migrations")]
async fn cria_produto_com_minimo_e_busca(pool: PgPool) {
    let (emp, filial) = criar_empresa_teste(&pool, "11222333000181").await;
    let adm = criar_usuario_teste(
        &pool,
        emp,
        "adm@x.com",
        SENHA,
        &[
            "produto.ver",
            "produto.editar",
            "fornecedor.ver",
            "fornecedor.editar",
            "estoque.entrada",
        ],
        None,
    )
    .await;
    // Atribuicao na matriz: a filial aparece no seletor.
    adicionar_atribuicao(&pool, emp, adm, &["produto.ver"], Some(filial)).await;
    let url = subir_api(pool).await;

    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let j = iniciar(url.clone(), &dir, &rt);
        let erro = j.global::<ErroCampo>();
        let pa = j.global::<ParceirosUi>();
        let pr = j.global::<ProdutosUi>();
        entrar(&j, "adm@x.com");

        // Parceiro: documento invalido barrado no app; nenhum papel => erro da API no campo.
        abrir(&j, Tela::Parceiros);
        assert!(pa.get_pode_editar());
        pa.invoke_novo();
        pa.set_nome("Ferragens Silva".into());
        pa.set_documento("11.444.777/0001-62".into());
        pa.invoke_salvar();
        assert!(!j.get_ocupado());
        assert_eq!(erro.get_campo(), "documento");
        pa.set_documento("11444777000161".into());
        pa.set_fornecedor(false);
        pa.set_cliente(false);
        pa.invoke_salvar();
        ocioso(&j);
        assert_eq!(erro.get_campo(), "fornecedor");
        pa.set_fornecedor(true);
        pa.invoke_salvar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "SALVO");
        assert!(!pa.get_dialogo_aberto());
        let l = parceiros(&j);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].documento, "11.444.777/0001-61");
        assert!(l[0].fornecedor && !l[0].cliente && l[0].ativo);
        // Filtro por papel: nenhum cliente.
        pa.set_papel(2);
        pa.invoke_buscar();
        ocioso(&j);
        assert_eq!(parceiros(&j).len(), 0);

        // Produtos com "Todas as filiais": cadastro sim, minimo nao.
        abrir(&j, Tela::Produtos);
        assert!(pr.get_pode_editar());
        assert!(!pr.get_pode_minimo());
        assert_eq!(botoes(&j, "Novo produto"), 1);
        selecionar_filial(&j, 1);
        assert!(pr.get_pode_minimo());

        pr.invoke_novo();
        ocioso(&j);
        assert!(pr.get_dialogo_aberto());
        // "Nenhum" e o fornecedor ativo.
        assert_eq!(pr.get_opcoes_fornecedores().row_count(), 2);
        pr.set_codigo("P-001".into());
        pr.set_descricao("Parafuso sextavado".into());
        pr.set_ean("7891000315508".into());
        pr.invoke_salvar();
        assert!(!j.get_ocupado(), "EAN invalido nao vai para a API");
        assert_eq!(erro.get_campo(), "ean");
        pr.set_ean("7891000315507".into());
        pr.set_minimo("2,5".into());
        pr.invoke_salvar();
        assert!(!j.get_ocupado(), "UN nao aceita minimo fracionado");
        assert_eq!(erro.get_campo(), "quantidade");
        pr.set_minimo("-1".into());
        pr.invoke_salvar();
        assert_eq!(erro.get_campo(), "quantidade");
        pr.set_minimo("5".into());
        pr.set_fornecedor(1);
        pr.invoke_salvar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "SALVO");
        assert!(!pr.get_dialogo_aberto());

        // Codigo repetido: CONFLITO no campo.
        pr.invoke_novo();
        ocioso(&j);
        pr.set_codigo("P-001".into());
        pr.set_descricao("Outro".into());
        pr.invoke_salvar();
        ocioso(&j);
        assert_eq!(erro.get_campo(), "codigo");
        assert_eq!(erro.get_chave(), "CONFLITO");
        pr.set_codigo("Q-002".into());
        pr.set_descricao("Arruela lisa".into());
        pr.set_unidade(3); // KG
        pr.invoke_salvar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "SALVO");
        assert_eq!(produtos(&j).len(), 2);

        // Busca ao parar de digitar (debounce) e no Enter.
        pr.set_busca("arru".into());
        pr.invoke_busca_editada();
        esperar_ms(&j, 150);
        assert_eq!(produtos(&j).len(), 2, "ainda dentro do debounce");
        esperar(&j, |j| {
            j.global::<ProdutosUi>().get_linhas().row_count() == 1 && !j.get_carregando()
        });
        assert_eq!(produtos(&j)[0].codigo, "Q-002");
        assert_eq!(produtos(&j)[0].sigla, "KG");
        pr.set_busca("parafuso".into());
        pr.invoke_buscar();
        ocioso(&j);
        let l = produtos(&j);
        assert_eq!(l.len(), 1);
        assert_eq!(
            (l[0].codigo.as_str(), l[0].ean.as_str()),
            ("P-001", "7891000315507")
        );

        // Edicao carrega o minimo da filial e o fornecedor principal.
        pr.invoke_editar(l[0].clone());
        ocioso(&j);
        assert_eq!(pr.get_minimo(), "5");
        assert_eq!(pr.get_fornecedor(), 1);
        assert!(!pr.get_ja_movimentado());

        // Produto movimentado: trocar o rastreio da CONFLITO e o campo trava.
        let pedido = PedidoLogin {
            cnpj: comum::CNPJ.into(),
            email: "adm@x.com".into(),
            senha: SENHA.into(),
        };
        rt.block_on(async {
            let c = Cliente::novo(&url);
            let c = c.com_token(c.login(&pedido).await.unwrap().token);
            let fornecedor = c
                .parceiros(&FiltroParceiros::default())
                .await
                .unwrap()
                .remove(0)
                .id;
            comum::homologar(&c, fornecedor).await;
            let produto = l[0].id.parse().unwrap();
            c.com_filial(Some(filial))
                .criar_nota(&NotaEntrada {
                    tipo: TipoNota::Entrada,
                    numero: "1".into(),
                    serie: "1".into(),
                    chave: None,
                    emissao: chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
                    parceiro_id: fornecedor,
                    observacao: None,
                    conferencia: Some(comum::conferencia()),
                    itens: vec![ItemNotaEntrada {
                        produto_id: produto,
                        quantidade: dec!(10),
                        valor_unitario: dec!(2.5),
                        lote: None,
                        lote_id: None,
                        series: vec![],
                    }],
                })
                .await
                .unwrap();
        });
        pr.set_rastreio(1);
        pr.invoke_salvar();
        ocioso(&j);
        assert_eq!(erro.get_campo(), "rastreio");
        assert_eq!(erro.get_chave(), "CONFLITO");
        esperar(&j, |j| j.global::<ProdutosUi>().get_ja_movimentado());
        assert_eq!(pr.get_rastreio(), 0, "volta ao rastreio gravado");
        // A unidade tambem trava: CONFLITO no campo e volta a gravada.
        pr.set_unidade(1);
        pr.invoke_salvar();
        ocioso(&j);
        assert_eq!(erro.get_campo(), "unidade");
        assert_eq!(erro.get_chave(), "CONFLITO");
        assert_eq!(pr.get_unidade(), 0, "volta a unidade gravada");
        // Sem o rastreio, o resto salva; minimo 0 remove.
        pr.set_descricao("Parafuso sextavado M8".into());
        pr.set_minimo("0".into());
        pr.invoke_salvar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "SALVO");
        pr.invoke_editar(produtos(&j)[0].clone());
        ocioso(&j);
        assert_eq!(pr.get_descricao(), "Parafuso sextavado M8");
        assert_eq!(pr.get_minimo(), "");
    })
    .await
    .unwrap();
}
