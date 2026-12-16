//! Ferias, documentos do colaborador e usuario a partir de colaborador existente, contra a API
//! real em processo (um `#[test]` por binario).
mod comum;

use app::{
    AppWindow, ColaboradoresUi, DocumentosUi, ErroCampo, LinhaFerias, Tela, UsuariosUi,
    cliente::Cliente, config::Config, telas::documentos::Arquivos, telas::shell,
};
use chrono::{Days, Local, NaiveDate};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use dominio::{
    auth::PedidoLogin,
    rh::{CancelamentoEntrada, ColaboradorEntrada, TipoContrato},
};
use i_slint_backend_testing::ElementHandle;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use std::{path::PathBuf, sync::Arc};
use uuid::Uuid;

const SENHA: &str = "senha-segura-123";

struct ArquivoFixo(PathBuf);

impl Arquivos for ArquivoFixo {
    fn escolher(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }
    fn salvar_como(&self, _: &str) -> Option<PathBuf> {
        None
    }
}

fn ocioso(j: &AppWindow) {
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

fn dia(d: NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
}

fn ferias(j: &AppWindow) -> Vec<LinhaFerias> {
    j.global::<ColaboradoresUi>().get_ferias().iter().collect()
}

fn registrar(j: &AppWindow, tipo: i32, inicio: NaiveDate, fim: NaiveDate) {
    let c = j.global::<ColaboradoresUi>();
    c.invoke_registrar_ferias();
    assert!(c.get_registro_ferias_aberto());
    c.set_f_tipo(tipo);
    c.set_f_inicio(dia(inicio).into());
    c.set_f_fim(dia(fim).into());
    c.invoke_confirmar_ferias();
    ocioso(j);
}

#[sqlx::test(migrations = "../api/migrations")]
async fn ferias_documentos_e_usuario_vinculado(pool: PgPool) {
    let (emp, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(
        &pool,
        emp,
        "rh@x.com",
        SENHA,
        &[
            "rh.ver",
            "rh.editar",
            "rh.dados_sensiveis",
            "usuario.gerenciar",
        ],
        None,
    )
    .await;
    let url = subir_api(pool.clone()).await;
    let anonimo = Cliente::novo(&url);
    let token = anonimo
        .login(&PedidoLogin {
            cnpj: comum::CNPJ.into(),
            email: "rh@x.com".into(),
            senha: SENHA.into(),
        })
        .await
        .unwrap()
        .token;
    let api = anonimo.com_token(token);
    let joana = api
        .criar_colaborador(&ColaboradorEntrada {
            nome: "Joana Lima".into(),
            cpf: Some("52998224725".into()),
            nascimento: None,
            email: None,
            telefone: None,
            endereco: None,
            cargo: "Analista".into(),
            setor: None,
            filial_id: Some(matriz),
            tipo_contrato: TipoContrato::Clt,
            admissao: "2024-03-01".parse().unwrap(),
        })
        .await
        .unwrap()
        .id;

    let banco = pool.clone();
    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("contrato.pdf");
        std::fs::write(&pdf, b"%PDF-1.4\n%contrato\n%%EOF\n").unwrap();
        i_slint_backend_testing::init_integration_test_with_system_time();
        let j = comum::nova_janela();
        shell::conectar_com_arquivos(
            &j,
            rt.handle().clone(),
            Some(Config {
                url_api: url,
                ..Config::default()
            }),
            dir.path().join("c.json"),
            Arc::new(ArquivoFixo(pdf)),
        );
        j.window().set_size(slint::PhysicalSize::new(1200, 2000));
        let c = j.global::<ColaboradoresUi>();
        let erro = j.global::<ErroCampo>();
        let hoje = Local::now().date_naive();
        let mais = |n| hoje + Days::new(n);

        j.invoke_entrar(comum::CNPJ.into(), "rh@x.com".into(), SENHA.into());
        ocioso(&j);
        j.invoke_navegar(Tela::Colaboradores);
        ocioso(&j);
        let i = c
            .get_linhas()
            .iter()
            .position(|l| l.nome == "Joana Lima")
            .unwrap();
        c.invoke_abrir_detalhe(i32::try_from(i).unwrap());
        ocioso(&j);
        c.invoke_ir_para_aba(3);
        ocioso(&j);
        assert!(ferias(&j).is_empty() && c.get_pode_registrar_ferias());

        // Dias ao vivo (abono: no maximo 10).
        assert_eq!(
            c.invoke_dias_ferias(0, dia(hoje).into(), dia(mais(9)).into()),
            10
        );
        assert_eq!(
            c.invoke_dias_ferias(3, dia(hoje).into(), dia(mais(10)).into()),
            -2
        );
        assert_eq!(
            c.invoke_dias_ferias(0, dia(mais(1)).into(), dia(hoje).into()),
            -1
        );
        assert_eq!(c.invoke_dias_ferias(0, "".into(), dia(hoje).into()), 0);

        // Periodo que inclui hoje: a situacao vira Ferias.
        registrar(&j, 0, hoje, mais(9));
        assert!(!c.get_registro_ferias_aberto());
        let f = ferias(&j);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].dias, f[0].cancelada), (10, false));
        assert_eq!(c.get_situacao(), 2, "badge Ferias");

        // Sobreposicao: erro no inicio, o dialogo continua aberto.
        registrar(&j, 1, mais(5), mais(12));
        assert!(c.get_registro_ferias_aberto());
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("inicio", "FERIAS_SOBREPOSTAS")
        );
        c.set_registro_ferias_aberto(false);

        // Cancelar exige motivo; cancelado, a situacao volta a Ativo.
        c.invoke_pedir_cancelamento(f[0].id.clone(), f[0].periodo.clone());
        assert!(c.get_cancelamento_ferias_aberto());
        c.invoke_cancelar_ferias();
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("motivo", "OBRIGATORIO")
        );
        c.set_motivo_cancelamento("Remarcadas a pedido".into());
        c.invoke_cancelar_ferias();
        ocioso(&j);
        assert!(!c.get_cancelamento_ferias_aberto());
        let f = ferias(&j);
        assert!(f[0].cancelada);
        assert_eq!(f[0].motivo, "Remarcadas a pedido");
        assert_eq!(c.get_situacao(), 0);

        // As datas ficaram livres.
        registrar(&j, 1, mais(5), mais(12));
        assert!(!c.get_registro_ferias_aberto());
        assert_eq!(ferias(&j).len(), 2);

        // Cancelado por outra pessoa enquanto a lista estava aberta: o 409 recarrega a lista.
        let aberta = ferias(&j).into_iter().find(|l| !l.cancelada).unwrap();
        rt.block_on(api.cancelar_ferias(
            aberta.id.parse().unwrap(),
            &CancelamentoEntrada {
                motivo: "Outra pessoa".into(),
            },
        ))
        .unwrap();
        c.invoke_pedir_cancelamento(aberta.id.clone(), aberta.periodo.clone());
        c.set_motivo_cancelamento("De novo".into());
        c.invoke_cancelar_ferias();
        ocioso(&j);
        assert!(ferias(&j).iter().all(|l| l.cancelada), "lista recarregada");
        c.set_cancelamento_ferias_aberto(false);

        // Documentos do colaborador: tipos de RH.
        let d = j.global::<DocumentosUi>();
        c.invoke_ir_para_aba(4);
        ocioso(&j);
        assert!(d.get_pode_ver() && d.get_pode_enviar());
        let leituras = || -> i64 {
            rt.block_on(
                sqlx::query_scalar(
                    "SELECT count(*) FROM auditoria \
                     WHERE acao = 'ver_sensivel' AND entidade = 'colaborador'",
                )
                .fetch_one(&banco),
            )
            .unwrap()
        };
        assert_eq!(leituras(), 1, "abrir a aba lista uma vez, auditada");
        assert_eq!(d.get_opcoes_tipo().row_data(0).unwrap(), "Contrato");
        d.invoke_novo_envio();
        d.invoke_escolher_arquivo();
        ocioso(&j);
        d.invoke_enviar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "DOCUMENTO_ENVIADO");
        assert_eq!(d.get_linhas().row_count(), 1);
        assert_eq!(d.get_linhas().row_data(0).unwrap().tipo, "contrato");

        // Sair do detalhe esquece ferias e documentos.
        let do_painel = d.get_linhas();
        c.invoke_fechar_detalhe();
        assert_eq!(c.get_ferias().row_count(), 0);
        assert_eq!(d.get_linhas().row_count(), 0);

        // Painel de outra entidade (ex.: fornecedor) com documentos: a aba nao mostra a contagem.
        d.set_linhas(do_painel);
        c.invoke_abrir_detalhe(i32::try_from(i).unwrap());
        ocioso(&j);
        let aba = |t: &str| {
            ElementHandle::find_by_accessible_label(&j, t)
                .next()
                .is_some()
        };
        assert!(aba("Documentos") && !aba("Documentos (1)"));
        c.invoke_fechar_detalhe();

        // Usuario a partir da Joana (o colaborador do proprio rh@ ja tem usuario).
        let u = j.global::<UsuariosUi>();
        j.invoke_navegar(Tela::Usuarios);
        ocioso(&j);
        u.invoke_novo();
        ocioso(&j);
        let opcoes: Vec<_> = u.get_opcoes_colaborador().iter().collect();
        assert_eq!(opcoes.len(), 2, "Novo + Joana: {opcoes:?}");
        assert!(opcoes[1].starts_with("Joana Lima"));
        assert!(!u.get_sem_rh());
        u.set_colaborador(1);
        u.set_email("joana@x.com".into());
        u.set_senha(SENHA.into());
        u.invoke_salvar();
        ocioso(&j);
        assert!(!u.get_dialogo_aberto(), "aviso: {}", j.get_aviso());
        assert_eq!(j.get_aviso(), "SALVO");
        u.invoke_novo();
        ocioso(&j);
        assert_eq!(
            u.get_opcoes_colaborador().row_count(),
            1,
            "Joana ja tem usuario"
        );
        u.set_dialogo_aberto(false);
    })
    .await
    .unwrap();

    let vinculado: Option<Uuid> =
        sqlx::query_scalar("SELECT colaborador_id FROM usuario WHERE email = 'joana@x.com'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(vinculado, Some(joana));
}
