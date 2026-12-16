//! Estoque: saida maior que o saldo, ajuste sem permissao e sem filial ativa (um `#[test]`
//! por binario).
mod comum;

use app::{AppWindow, ErroCampo, EstoqueUi, Tela, cliente::Cliente, config::Config, telas::shell};
use comum::{adicionar_atribuicao, criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use dominio::{auth::PedidoLogin, estoque::AjusteEntrada};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use rust_decimal_macros::dec;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-segura-123";

fn ocioso(j: &AppWindow) {
    esperar(j, |j| {
        !j.get_ocupado() && !j.get_carregando() && !j.global::<EstoqueUi>().get_ajuste_carregando()
    });
}

fn botoes(j: &AppWindow, rotulo: &str) -> usize {
    ElementHandle::find_by_accessible_label(j, rotulo)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .count()
}

fn entrar(j: &AppWindow, email: &str) {
    j.invoke_entrar(comum::CNPJ.into(), email.into(), SENHA.into());
    ocioso(j);
    assert_eq!(j.get_tela_atual(), Tela::Inicio, "login de {email}");
    j.invoke_navegar(Tela::Estoque);
    ocioso(j);
    assert_eq!(j.get_tela_atual(), Tela::Estoque);
}

#[sqlx::test(migrations = "../api/migrations")]
async fn saldo_insuficiente_mostra_mensagem(pool: PgPool) {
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
    criar_usuario_teste(
        &pool,
        emp,
        "ver@x.com",
        SENHA,
        &["produto.ver"],
        Some(filial),
    )
    .await;
    // Global: entra em "Todas as filiais".
    let adm = criar_usuario_teste(&pool, emp, "adm@x.com", SENHA, &["produto.ver"], None).await;
    adicionar_atribuicao(&pool, emp, adm, &["produto.ver"], Some(filial)).await;
    let produto: Uuid = sqlx::query_scalar(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, 'P-1', 'Parafuso', 'UN', 'nenhum') RETURNING id",
    )
    .bind(emp)
    .fetch_one(&pool)
    .await
    .unwrap();
    let url = subir_api(pool).await;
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
    anonimo
        .com_token(token)
        .com_filial(Some(filial))
        .ajustar(&AjusteEntrada {
            produto_id: produto,
            quantidade: dec!(2),
            custo_unitario: Some(dec!(1)),
            lote_id: None,
            lote: None,
            series: Vec::new(),
            justificativa: "Saldo inicial".into(),
        })
        .await
        .unwrap();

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
        let erro = j.global::<ErroCampo>();

        entrar(&j, "est@x.com");
        assert_eq!(e.get_linhas().row_count(), 1);
        assert_eq!(botoes(&j, "Ajustar estoque"), 1);
        e.set_selecionada(0);
        e.invoke_abrir_ajuste();
        ocioso(&j);
        e.set_ajuste_entrada(false);
        // Fracao em unidade inteira: barrada no app com mensagem propria.
        e.set_ajuste_quantidade("1,5".into());
        e.set_ajuste_justificativa("Contagem".into());
        e.invoke_ajustar();
        assert!(!j.get_ocupado());
        assert_eq!(erro.get_campo(), "quantidade");
        assert_eq!(erro.get_chave(), "QUANTIDADE_INTEIRA");
        assert_eq!(
            j.global::<app::Mensagens>().invoke_campo(erro.get_chave()),
            "Esta unidade aceita só quantidades inteiras."
        );
        // Texto que nao e numero: generico.
        e.set_ajuste_quantidade("abc".into());
        e.invoke_ajustar();
        assert_eq!(erro.get_chave(), "DADOS_INVALIDOS");
        // Mais do que o saldo: a API recusa e a mensagem aparece no campo.
        e.set_ajuste_quantidade("5".into());
        e.invoke_ajustar();
        ocioso(&j);
        assert!(e.get_ajuste_aberto());
        assert_eq!(erro.get_campo(), "quantidade");
        assert_eq!(erro.get_chave(), "ESTOQUE_SALDO_INSUFICIENTE");
        assert_eq!(
            j.global::<app::Mensagens>().invoke_campo(erro.get_chave()),
            "Saldo insuficiente para esta saída."
        );
        assert_eq!(e.get_linhas().row_data(0).unwrap().quantidade, "2");
        e.set_ajuste_aberto(false);
        j.invoke_sair();
        ocioso(&j);

        // Sem estoque.ajustar: sem o botao.
        entrar(&j, "ver@x.com");
        assert!(!e.get_pode_ajustar());
        assert_eq!(botoes(&j, "Ajustar estoque"), 0);
        assert_eq!(botoes(&j, "Linha do tempo"), 1);
        j.invoke_sair();
        ocioso(&j);

        // Todas as filiais: estado vazio.
        entrar(&j, "adm@x.com");
        assert!(e.get_sem_filial());
        assert_eq!(e.get_linhas().row_count(), 0);
        assert_eq!(botoes(&j, "Ajustar estoque"), 0);
    })
    .await
    .unwrap();
}
