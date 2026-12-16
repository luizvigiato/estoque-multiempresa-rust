//! Colaboradores contra a API real em processo (um `#[test]` por binario): cria, edita, mostra
//! e altera dados sensiveis e desliga; sem `rh.dados_sensiveis` o card some e o CPF fica
//! mascarado.
mod comum;

use app::{
    AppWindow, ColaboradoresUi, ErroCampo, LinhaColaborador, Tela, config::Config, telas::shell,
};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use i_slint_backend_testing::ElementHandle;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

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

fn linhas(j: &AppWindow) -> Vec<LinhaColaborador> {
    j.global::<ColaboradoresUi>().get_linhas().iter().collect()
}

fn indice(j: &AppWindow, nome: &str) -> i32 {
    let i = linhas(j).iter().position(|l| l.nome == nome).unwrap();
    i32::try_from(i).unwrap()
}

fn linha(j: &AppWindow, nome: &str) -> LinhaColaborador {
    linhas(j).into_iter().find(|l| l.nome == nome).unwrap()
}

fn visivel(j: &AppWindow, texto: &str) -> bool {
    ElementHandle::find_by_accessible_label(j, texto)
        .next()
        .is_some()
}

async fn contar(pool: &PgPool, acao: &str, entidade: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM auditoria WHERE acao = $1 AND entidade = $2")
        .bind(acao)
        .bind(entidade)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn cadastro_sensiveis_e_desligamento(pool: PgPool) {
    let (emp, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(
        &pool,
        emp,
        "rh@x.com",
        SENHA,
        &["rh.ver", "rh.editar", "rh.dados_sensiveis"],
        None,
    )
    .await;
    criar_usuario_teste(
        &pool,
        emp,
        "gestor@x.com",
        SENHA,
        &["rh.ver", "rh.editar"],
        Some(matriz),
    )
    .await;
    let url = subir_api(pool.clone()).await;

    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let j = iniciar(url, &dir, &rt);
        // Alta: o card e os dialogos ficam visiveis para `ElementHandle`.
        j.window().set_size(slint::PhysicalSize::new(1200, 2000));
        let c = j.global::<ColaboradoresUi>();
        let erro = j.global::<ErroCampo>();
        j.invoke_entrar(comum::CNPJ.into(), "rh@x.com".into(), SENHA.into());
        ocioso(&j);
        assert!(j.get_itens_menu().iter().any(|t| t == Tela::Colaboradores));
        j.invoke_navegar(Tela::Colaboradores);
        ocioso(&j);

        // Os colaboradores minimos dos usuarios: cadastro incompleto, sem lotacao.
        let l = linhas(&j);
        assert_eq!(l.len(), 2);
        assert!(l.iter().all(|l| l.incompleto && l.lotacao.is_empty()));
        assert!(visivel(&j, "Cadastro incompleto"));

        // Novo: validacao local antes de enviar.
        c.invoke_novo();
        assert!(c.get_detalhe_aberto() && c.get_id().is_empty());
        assert_eq!(
            c.get_opcoes_lotacao().row_count(),
            2,
            "sem lotacao + Matriz"
        );
        c.set_nome("Maria Souza".into());
        c.set_cpf("529.982.247-25".into());
        c.set_admissao("01/03/2024".into());
        c.set_tipo_contrato(0);
        c.invoke_salvar();
        assert_eq!(erro.get_campo(), "cargo");
        assert!(visivel(&j, "Campo obrigatório."));
        c.set_cargo("Analista".into());
        // Endereco parcial: ao sair do logradouro vazio, o erro aparece nele.
        c.set_cep("01310-100".into());
        c.invoke_validar_campo("endereco.logradouro".into());
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("endereco.logradouro", "OBRIGATORIO")
        );
        c.set_cep(String::new().into());
        c.set_lotacao(1);
        c.invoke_salvar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "SALVO");
        assert!(
            c.get_detalhe_aberto() && !c.get_id().is_empty(),
            "segue no salvo"
        );
        let maria = linha(&j, "Maria Souza");
        assert_eq!(maria.cpf, "***.982.247-**");
        assert_eq!(
            (maria.cargo.as_str(), maria.lotacao.as_str()),
            ("Analista", "Matriz")
        );
        assert!(!maria.incompleto && maria.situacao == 0);

        // Edita (CPF mascarado no campo = mantem).
        c.set_cargo("Analista sênior".into());
        c.invoke_salvar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "SALVO");
        assert_eq!(linha(&j, "Maria Souza").cargo, "Analista sênior");

        // Dados sensiveis: fechados ate pedir; cada abertura e auditada.
        assert!(c.get_pode_sensiveis() && !c.get_sensiveis_abertos());
        assert!(visivel(&j, "Dados sensíveis"), "aba");
        c.set_aba(2);
        assert!(visivel(&j, "Mostrar (o acesso fica registrado)"));
        c.invoke_mostrar_sensiveis();
        ocioso(&j);
        assert!(c.get_sensiveis_abertos());
        assert_eq!(c.get_s_cpf(), "529.982.247-25");
        c.invoke_editar_sensiveis();
        assert!(c.get_edicao_sensiveis());
        c.set_e_salario("-10".into());
        c.invoke_salvar_sensiveis();
        assert_eq!(erro.get_campo(), "salario");
        c.set_e_salario("4.500,50".into());
        c.set_e_rg("12.345.678-9".into());
        c.invoke_salvar_sensiveis();
        ocioso(&j);
        assert!(!c.get_edicao_sensiveis());
        assert_eq!(c.get_s_salario(), "R$ 4.500,50");
        c.invoke_editar_sensiveis();
        assert_eq!(c.get_e_salario(), "4500,5", "campo editavel, sem milhar");
        c.set_edicao_sensiveis(false);

        // Sair da aba esconde os valores (ver de novo = nova leitura auditada).
        c.invoke_ir_para_aba(0);
        assert!(!c.get_sensiveis_abertos() && c.get_s_cpf().is_empty());
        assert!(c.get_e_salario().is_empty());

        // Resposta do "Mostrar" que chega depois da troca de filial e descartada.
        c.invoke_ir_para_aba(2);
        c.invoke_mostrar_sensiveis();
        j.invoke_selecionar_filial(0);
        ocioso(&j);
        assert!(!c.get_sensiveis_abertos() && c.get_s_cpf().is_empty());

        // Fechar o detalhe esquece os valores.
        c.invoke_fechar_detalhe();
        assert!(!c.get_detalhe_aberto() && !c.get_sensiveis_abertos());
        assert!(c.get_s_cpf().is_empty() && c.get_s_salario().is_empty());
        assert!(c.get_e_salario().is_empty() && c.get_e_rg().is_empty());

        // Desligar a si mesmo: mensagem clara (o usuario vinculado seria desativado).
        c.invoke_abrir_detalhe(indice(&j, "Colaborador rh@x.com"));
        ocioso(&j);
        assert!(c.get_com_usuario());
        c.set_aba(1);
        let alvos: Vec<i32> = c.get_transicoes().iter().collect();
        assert_eq!(alvos, [1, 3], "afastar e desligar");
        c.invoke_pedir_situacao(3);
        assert!(c.get_situacao_aberta() && !c.get_data_desligamento().is_empty());
        assert!(visivel(&j, "Acesso ao sistema será revogado"));
        c.invoke_confirmar_situacao();
        ocioso(&j);
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("situacao", "DESLIGAR_A_SI")
        );
        c.set_situacao_aberta(false);
        c.invoke_fechar_detalhe();

        // Desligar Maria: data antes da admissao barrada; depois desligada.
        c.invoke_abrir_detalhe(indice(&j, "Maria Souza"));
        ocioso(&j);
        assert!(!c.get_com_usuario());
        c.set_aba(1);
        c.invoke_pedir_situacao(3);
        c.set_data_desligamento("01/01/2020".into());
        c.invoke_confirmar_situacao();
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("data_desligamento", "ANTES_DA_ADMISSAO")
        );
        c.set_data_desligamento("10/12/2026".into());
        c.invoke_confirmar_situacao();
        ocioso(&j);
        assert!(!c.get_situacao_aberta());
        assert_eq!(c.get_situacao(), 3);
        assert_eq!(c.get_desligamento(), "10/12/2026");
        let alvos: Vec<i32> = c.get_transicoes().iter().collect();
        assert_eq!(alvos, [0], "so readmitir");
        assert_eq!(linha(&j, "Maria Souza").situacao, 3);

        // Sem `rh.dados_sensiveis`: CPF mascarado e nenhum card.
        j.invoke_sair();
        ocioso(&j);
        j.invoke_entrar(comum::CNPJ.into(), "gestor@x.com".into(), SENHA.into());
        ocioso(&j);
        j.invoke_navegar(Tela::Colaboradores);
        ocioso(&j);
        let l = linhas(&j);
        assert_eq!(l.len(), 1, "so os lotados na Matriz");
        assert_eq!(l[0].cpf, "***.982.247-**");
        assert!(!c.get_pode_sensiveis());
        c.invoke_abrir_detalhe(0);
        ocioso(&j);
        assert!(c.get_pode_editar() && !c.get_cpf_editavel());
        assert_eq!(c.get_cpf(), "***.982.247-**");
        assert!(!visivel(&j, "Dados sensíveis"));
        assert_eq!(c.get_opcoes_lotacao().row_count(), 1, "so a Matriz");
    })
    .await
    .unwrap();

    // Duas leituras de sensiveis (salvar nao rele) e uma alteracao.
    assert_eq!(contar(&pool, "ver_sensivel", "colaborador").await, 2);
    assert_eq!(contar(&pool, "atualizar", "colaborador_sensivel").await, 1);
    let salario: String =
        sqlx::query_scalar("SELECT salario::text FROM colaborador WHERE nome = 'Maria Souza'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(salario, "4500.50");
}
