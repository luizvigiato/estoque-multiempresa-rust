//! Fluxo do shell contra a API real em processo, com laco de eventos de teste.
//! Um unico `#[test]` por binario: o backend com laco de eventos so inicia uma vez por processo.
mod comum;

use app::{AppWindow, Tela, config::Config, telas::shell};
use comum::{adicionar_atribuicao, criar_empresa_teste, criar_usuario_teste};
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use std::{net::SocketAddr, time::Duration, time::Instant};

const SENHA: &str = "senha-segura-123";

/// Roda o laco de eventos ate `pronto` (ou falha apos 10 s).
fn esperar(j: &AppWindow, pronto: impl Fn(&AppWindow) -> bool + 'static) {
    let fraca = j.as_weak();
    let inicio = Instant::now();
    let t = slint::Timer::default();
    t.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(10),
        move || {
            let j = fraca.unwrap();
            assert!(inicio.elapsed() < Duration::from_secs(10), "tempo esgotado");
            if pronto(&j) {
                slint::quit_event_loop().unwrap();
            }
        },
    );
    slint::run_event_loop().unwrap();
}

/// Roda o laco de eventos por `ms` (deixa respostas pendentes chegarem).
fn esperar_ms(j: &AppWindow, ms: u64) {
    let fim = Instant::now() + Duration::from_millis(ms);
    esperar(j, move |_| Instant::now() >= fim);
}

fn textos(m: &slint::ModelRc<slint::SharedString>) -> Vec<String> {
    m.iter().map(|s| s.to_string()).collect()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn login_filial_e_sair(pool: PgPool) {
    let (emp, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    let u = criar_usuario_teste(&pool, emp, "ana@x.com", SENHA, &["auditoria.ver"], None).await;
    adicionar_atribuicao(&pool, emp, u, &["usuario.gerenciar"], Some(matriz)).await;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let api = api::app(api::estado::Estado { pool });
    tokio::spawn(async move {
        axum::serve(
            listener,
            api.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });

    // A API segue no runtime do teste; a UI roda numa thread propria com seu runtime.
    tokio::task::spawn_blocking(move || {
        i_slint_backend_testing::init_integration_test_with_system_time();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let j = AppWindow::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let caminho = dir.path().join("config.json");
        let config = Config {
            url_api: url,
            ..Config::default()
        };
        shell::conectar(&j, rt.handle().clone(), Some(config), caminho);
        assert_eq!(j.get_tela_atual(), Tela::Login);

        // Senha errada: fica no login com o codigo do erro.
        j.invoke_entrar("ana@x.com".into(), "errada".into());
        assert!(j.get_ocupado());
        esperar(&j, |j| !j.get_ocupado());
        assert_eq!(j.get_tela_atual(), Tela::Login);
        assert_eq!(j.get_aviso(), "CREDENCIAIS_INVALIDAS");

        // Login ok: atribuicao global => "Todas as filiais" ativa; menu so pelas globais.
        j.set_login_senha(SENHA.into());
        j.invoke_entrar("ana@x.com".into(), SENHA.into());
        esperar(&j, |j| !j.get_ocupado());
        assert_eq!(j.get_aviso(), "");
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
        assert_eq!(j.get_nome_empresa(), "Fantasia");
        assert_eq!(j.get_login_senha(), "", "senha nao fica na memoria da UI");
        assert_eq!(
            textos(&j.get_filiais()),
            [j.get_rotulo_todas_filiais().to_string(), "Matriz".into()]
        );
        assert_eq!(j.get_filial_indice(), 0);
        let menu: Vec<Tela> = j.get_itens_menu().iter().collect();
        assert!(menu.contains(&Tela::Auditoria));
        assert!(!menu.contains(&Tela::Usuarios));
        assert_eq!(j.get_perfis().row_count(), 2);

        j.invoke_navegar(Tela::Sobre);
        assert_eq!(j.get_tela_atual(), Tela::Sobre);
        j.invoke_selecionar_filial(1);
        assert_eq!(j.get_tela_atual(), Tela::Sobre);

        // Resposta que chega depois do logout e descartada (sessao nova = geracao nova).
        j.invoke_testar_conexao(j.get_url_api());
        assert!(j.get_ocupado());
        j.invoke_sair();
        assert_eq!(j.get_tela_atual(), Tela::Login);
        assert_eq!(j.get_itens_menu().row_count(), 0);
        assert!(!j.get_ocupado(), "logout libera o formulario");
        esperar_ms(&j, 500);
        assert_eq!(j.get_aviso(), "", "resultado antigo nao aparece");

        // O formulario continua utilizavel apos descartar a resposta antiga.
        j.invoke_entrar("ana@x.com".into(), SENHA.into());
        esperar(&j, |j| !j.get_ocupado());
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
    })
    .await
    .unwrap();
}
