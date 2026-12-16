//! Detalhe do fornecedor contra a API real em processo (um `#[test]` por binario): situacao
//! com motivo, condicoes comerciais e produtos fornecidos.
mod comum;

use app::{
    AppWindow, ErroCampo, ItensUi, LinhaParceiro, ParceirosUi, Tela, config::Config, telas::shell,
};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use i_slint_backend_testing::ElementHandle;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-segura-123";

fn iniciar(url: String, dir: &tempfile::TempDir, rt: &tokio::runtime::Runtime) -> AppWindow {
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
    j
}

fn ocioso(j: &AppWindow) {
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

fn linhas(j: &AppWindow) -> Vec<LinhaParceiro> {
    j.global::<ParceirosUi>().get_linhas().iter().collect()
}

fn visivel(j: &AppWindow, texto: &str) -> bool {
    ElementHandle::find_by_accessible_label(j, texto)
        .next()
        .is_some()
}

async fn produto(pool: &PgPool, emp: Uuid, codigo: &str) {
    sqlx::query(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, $2, 'Produto ' || $2, 'UN', 'nenhum')",
    )
    .bind(emp)
    .bind(codigo)
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../api/migrations")]
async fn homologa_bloqueia_e_vincula_produtos(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(
        &pool,
        emp,
        "adm@x.com",
        SENHA,
        &[
            "produto.ver",
            "fornecedor.ver",
            "fornecedor.editar",
            "fornecedor.bloquear",
        ],
        None,
    )
    .await;
    produto(&pool, emp, "P-1").await;
    produto(&pool, emp, "P-2").await;
    let url = subir_api(pool).await;

    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let j = iniciar(url, &dir, &rt);
        // Alta: a aba e o dialogo ficam visiveis para `ElementHandle`.
        j.window().set_size(slint::PhysicalSize::new(1200, 1400));
        let pa = j.global::<ParceirosUi>();
        let erro = j.global::<ErroCampo>();
        j.invoke_entrar(comum::CNPJ.into(), "adm@x.com".into(), SENHA.into());
        ocioso(&j);
        j.invoke_navegar(Tela::Parceiros);
        ocioso(&j);

        // Fornecedor novo nasce em homologacao, sem classe.
        pa.invoke_novo();
        pa.set_nome("Ferragens Silva".into());
        pa.set_documento("11444777000161".into());
        pa.invoke_salvar();
        ocioso(&j);
        let l = linhas(&j);
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].situacao, l[0].classe.as_str()), (0, ""));
        assert!(visivel(&j, "Em homologação"));

        // Homologar: sem motivo.
        pa.invoke_abrir_detalhe(0);
        ocioso(&j);
        assert!(pa.get_detalhe_aberto());
        pa.set_aba(1);
        let alvos: Vec<i32> = pa.get_transicoes().iter().collect();
        assert_eq!(alvos, [1, 2], "homologar e bloquear");
        pa.invoke_pedir_situacao(1);
        assert!(pa.get_situacao_aberta() && !pa.get_exige_motivo());
        pa.invoke_confirmar_situacao();
        ocioso(&j);
        assert!(!pa.get_situacao_aberta());
        assert_eq!(pa.get_situacao(), 1);
        assert_eq!(linhas(&j)[0].situacao, 1);
        assert!(visivel(&j, "Ativo"));

        // Bloquear sem motivo: erro no campo; com motivo: bloqueado e motivo visivel.
        pa.invoke_pedir_situacao(2);
        assert!(pa.get_exige_motivo());
        pa.invoke_confirmar_situacao();
        ocioso(&j);
        assert_eq!(erro.get_campo(), "motivo");
        assert!(pa.get_situacao_aberta());
        pa.set_motivo("Atrasos recorrentes".into());
        pa.invoke_confirmar_situacao();
        ocioso(&j);
        assert!(!pa.get_situacao_aberta());
        assert_eq!(pa.get_situacao(), 2);
        assert_eq!(pa.get_motivo_bloqueio(), "Atrasos recorrentes");
        assert_eq!(linhas(&j)[0].situacao, 2);
        assert!(visivel(&j, "Bloqueado"));

        // Condicoes comerciais: prazo fora de 0-365 barrado no campo; valido salva.
        pa.set_aba(0);
        pa.set_prazo_entrega("400".into());
        pa.invoke_salvar();
        assert_eq!(erro.get_campo(), "prazo_entrega_dias");
        pa.set_prazo_entrega("5".into());
        pa.set_prazo_pagamento("30".into());
        pa.invoke_salvar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "SALVO");

        // Produtos: vincula 2, salva; ao reabrir o detalhe continuam la.
        pa.set_aba(2);
        let it = j.global::<ItensUi>();
        assert_eq!(it.get_opcoes_produto().row_count(), 2);
        it.set_produto(0);
        pa.invoke_adicionar_produto();
        it.set_produto(1);
        pa.invoke_adicionar_produto();
        it.set_produto(1);
        pa.invoke_adicionar_produto(); // repetido: ignorado
        assert_eq!(pa.get_produtos().row_count(), 2);
        assert!(pa.get_produtos_alterados());
        pa.invoke_salvar_produtos();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "SALVO");
        assert!(!pa.get_produtos_alterados());
        pa.invoke_fechar_detalhe();
        assert!(!pa.get_detalhe_aberto());
        pa.invoke_abrir_detalhe(0);
        ocioso(&j);
        let codigos: Vec<String> = pa.get_produtos().iter().map(|p| p.codigo.into()).collect();
        assert_eq!(codigos, ["P-1", "P-2"]);
        assert_eq!(
            (pa.get_prazo_entrega().as_str(), pa.get_situacao()),
            ("5", 2)
        );

        // Alteracao nao salva: voltar pede confirmacao antes de descartar.
        pa.set_nome("Outro nome".into());
        pa.invoke_fechar_detalhe();
        assert!(j.get_confirmar_descarte() && pa.get_detalhe_aberto());
        j.invoke_descartar_rascunho();
        assert!(!pa.get_detalhe_aberto());
        assert_eq!(linhas(&j)[0].nome, "Ferragens Silva");
    })
    .await
    .unwrap();
}
