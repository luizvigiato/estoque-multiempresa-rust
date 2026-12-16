//! Fluxo do shell contra a API real em processo, com laco de eventos de teste.
//! Um unico `#[test]` por binario: o backend com laco de eventos so inicia uma vez por processo.
mod comum;

use app::{ErroCampo, Tela, config::Config, telas::shell};
use comum::{
    adicionar_atribuicao, criar_empresa_teste, criar_usuario_teste, esperar, esperar_ms, subir_api,
};
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

const SENHA: &str = "senha-segura-123";

fn textos(m: &slint::ModelRc<slint::SharedString>) -> Vec<String> {
    m.iter().map(|s| s.to_string()).collect()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn login_filial_e_sair(pool: PgPool) {
    let (emp, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    let u = criar_usuario_teste(&pool, emp, "ana@x.com", SENHA, &["auditoria.ver"], None).await;
    adicionar_atribuicao(&pool, emp, u, &["usuario.gerenciar"], Some(matriz)).await;

    let url = subir_api(pool).await;

    // A API segue no runtime do teste; a UI roda numa thread propria com seu runtime.
    tokio::task::spawn_blocking(move || {
        i_slint_backend_testing::init_integration_test_with_system_time();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let j = comum::nova_janela();
        let dir = tempfile::tempdir().unwrap();
        let caminho = dir.path().join("config.json");
        let config = Config {
            url_api: url,
            ..Config::default()
        };
        shell::conectar(&j, rt.handle().clone(), Some(config), caminho.clone());
        assert_eq!(j.get_tela_atual(), Tela::Login);
        assert_eq!(j.get_login_cnpj(), "", "nenhum CNPJ lembrado ainda");

        // CNPJ invalido: barrado no app, sem chamar a API.
        j.invoke_entrar("11222333000182".into(), "ana@x.com".into(), SENHA.into());
        assert!(!j.get_ocupado());
        assert_eq!(j.global::<ErroCampo>().get_campo(), "cnpj");
        assert_eq!(j.get_tela_atual(), Tela::Login);

        // Senha errada (CNPJ com mascara): fica no login com o codigo do erro.
        j.invoke_entrar(
            "11.222.333/0001-81".into(),
            "ana@x.com".into(),
            "errada".into(),
        );
        assert!(j.get_ocupado());
        esperar(&j, |j| !j.get_ocupado());
        assert_eq!(j.get_tela_atual(), Tela::Login);
        assert_eq!(j.get_aviso(), "CREDENCIAIS_INVALIDAS");
        assert_eq!(
            Config::carregar_de(&caminho).cnpj,
            "",
            "so login certo lembra o CNPJ"
        );

        // Login ok: atribuicao global => "Todas as filiais" ativa; menu so pelas globais.
        j.set_login_senha(SENHA.into());
        j.invoke_entrar(comum::CNPJ.into(), "ana@x.com".into(), SENHA.into());
        esperar(&j, |j| !j.get_ocupado());
        assert_eq!(j.get_aviso(), "");
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
        assert_eq!(j.get_nome_empresa(), "Fantasia");
        assert_eq!(j.get_login_senha(), "", "senha nao fica na memoria da UI");
        assert_eq!(
            Config::carregar_de(&caminho).cnpj,
            comum::CNPJ,
            "CNPJ lembrado"
        );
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
        j.invoke_entrar(comum::CNPJ.into(), "ana@x.com".into(), SENHA.into());
        esperar(&j, |j| !j.get_ocupado());
        assert_eq!(j.get_tela_atual(), Tela::Inicio);

        // Proxima abertura do app: o CNPJ vem preenchido (com mascara) da configuracao.
        let j2 = comum::nova_janela();
        let salva = Config::carregar_de(&caminho);
        shell::conectar(&j2, rt.handle().clone(), Some(salva), caminho);
        assert_eq!(j2.get_tela_atual(), Tela::Login);
        assert_eq!(j2.get_login_cnpj(), "11.222.333/0001-81");
    })
    .await
    .unwrap();
}
