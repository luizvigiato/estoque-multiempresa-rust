//! Tela Auditoria contra a API real em processo (um `#[test]` por binario).
mod comum;

use app::{
    AppWindow, AuditoriaUi, ErroCampo, LinhaAuditoria, Tela, TipoDiferenca, cliente::Cliente,
    config::Config, telas::shell,
};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use dominio::auth::PedidoLogin;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

const SENHA: &str = "senha-segura-123";

fn linhas(j: &AppWindow) -> Vec<LinhaAuditoria> {
    j.global::<AuditoriaUi>().get_linhas().iter().collect()
}

fn ocioso(j: &AppWindow) {
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

#[sqlx::test(migrations = "../api/migrations")]
async fn auditoria_pagina_filtra_e_verifica(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, emp, "adm@x.com", SENHA, &["auditoria.ver"], None).await;
    let url = subir_api(pool.clone()).await;

    // 55 verificacoes + o login abaixo: mais de uma pagina (50).
    let cliente = Cliente::novo(&url);
    let pedido = PedidoLogin {
        cnpj: comum::CNPJ.into(),
        email: "adm@x.com".into(),
        senha: SENHA.into(),
    };
    let c = cliente.com_token(cliente.login(&pedido).await.unwrap().token);
    for _ in 0..55 {
        c.verificar_auditoria().await.unwrap();
    }

    let (url2, pool2) = (url.clone(), pool.clone());
    tokio::task::spawn_blocking(move || {
        i_slint_backend_testing::init_integration_test_with_system_time();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let j = comum::nova_janela();
        let config = Config {
            url_api: url2,
            ..Config::default()
        };
        shell::conectar(
            &j,
            rt.handle().clone(),
            Some(config),
            dir.path().join("c.json"),
        );
        let g = j.global::<AuditoriaUi>();
        j.invoke_entrar(comum::CNPJ.into(), "adm@x.com".into(), SENHA.into());
        ocioso(&j);

        // Primeira pagina: o login da UI no topo; "Carregar mais" traz o resto.
        j.invoke_navegar(Tela::Auditoria);
        ocioso(&j);
        assert_eq!(linhas(&j).len(), 50);
        assert!(g.get_tem_mais());
        let topo = &linhas(&j)[0];
        assert_eq!(
            (topo.acao.as_str(), topo.entidade.as_str()),
            ("login", "usuario")
        );
        assert_eq!(topo.usuario, "adm@x.com");
        let d: Vec<_> = topo.diferencas.iter().collect();
        assert_eq!(d.len(), 1);
        assert_eq!(
            (d[0].chave.as_str(), d[0].tipo),
            ("sessao_id", TipoDiferenca::Adicionada)
        );
        g.invoke_carregar_mais();
        ocioso(&j);
        assert_eq!(linhas(&j).len(), 57);
        assert!(!g.get_tem_mais());
        let ids: Vec<i64> = linhas(&j).iter().map(|l| l.id.parse().unwrap()).collect();
        assert!(
            ids.windows(2).all(|w| w[0] > w[1]),
            "mais recente primeiro, sem repetir"
        );

        // Filtros: entidade sem registros; data invalida destaca o campo; periodo de hoje.
        g.set_entidade(2); // filial
        g.invoke_filtrar();
        ocioso(&j);
        assert_eq!(linhas(&j).len(), 0);
        g.set_entidade(0);
        g.set_de("31/02/2026".into());
        g.invoke_filtrar();
        assert_eq!(j.global::<ErroCampo>().get_campo(), "de");
        let hoje = chrono::Local::now().format("%d/%m/%Y").to_string();
        g.set_de(hoje.as_str().into());
        g.set_ate(hoje.as_str().into());
        g.invoke_filtrar();
        ocioso(&j);
        assert_eq!(j.global::<ErroCampo>().get_campo(), "");
        assert_eq!(linhas(&j).len(), 50);
        g.set_ate("01/01/2020".into());
        g.invoke_filtrar();
        assert_eq!(j.global::<ErroCampo>().get_campo(), "ate");

        // Verificar: integra; depois adulterada no registro 5.
        g.set_de("".into());
        g.set_ate("".into());
        g.invoke_verificar();
        ocioso(&j);
        assert_eq!(g.get_verificacao(), "ok");
        assert_eq!(linhas(&j)[0].acao, "verificar");
        let alvo: i64 = rt.block_on(async {
            let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM auditoria ORDER BY id")
                .fetch_all(&pool2)
                .await
                .unwrap();
            sqlx::query("UPDATE auditoria SET depois = '{\"x\":1}' WHERE id = $1")
                .bind(ids[4])
                .execute(&pool2)
                .await
                .unwrap();
            ids[4]
        });
        g.invoke_verificar();
        ocioso(&j);
        assert_eq!(g.get_verificacao(), "falha");
        assert_eq!(g.get_primeiro_invalido(), alvo.to_string());

        // Sair limpa dados e filtros.
        j.invoke_sair();
        assert_eq!(linhas(&j).len(), 0);
        assert_eq!(g.get_verificacao(), "");
    })
    .await
    .unwrap();
}
