//! Troca da propria senha (menu do usuario e tela obrigatoria) e redefinicao pelo
//! administrador, contra a API real em processo (um `#[test]` por binario).
mod comum;

use app::{AppWindow, ErroCampo, SenhaUi, Tela, UsuariosUi, config::Config, telas::shell};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

const SENHA: &str = "senha-segura-123";
const TEMPORARIA: &str = "temporaria-456";
const NOVA: &str = "nova-senha-789";
const OUTRA: &str = "outra-senha-000";

fn enviar(j: &AppWindow, f: impl Fn()) {
    f();
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

fn entrar(j: &AppWindow, email: &str, senha: &str) {
    enviar(j, || {
        j.invoke_entrar(comum::CNPJ.into(), email.into(), senha.into());
    });
}

fn clicar(j: &AppWindow, rotulo: &str) {
    let b: Vec<_> = ElementHandle::find_by_accessible_label(j, rotulo)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .collect();
    assert_eq!(b.len(), 1, "botao {rotulo}");
    b[0].invoke_accessible_default_action();
}

#[sqlx::test(migrations = "../api/migrations")]
async fn troca_e_redefinicao_de_senha(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, comum::CNPJ).await;
    criar_usuario_teste(&pool, emp, "adm@x.com", SENHA, &["usuario.gerenciar"], None).await;
    criar_usuario_teste(&pool, emp, "ana@x.com", SENHA, &["produto.ver"], None).await;
    let url = subir_api(pool).await;

    tokio::task::spawn_blocking(move || {
        i_slint_backend_testing::init_integration_test_with_system_time();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let j = comum::nova_janela();
        j.window().set_size(slint::PhysicalSize::new(1200, 900));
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
        let uu = j.global::<UsuariosUi>();
        let su = j.global::<SenhaUi>();
        let erro = j.global::<ErroCampo>();

        // Administrador redefine a senha da Ana na tela Usuarios.
        entrar(&j, "adm@x.com", SENHA);
        j.invoke_navegar(Tela::Usuarios);
        esperar(&j, |j| !j.get_carregando());
        let ana = uu
            .get_linhas()
            .iter()
            .position(|l| l.email == "ana@x.com")
            .unwrap();
        uu.set_selecionada(i32::try_from(ana).unwrap());
        clicar(&j, "Redefinir senha");
        assert!(uu.get_redefinir_aberto());
        uu.set_temporaria("curta".into());
        uu.invoke_redefinir_senha();
        assert_eq!(erro.get_campo(), "temporaria");
        uu.set_temporaria(TEMPORARIA.into());
        enviar(&j, || uu.invoke_redefinir_senha());
        assert!(!uu.get_redefinir_aberto());
        assert_eq!(uu.get_temporaria(), "", "senha some da UI");
        assert_eq!(j.get_aviso(), "SENHA_REDEFINIDA");
        j.invoke_sair();

        // Login com a temporaria cai na troca obrigatoria, sem menu.
        entrar(&j, "ana@x.com", TEMPORARIA);
        assert_eq!(j.get_tela_atual(), Tela::Senha);
        assert_eq!(j.get_login_senha(), "");
        su.set_atual(TEMPORARIA.into());
        su.set_nova(NOVA.into());
        su.set_confirmacao("diferente-123".into());
        su.invoke_trocar();
        assert_eq!(erro.get_campo(), "confirmacao");
        su.set_confirmacao(NOVA.into());
        enviar(&j, || su.invoke_trocar());
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
        assert!(j.get_itens_menu().iter().any(|t| t == Tela::Produtos));
        for v in [su.get_atual(), su.get_nova(), su.get_confirmacao()] {
            assert_eq!(v, "", "senhas somem da UI");
        }

        // Menu do usuario: abre com foco no primeiro item, Esc fecha, sair zera.
        clicar(&j, "Menu do usuário");
        assert!(j.get_menu_usuario());
        let esc = slint::SharedString::from(slint::platform::Key::Escape);
        j.window()
            .dispatch_event(slint::platform::WindowEvent::KeyPressed { text: esc.clone() });
        j.window()
            .dispatch_event(slint::platform::WindowEvent::KeyReleased { text: esc });
        assert!(!j.get_menu_usuario(), "Esc fecha o menu");
        j.set_menu_usuario(true);
        j.invoke_sair();
        assert!(!j.get_menu_usuario(), "sair fecha o menu");
        entrar(&j, "ana@x.com", NOVA);

        // Troca voluntaria pelo menu do usuario no topo.
        clicar(&j, "Menu do usuário");
        clicar(&j, "Trocar senha");
        assert!(su.get_dialogo_aberto());
        su.set_atual("errada-errada".into());
        su.set_nova(OUTRA.into());
        su.set_confirmacao(OUTRA.into());
        enviar(&j, || su.invoke_trocar());
        assert_eq!(erro.get_campo(), "atual");
        assert!(su.get_dialogo_aberto());
        su.set_atual(NOVA.into());
        enviar(&j, || su.invoke_trocar());
        assert!(!su.get_dialogo_aberto());
        assert_eq!(j.get_aviso(), "SENHA_TROCADA");
        assert_eq!(su.get_atual(), "");
        j.invoke_sair();
        entrar(&j, "ana@x.com", OUTRA);
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
    })
    .await
    .unwrap();
}
