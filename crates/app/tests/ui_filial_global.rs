//! Atribuicao global vale em qualquer filial (como na API): o seletor lista todas as filiais
//! ativas da empresa, e escolher uma abre Estoque e Notas com os dados dela.
mod comum;

use app::{EstoqueUi, NotasUi, Tela, config::Config, telas::shell};
use comum::transferencias::{SENHA, cenario, ocioso, selecionar_filial};
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

#[sqlx::test(migrations = "../api/migrations")]
async fn global_escolhe_qualquer_filial(pool: PgPool) {
    let c = cenario(pool.clone()).await;
    let empresa: uuid::Uuid = sqlx::query_scalar("SELECT empresa_id FROM filial WHERE id = $1")
        .bind(c.matriz)
        .fetch_one(&pool)
        .await
        .unwrap();
    // So atribuicao global, nenhuma de filial.
    comum::criar_usuario_teste(
        &pool,
        empresa,
        "global@x.com",
        SENHA,
        &["produto.ver", "estoque.entrada"],
        None,
    )
    .await;

    let url = c.url.clone();
    tokio::task::spawn_blocking(move || {
        i_slint_backend_testing::init_integration_test_with_system_time();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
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
        j.invoke_entrar(comum::CNPJ.into(), "global@x.com".into(), SENHA.into());
        ocioso(&j);
        assert_eq!(j.get_tela_atual(), Tela::Inicio);

        // "Todas" primeiro, depois as ativas por nome ("Antiga" esta inativa).
        let nomes: Vec<String> = j.get_filiais().iter().map(|n| n.to_string()).collect();
        assert_eq!(nomes, ["Todas as filiais", "Loja Norte", "Matriz"]);
        assert_eq!(j.get_filial_indice(), 0);

        selecionar_filial(&j, "Matriz");
        assert!(j.get_itens_menu().iter().any(|t| t == Tela::Notas));
        j.invoke_navegar(Tela::Estoque);
        ocioso(&j);
        let codigos: Vec<String> = j
            .global::<EstoqueUi>()
            .get_linhas()
            .iter()
            .map(|l| l.codigo.to_string())
            .collect();
        assert!(codigos.contains(&"P-1".to_owned()), "{codigos:?}");
        j.invoke_navegar(Tela::Notas);
        ocioso(&j);
        assert_eq!(j.global::<NotasUi>().get_linhas().row_count(), 1);
        assert_eq!(j.get_aviso(), "");
    })
    .await
    .unwrap();
}
