//! 2FA no app contra a API real em processo (um `#[test]` por binario): ativar na Seguranca
//! da conta, entrar com o codigo do aplicativo e com um codigo de recuperacao, desafio
//! vencido, desativar com a senha e "Remover 2FA" do administrador na tela Usuarios.
mod comum;

use api::auth::totp;
use app::{
    AppWindow, DoisFatoresUi, ErroCampo, Tela, UsuariosUi, cliente::Cliente, config::Config,
    telas::shell,
};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api_2fa};
use dominio::auth::{ConfirmacaoDoisFatores, PedidoLogin, SenhaDoisFatores};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-segura-123";

fn enviar(j: &AppWindow, f: impl Fn()) {
    f();
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

fn entrar(j: &AppWindow, email: &str) {
    enviar(j, || {
        j.invoke_entrar(comum::CNPJ.into(), email.into(), SENHA.into());
    });
}

fn clicar(j: &AppWindow, rotulo: &str) {
    let b: Vec<_> = ElementHandle::find_by_accessible_label(j, rotulo)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .collect();
    assert_eq!(b.len(), 1, "botao {rotulo}");
    b[0].invoke_accessible_default_action();
}

/// Decodifica base32 (RFC 4648, sem `=`, espacos ignorados) por conta propria.
fn de_base32(s: &str) -> Vec<u8> {
    let (mut acc, mut bits, mut saida) = (0u32, 0u32, Vec::new());
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'2'..=b'7' => c - b'2' + 26,
            _ => panic!("base32 invalido: {s}"),
        };
        acc = (acc << 5) | u32::from(v);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            saida.push(u8::try_from((acc >> bits) & 0xff).unwrap());
        }
    }
    saida
}

/// O codigo da confirmacao gravou o passo atual: o mesmo codigo nao vale de novo no login.
async fn esquecer_passo(pool: &PgPool, usuario: Uuid) {
    sqlx::query("UPDATE usuario SET totp_ultimo_passo = NULL WHERE id = $1")
        .bind(usuario)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "../api/migrations")]
async fn dois_fatores(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, comum::CNPJ).await;
    criar_usuario_teste(&pool, emp, "adm@x.com", SENHA, &["usuario.gerenciar"], None).await;
    let ana = criar_usuario_teste(&pool, emp, "ana@x.com", SENHA, &["produto.ver"], None).await;
    let url = subir_api_2fa(pool.clone()).await;

    tokio::task::spawn_blocking(move || {
        i_slint_backend_testing::init_integration_test_with_system_time();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let j = comum::nova_janela();
        j.window().set_size(slint::PhysicalSize::new(1200, 900));
        let config = Config {
            url_api: url.clone(),
            ..Config::default()
        };
        shell::conectar(
            &j,
            rt.handle().clone(),
            Some(config),
            dir.path().join("c.json"),
        );
        let df = j.global::<DoisFatoresUi>();
        let erro = j.global::<ErroCampo>();

        // Ana ativa o 2FA pela Seguranca da conta (menu do usuario).
        entrar(&j, "ana@x.com");
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
        clicar(&j, "Menu do usuário");
        clicar(&j, "Segurança da conta");
        assert!(df.get_seguranca_aberta());
        assert!(!df.get_ativo());
        df.set_senha("errada-errada".into());
        enviar(&j, || df.invoke_iniciar());
        assert_eq!(erro.get_campo(), "senha");
        assert_eq!(df.get_segredo(), "");
        df.set_senha(SENHA.into());
        enviar(&j, || df.invoke_iniciar());
        assert_eq!(df.get_senha(), "", "senha some da UI");
        let segredo = de_base32(df.get_segredo().as_str());
        assert_eq!(segredo.len(), 20);
        assert!(
            df.get_segredo().split(' ').all(|g| g.len() <= 4),
            "chave em grupos de 4: {}",
            df.get_segredo()
        );
        assert!(df.get_qr().size().width > 0, "QR desenhado");
        df.set_codigo("12345".into());
        df.invoke_confirmar();
        assert_eq!(erro.get_campo(), "codigo", "6 digitos conferidos no app");
        df.set_codigo(totp::codigo(&segredo, totp::passo_atual()).into());
        enviar(&j, || df.invoke_confirmar());
        let recuperacao: Vec<String> = df.get_codigos().iter().map(Into::into).collect();
        assert_eq!(recuperacao.len(), 8);
        assert_eq!(df.get_segredo(), "", "segredo some depois de confirmar");
        assert_eq!(df.get_qr().size().width, 0);
        assert_eq!(df.get_codigo(), "");
        assert!(df.get_ativo());
        clicar(&j, "Copiei os códigos");
        assert!(!df.get_seguranca_aberta());
        assert_eq!(df.get_codigos().row_count(), 0, "codigos somem da UI");
        assert_eq!(j.get_aviso(), "DOIS_FATORES_ATIVADO");
        j.invoke_sair();

        // Senha certa leva ao passo do codigo; codigo errado fica no passo.
        rt.block_on(esquecer_passo(&pool, ana));
        entrar(&j, "ana@x.com");
        assert_eq!(j.get_tela_atual(), Tela::Login);
        assert!(df.get_desafio_aberto());
        assert_eq!(j.get_login_senha(), "");
        let errado = totp::codigo(&segredo, totp::passo_atual() - 10);
        df.set_codigo(errado.into());
        enviar(&j, || df.invoke_enviar_codigo());
        assert_eq!(erro.get_campo(), "codigo");
        assert_eq!(df.get_codigo(), "");
        assert!(df.get_desafio_aberto());
        df.set_codigo(totp::codigo(&segredo, totp::passo_atual()).into());
        enviar(&j, || df.invoke_enviar_codigo());
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
        assert!(!df.get_desafio_aberto());
        assert_eq!(df.get_codigo(), "");
        j.invoke_sair();

        // Voltar abandona o desafio.
        entrar(&j, "ana@x.com");
        assert!(df.get_desafio_aberto());
        clicar(&j, "Voltar");
        assert!(!df.get_desafio_aberto());
        assert_eq!(j.get_tela_atual(), Tela::Login);

        // Desafio vencido: volta para a senha com aviso claro.
        entrar(&j, "ana@x.com");
        rt.block_on(async {
            sqlx::query("UPDATE desafio_2fa SET expira_em = now() - interval '1 second'")
                .execute(&pool)
                .await
                .unwrap();
        });
        df.set_codigo("123456".into());
        enviar(&j, || df.invoke_enviar_codigo());
        assert!(!df.get_desafio_aberto());
        assert_eq!(j.get_tela_atual(), Tela::Login);
        assert_eq!(j.get_aviso(), "DESAFIO_VENCIDO");

        // Codigo de recuperacao no lugar do aplicativo.
        entrar(&j, "ana@x.com");
        clicar(&j, "Usar código de recuperação");
        assert!(df.get_recuperacao());
        df.set_codigo("AAAA-BBBB-CCCC-DDDD".into());
        enviar(&j, || df.invoke_enviar_codigo());
        assert_eq!(erro.get_campo(), "codigo");
        assert_eq!(erro.get_chave(), "RECUPERACAO_INVALIDA");
        df.set_codigo(recuperacao[0].as_str().into());
        enviar(&j, || df.invoke_enviar_codigo());
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
        assert!(!df.get_recuperacao(), "proximo login volta ao aplicativo");

        // Desativar exige a senha.
        clicar(&j, "Menu do usuário");
        clicar(&j, "Segurança da conta");
        assert!(df.get_ativo());
        df.set_senha("errada-errada".into());
        enviar(&j, || df.invoke_desativar());
        assert_eq!(erro.get_campo(), "senha");
        df.set_senha(SENHA.into());
        enviar(&j, || df.invoke_desativar());
        assert!(!df.get_seguranca_aberta());
        assert!(!df.get_ativo());
        assert_eq!(df.get_senha(), "");
        assert_eq!(j.get_aviso(), "DOIS_FATORES_DESATIVADO");
        j.invoke_sair();
        entrar(&j, "ana@x.com");
        assert_eq!(j.get_tela_atual(), Tela::Inicio, "sem 2FA, so a senha");
        j.invoke_sair();

        // Ana religa o 2FA (pelo cliente) e o administrador o remove na tela Usuarios.
        rt.block_on(async {
            let c = Cliente::novo(&url);
            let pedido = PedidoLogin {
                cnpj: comum::CNPJ.into(),
                email: "ana@x.com".into(),
                senha: SENHA.into(),
            };
            let c = c.com_token(c.login(&pedido).await.unwrap().token);
            let inicio = c
                .iniciar_2fa(&SenhaDoisFatores {
                    senha: SENHA.into(),
                })
                .await
                .unwrap();
            let s = de_base32(&inicio.segredo);
            c.confirmar_2fa(&ConfirmacaoDoisFatores {
                codigo: totp::codigo(&s, totp::passo_atual()),
            })
            .await
            .unwrap();
        });
        entrar(&j, "adm@x.com");
        j.invoke_navegar(Tela::Usuarios);
        esperar(&j, |j| !j.get_carregando());
        let uu = j.global::<UsuariosUi>();
        let linhas: Vec<_> = uu.get_linhas().iter().collect();
        let i = linhas.iter().position(|l| l.email == "ana@x.com").unwrap();
        assert!(linhas[i].dois_fatores);
        let adm = linhas.iter().find(|l| l.email == "adm@x.com").unwrap();
        assert!(!adm.dois_fatores);
        uu.set_selecionada(i32::try_from(i).unwrap());
        clicar(&j, "Remover 2FA");
        assert!(uu.get_confirmar_remover_2fa());
        enviar(&j, || uu.invoke_remover_2fa());
        assert!(!uu.get_confirmar_remover_2fa());
        assert_eq!(j.get_aviso(), "DOIS_FATORES_REMOVIDO");
        let ana_linha = uu
            .get_linhas()
            .iter()
            .find(|l| l.email == "ana@x.com")
            .unwrap();
        assert!(!ana_linha.dois_fatores);
        j.invoke_sair();
        entrar(&j, "ana@x.com");
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
    })
    .await
    .unwrap();
}
