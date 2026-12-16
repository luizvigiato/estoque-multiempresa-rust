//! Produtos e Parceiros sem cadastro global (um `#[test]` por binario).
mod comum;

use app::{AppWindow, ParceirosUi, ProdutosUi, Tela, config::Config, telas::shell};
use comum::{adicionar_atribuicao, criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

const SENHA: &str = "senha-segura-123";

fn ocioso(j: &AppWindow) {
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

fn abrir(j: &AppWindow, tela: Tela) {
    j.invoke_navegar(tela);
    ocioso(j);
    assert_eq!(j.get_tela_atual(), tela);
}

fn botoes(j: &AppWindow, rotulo: &str) -> usize {
    ElementHandle::find_by_accessible_label(j, rotulo)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .count()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn estoquista_nao_ve_botao_novo(pool: PgPool) {
    let (emp, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    let estoquista = criar_usuario_teste(
        &pool,
        emp,
        "est@x.com",
        SENHA,
        &[
            "produto.ver",
            "estoque.entrada",
            "estoque.saida",
            "estoque.transferir",
            "fornecedor.ver",
        ],
        Some(matriz),
    )
    .await;
    // Editar produto so nesta filial: define o minimo, mas nao cadastra.
    adicionar_atribuicao(&pool, emp, estoquista, &["produto.editar"], Some(matriz)).await;
    sqlx::query(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, 'P-1', 'Parafuso', 'UN', 'nenhum')",
    )
    .bind(emp)
    .execute(&pool)
    .await
    .unwrap();
    let url = subir_api(pool).await;

    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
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
        let pr = j.global::<ProdutosUi>();
        j.invoke_entrar(comum::CNPJ.into(), "est@x.com".into(), SENHA.into());
        ocioso(&j);

        abrir(&j, Tela::Produtos);
        assert_eq!(pr.get_linhas().row_count(), 1);
        assert!(!pr.get_pode_editar());
        assert!(pr.get_pode_minimo());
        assert_eq!(botoes(&j, "Novo produto"), 0);
        assert_eq!(botoes(&j, "Estoque mínimo"), 1);

        abrir(&j, Tela::Parceiros);
        assert!(!j.global::<ParceirosUi>().get_pode_editar());
        assert_eq!(botoes(&j, "Novo parceiro"), 0);
        assert_eq!(botoes(&j, "Editar"), 0);
    })
    .await
    .unwrap();
}
