//! Notas: erro de item (local e da API) destaca a linha, "Carregar mais" e botoes por
//! permissao (um `#[test]` por binario).
mod comum;

use app::telas::shell;
use app::{
    AppWindow, ErroCampo, ItemNotaUi, ItensUi, NotasUi, Tela, cliente::Cliente, config::Config,
};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use dominio::{
    auth::PedidoLogin,
    estoque::{ItemNotaEntrada, NotaEntrada, TipoNota},
};
use rust_decimal_macros::dec;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-segura-123";

fn ocioso(j: &AppWindow) {
    esperar(j, |j| {
        let n = j.global::<NotasUi>();
        !j.get_ocupado() && !j.get_carregando() && !n.get_detalhe_carregando()
    });
}

fn entrar(j: &AppWindow, email: &str) {
    j.invoke_entrar(comum::CNPJ.into(), email.into(), SENHA.into());
    ocioso(j);
    assert_eq!(j.get_tela_atual(), Tela::Inicio, "login de {email}");
    j.invoke_navegar(Tela::Notas);
    ocioso(j);
    assert_eq!(j.get_tela_atual(), Tela::Notas);
}

fn adicionar(j: &AppWindow, codigo: &str) {
    let it = j.global::<ItensUi>();
    it.set_busca_produto(codigo.into());
    it.invoke_buscar_produto();
    ocioso(j);
    it.set_produto(0);
    it.invoke_adicionar_item();
    ocioso(j);
}

fn editar(j: &AppWindow, i: usize, f: impl FnOnce(&mut ItemNotaUi)) {
    let it = j.global::<ItensUi>();
    let modelo = it.get_itens();
    let mut item = modelo.row_data(i).unwrap();
    f(&mut item);
    modelo.set_row_data(i, item);
    it.invoke_item_editado();
}

fn erro(j: &AppWindow) -> (String, String) {
    let e = j.global::<ErroCampo>();
    (e.get_campo().into(), e.get_chave().into())
}

async fn id(pool: &PgPool, sql: &str, emp: Uuid) -> Uuid {
    sqlx::query_scalar(sql)
        .bind(emp)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn erro_no_item_destaca_linha(pool: PgPool) {
    let (emp, filial) = criar_empresa_teste(&pool, "11222333000181").await;
    let base = ["produto.ver", "fornecedor.ver", "estoque.entrada"];
    criar_usuario_teste(
        &pool,
        emp,
        "est@x.com",
        SENHA,
        &[&base[..], &["estoque.saida"]].concat(),
        Some(filial),
    )
    .await;
    criar_usuario_teste(&pool, emp, "ent@x.com", SENHA, &base, Some(filial)).await;
    let p1 = id(
        &pool,
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, 'P-1', 'Parafuso', 'UN', 'nenhum') RETURNING id",
        emp,
    )
    .await;
    id(
        &pool,
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, 'P-2', 'Porca', 'UN', 'nenhum') RETURNING id",
        emp,
    )
    .await;
    let fornecedor = id(
        &pool,
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, \
                               situacao_fornecedor) \
         VALUES ($1, '11444777000161', 'cnpj', 'Fornecedor A', true, 'ativo') RETURNING id",
        emp,
    )
    .await;
    id(
        &pool,
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, cliente) \
         VALUES ($1, '45723174000110', 'cnpj', 'Cliente B', true) RETURNING id",
        emp,
    )
    .await;
    let url = subir_api(pool).await;

    // 51 notas de entrada de 1 UN de P-1: a lista traz 50 e "Carregar mais" a ultima.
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
    for numero in 1..=51 {
        api.criar_nota(&NotaEntrada {
            tipo: TipoNota::Entrada,
            numero: numero.to_string(),
            serie: "1".into(),
            chave: None,
            emissao: "2026-12-01".parse().unwrap(),
            parceiro_id: fornecedor,
            observacao: None,
            conferencia: Some(comum::conferencia()),
            itens: vec![ItemNotaEntrada {
                produto_id: p1,
                quantidade: dec!(1),
                valor_unitario: dec!(2),
                lote: None,
                lote_id: None,
                series: Vec::new(),
            }],
        })
        .await
        .unwrap();
    }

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
        let n = j.global::<NotasUi>();
        let it = j.global::<ItensUi>();
        entrar(&j, "est@x.com");
        assert_eq!(n.get_linhas().row_count(), 50);
        assert!(n.get_tem_mais());
        n.invoke_carregar_mais();
        ocioso(&j);
        assert_eq!(n.get_linhas().row_count(), 51);
        assert!(!n.get_tem_mais());
        assert_eq!(n.get_linhas().row_data(50).unwrap().numero, "1 / 1");
        // Periodo invertido e barrado no app.
        n.set_de("10/12/2026".into());
        n.set_ate("01/12/2026".into());
        n.invoke_filtrar();
        assert_eq!(erro(&j).0, "ate");
        n.set_de(String::new().into());
        n.set_ate(String::new().into());

        // Sem estoque.ajustar: sem botao de estorno.
        assert!(!n.get_pode_estornar());
        n.invoke_nova(false);
        ocioso(&j);
        n.set_parceiro(0);
        n.set_numero("9".into());
        n.set_serie("1".into());

        // Sem itens: erro no bloco de itens.
        n.invoke_registrar();
        assert_eq!(erro(&j).0, "itens");

        // Fracao em UN: barrada no app, na linha 0.
        adicionar(&j, "P-1");
        editar(&j, 0, |i| {
            i.quantidade = "1,5".into();
            i.valor = "3".into();
        });
        n.invoke_registrar();
        assert!(!j.get_ocupado());
        assert_eq!(
            erro(&j),
            ("itens[0].quantidade".into(), "QUANTIDADE_INTEIRA".into())
        );
        assert_eq!(it.get_item_erro(), 0);

        // Saldo insuficiente no segundo item: a API aponta itens[1].quantidade.
        editar(&j, 0, |i| i.quantidade = "1".into());
        adicionar(&j, "P-2");
        editar(&j, 1, |i| {
            i.quantidade = "5".into();
            i.valor = "1".into();
        });
        n.invoke_registrar();
        ocioso(&j);
        assert_eq!(
            erro(&j),
            (
                "itens[1].quantidade".into(),
                "ESTOQUE_SALDO_INSUFICIENTE".into()
            )
        );
        assert_eq!(it.get_item_erro(), 1);
        assert!(n.get_editando(), "o editor continua aberto");
        assert_eq!(j.get_aviso(), "");

        // Remover a linha some com o destaque (os indices mudam).
        it.invoke_remover_item(1);
        assert_eq!(erro(&j).0, "");
        assert_eq!(it.get_item_erro(), -1);
        n.invoke_registrar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "NOTA_REGISTRADA");
        assert_eq!(n.get_linhas().row_count(), 50);

        // Sem estoque.saida: so "Nova entrada".
        j.invoke_sair();
        entrar(&j, "ent@x.com");
        assert!(n.get_pode_entrada());
        assert!(!n.get_pode_saida());
    })
    .await
    .unwrap();
}
