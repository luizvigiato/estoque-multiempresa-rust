//! Tela Notas contra a API real em processo: entrada com lote e serie, saida com lote FEFO e
//! series marcadas, detalhe e estorno, filtro por tipo (um `#[test]` por binario; erros de
//! item e paginacao ficam em `ui_notas_erro.rs`).
mod comum;

use app::{AppWindow, ItemNotaUi, ItensUi, NotasUi, Tela, config::Config, telas::shell};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-segura-123";
const CHAVE: &str = "35200714200166000187550010000000071000000077";

fn ocioso(j: &AppWindow) {
    esperar(j, |j| {
        let n = j.global::<NotasUi>();
        !j.get_ocupado() && !j.get_carregando() && !n.get_detalhe_carregando()
    });
}

fn itens(j: &AppWindow) -> Vec<ItemNotaUi> {
    j.global::<ItensUi>().get_itens().iter().collect()
}

/// Busca o produto pelo codigo e adiciona a nota.
fn adicionar(j: &AppWindow, codigo: &str) {
    let it = j.global::<ItensUi>();
    it.set_busca_produto(codigo.into());
    it.invoke_buscar_produto();
    ocioso(j);
    let opcoes: Vec<String> = it.get_opcoes_produto().iter().map(Into::into).collect();
    assert_eq!(opcoes.len(), 1, "{opcoes:?}");
    assert!(opcoes[0].starts_with(codigo), "{opcoes:?}");
    it.set_produto(0);
    let antes = itens(j).len();
    it.invoke_adicionar_item();
    ocioso(j);
    assert_eq!(itens(j).len(), antes + 1);
}

/// Digita no unico campo com este rotulo.
fn campo(j: &AppWindow, rotulo: &str, texto: &str) {
    let campos: Vec<_> = ElementHandle::find_by_accessible_label(j, rotulo)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::TextInput))
        .collect();
    assert_eq!(campos.len(), 1, "{rotulo}");
    campos[0].set_accessible_value(texto);
}

/// Edita a linha `i` como a UI faria e avisa a tela.
fn editar(j: &AppWindow, i: usize, f: impl FnOnce(&mut ItemNotaUi)) {
    let it = j.global::<ItensUi>();
    let modelo = it.get_itens();
    let mut item = modelo.row_data(i).unwrap();
    f(&mut item);
    modelo.set_row_data(i, item);
    it.invoke_item_editado();
}

async fn produto(pool: &PgPool, emp: Uuid, codigo: &str, unidade: &str, rastreio: &str) {
    sqlx::query(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, $2, 'Produto ' || $2, $3, $4)",
    )
    .bind(emp)
    .bind(codigo)
    .bind(unidade)
    .bind(rastreio)
    .execute(pool)
    .await
    .unwrap();
}

async fn parceiro(pool: &PgPool, emp: Uuid, nome: &str, documento: &str, papel: &str) {
    sqlx::query(&format!(
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, {papel}, \
                               situacao_fornecedor) \
         VALUES ($1, $2, 'cnpj', $3, true, CASE '{papel}' WHEN 'fornecedor' THEN 'ativo' END)"
    ))
    .bind(emp)
    .bind(documento)
    .bind(nome)
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../api/migrations")]
async fn registra_entrada_e_saida(pool: PgPool) {
    let (emp, filial) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(
        &pool,
        emp,
        "est@x.com",
        SENHA,
        &[
            "produto.ver",
            "fornecedor.ver",
            "estoque.entrada",
            "estoque.saida",
            "estoque.ajustar",
        ],
        Some(filial),
    )
    .await;
    produto(&pool, emp, "P-1", "UN", "nenhum").await;
    produto(&pool, emp, "L-1", "KG", "lote").await;
    produto(&pool, emp, "S-1", "UN", "serie").await;
    parceiro(&pool, emp, "Fornecedor A", "11444777000161", "fornecedor").await;
    parceiro(&pool, emp, "Cliente B", "45723174000110", "cliente").await;
    let url = subir_api(pool).await;

    tokio::task::spawn_blocking(move || {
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
                url_api: url,
                ..Config::default()
            }),
            dir.path().join("c.json"),
        );
        let n = j.global::<NotasUi>();
        let it = j.global::<ItensUi>();
        j.invoke_entrar(comum::CNPJ.into(), "est@x.com".into(), SENHA.into());
        ocioso(&j);
        j.invoke_navegar(Tela::Notas);
        ocioso(&j);
        assert!(!n.get_sem_filial());
        assert!(n.get_pode_entrada() && n.get_pode_saida() && n.get_pode_estornar());
        assert_eq!(n.get_linhas().row_count(), 0);

        // Entrada: so fornecedores no combo; emissao de hoje; chave com espacos.
        n.invoke_nova(true);
        ocioso(&j);
        assert!(n.get_editando() && n.get_editor_entrada());
        let parceiros: Vec<String> = n.get_opcoes_parceiro().iter().map(Into::into).collect();
        assert_eq!(parceiros.len(), 1);
        assert!(parceiros[0].starts_with("Fornecedor A"), "{parceiros:?}");
        assert_eq!(
            n.get_emissao(),
            chrono::Local::now().format("%d/%m/%Y").to_string()
        );
        n.set_parceiro(0);
        n.set_numero("100".into());
        n.set_serie("1".into());
        n.set_chave("3520 0714 2001 6600 0187 5500 1000 0000 0710 0000 0077".into());
        n.invoke_formatar_chave();
        assert_eq!(
            n.get_chave(),
            "3520 0714 2001 6600 0187 5500 1000 0000 0710 0000 0077"
        );

        adicionar(&j, "P-1");
        editar(&j, 0, |i| {
            i.quantidade = "10".into();
            i.valor = "2,50".into();
        });
        adicionar(&j, "L-1");
        assert_eq!(itens(&j)[1].rastreio, 1);
        editar(&j, 1, |i| {
            i.quantidade = "2,5".into();
            i.valor = "4".into();
            i.lote_codigo = "A".into();
            i.validade = "01/03/2027".into();
        });
        adicionar(&j, "S-1");
        assert_eq!(itens(&j)[2].rastreio, 2);
        editar(&j, 2, |i| {
            i.series_texto = "SN-1, SN-2".into();
            i.valor = "100".into();
        });
        // Com serie, a quantidade e o numero de series.
        assert_eq!(itens(&j)[2].quantidade, "2");
        // 10 * 2,50 + 2,5 * 4 + 2 * 100
        assert_eq!(it.get_total(), "R$ 235,00");
        n.invoke_registrar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "NOTA_REGISTRADA");
        assert!(!n.get_editando());
        let linhas: Vec<_> = n.get_linhas().iter().collect();
        assert_eq!(linhas.len(), 1);
        assert!(linhas[0].entrada);
        assert_eq!(linhas[0].numero, "100 / 1");
        assert_eq!(linhas[0].total, "R$ 235,00");

        // Saida: so clientes; lote A pre-selecionado; marca SN-2.
        n.invoke_nova(false);
        ocioso(&j);
        assert!(!n.get_editor_entrada());
        let parceiros: Vec<String> = n.get_opcoes_parceiro().iter().map(Into::into).collect();
        assert_eq!(parceiros.len(), 1);
        assert!(parceiros[0].starts_with("Cliente B"), "{parceiros:?}");
        n.set_parceiro(0);
        n.set_numero("7".into());
        n.set_serie("2".into());
        // Pela UI: os campos da linha gravam no modelo e o total acompanha.
        adicionar(&j, "P-1");
        campo(&j, "Qtd. (UN)", "3");
        campo(&j, "Valor unit. (R$)", "5");
        assert_eq!(itens(&j)[0].quantidade, "3");
        assert_eq!(it.get_total(), "R$ 15,00");
        adicionar(&j, "L-1");
        let lote = itens(&j)[1].clone();
        assert_eq!(lote.opcoes_lote.row_count(), 1);
        assert_eq!(lote.lote, 0);
        editar(&j, 1, |i| {
            i.quantidade = "1".into();
            i.valor = "8".into();
        });
        adicionar(&j, "S-1");
        let series: Vec<String> = itens(&j)[2]
            .series
            .iter()
            .map(|s| s.numero.into())
            .collect();
        assert_eq!(series, ["SN-1", "SN-2"]);
        let sn2: Vec<_> = ElementHandle::find_by_accessible_label(&j, "SN-2")
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Checkbox))
            .collect();
        assert_eq!(sn2.len(), 1);
        sn2[0].invoke_accessible_default_action();
        assert!(itens(&j)[2].series.row_data(1).unwrap().marcada);
        assert_eq!(itens(&j)[2].quantidade, "1");
        editar(&j, 2, |i| i.valor = "150".into());
        assert_eq!(it.get_total(), "R$ 173,00");
        n.invoke_registrar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "NOTA_REGISTRADA");
        let linhas: Vec<_> = n.get_linhas().iter().collect();
        assert_eq!(linhas.len(), 2);
        assert!(!linhas[0].entrada, "mais recente primeiro");

        // Detalhe da saida e estorno.
        n.set_selecionada(0);
        n.invoke_abrir_detalhe();
        ocioso(&j);
        assert!(n.get_detalhe_aberto());
        let d = n.get_detalhe();
        assert_eq!(d.numero, "7 / 2");
        assert_eq!(d.parceiro, "Cliente B");
        assert_eq!(d.total, "R$ 173,00");
        assert!(!d.estornada);
        let itens_detalhe: Vec<_> = n.get_detalhe_itens().iter().collect();
        assert_eq!(itens_detalhe.len(), 3);
        assert!(itens_detalhe.iter().any(|i| i.series == "SN-2"));
        assert!(itens_detalhe.iter().any(|i| i.lote.starts_with('A')));
        n.set_estorno_aberto(true);
        n.invoke_estornar();
        assert_eq!(
            j.global::<app::ErroCampo>().get_campo(),
            "justificativa",
            "justificativa obrigatoria"
        );
        n.set_justificativa("Nota lancada em duplicidade".into());
        n.invoke_estornar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "NOTA_ESTORNADA");
        assert!(!n.get_estorno_aberto());
        assert!(n.get_detalhe().estornada);
        ocioso(&j);
        assert!(n.get_linhas().row_data(0).unwrap().estornada);
        n.set_detalhe_aberto(false);

        // Detalhe da entrada mostra a chave em blocos de 4.
        n.set_selecionada(1);
        n.invoke_abrir_detalhe();
        ocioso(&j);
        assert_eq!(
            n.get_detalhe().chave,
            "3520 0714 2001 6600 0187 5500 1000 0000 0710 0000 0077"
        );
        assert_eq!(CHAVE.len(), 44);
        n.set_detalhe_aberto(false);

        // Filtro por tipo.
        n.set_tipo(1);
        n.invoke_filtrar();
        ocioso(&j);
        assert_eq!(n.get_linhas().row_count(), 1);
        assert!(n.get_linhas().row_data(0).unwrap().entrada);
    })
    .await
    .unwrap();
}
