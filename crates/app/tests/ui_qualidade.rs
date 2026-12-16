//! Qualidade de fornecedores contra a API real em processo (um `#[test]` por binario):
//! conferencia no editor da nota de entrada, aba Qualidade com historico e avaliacao, e a
//! configuracao da qualidade na tela Empresa.
mod comum;

use app::{
    AppWindow, EmpresaUi, ErroCampo, ItensUi, NotasUi, ParceirosUi, Tela, config::Config,
    telas::shell,
};
use chrono::{Days, Local};
use comum::{adicionar_atribuicao, criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

const SENHA: &str = "senha-segura-123";

fn ocioso(j: &AppWindow) {
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

fn dia(d: chrono::NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn conferencia_e_avaliacao_mudam_classe(pool: PgPool) {
    let (emp, filial) = criar_empresa_teste(&pool, "11222333000181").await;
    let usuario = criar_usuario_teste(
        &pool,
        emp,
        "adm@x.com",
        SENHA,
        &[
            "produto.ver",
            "fornecedor.ver",
            "fornecedor.editar",
            "empresa.editar",
        ],
        None,
    )
    .await;
    adicionar_atribuicao(&pool, emp, usuario, &["estoque.entrada"], Some(filial)).await;
    sqlx::query(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, 'P-1', 'Parafuso', 'UN', 'nenhum')",
    )
    .bind(emp)
    .execute(&pool)
    .await
    .unwrap();
    // Ativo com prazo de 5 dias; o bloqueado nao aparece no editor da nota de entrada.
    for (doc, nome, situacao) in [
        ("11444777000161", "Ferragens Silva", "ativo"),
        ("45723174000110", "Bloqueada Ltda", "bloqueado"),
    ] {
        sqlx::query(
            "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, \
                                   situacao_fornecedor, motivo_bloqueio, prazo_entrega_dias) \
             VALUES ($1, $2, 'cnpj', $3, true, $4, \
                     CASE $4 WHEN 'bloqueado' THEN 'Teste' END, 5)",
        )
        .bind(emp)
        .bind(doc)
        .bind(nome)
        .bind(situacao)
        .execute(&pool)
        .await
        .unwrap();
    }
    let url = subir_api(pool).await;

    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        i_slint_backend_testing::init_integration_test_with_system_time();
        let j = comum::nova_janela();
        j.window().set_size(slint::LogicalSize::new(1200.0, 2400.0));
        shell::conectar(
            &j,
            rt.handle().clone(),
            Some(Config {
                url_api: url,
                ..Config::default()
            }),
            dir.path().join("c.json"),
        );
        let n = j.global::<NotasUi>();
        let pa = j.global::<ParceirosUi>();
        let erro = j.global::<ErroCampo>();
        j.invoke_entrar(comum::CNPJ.into(), "adm@x.com".into(), SENHA.into());
        ocioso(&j);
        let matriz = j.get_filiais().iter().position(|f| f == "Matriz").unwrap();
        let matriz = i32::try_from(matriz).unwrap();
        j.set_filial_indice(matriz);
        j.invoke_selecionar_filial(matriz);
        ocioso(&j);

        // Editor: so o fornecedor ativo; prevista = emissao + 5 dias, recalculada.
        j.invoke_navegar(Tela::Notas);
        ocioso(&j);
        n.invoke_nova(true);
        ocioso(&j);
        let hoje = Local::now().date_naive();
        let emissao = hoje - Days::new(10);
        let opcoes: Vec<String> = n.get_opcoes_parceiro().iter().map(Into::into).collect();
        assert_eq!(opcoes.len(), 1, "{opcoes:?}");
        assert!(opcoes[0].starts_with("Ferragens Silva"));
        assert_eq!(n.get_conf_recebida(), dia(hoje));
        assert_eq!(
            n.get_conf_prevista(),
            dia(hoje),
            "sem fornecedor: a emissao"
        );
        assert!(n.get_conf_conforme() && n.get_conf_sem_avaria());
        n.set_parceiro(0);
        n.invoke_sugerir_prevista();
        assert_eq!(n.get_conf_prevista(), dia(hoje + Days::new(5)));
        n.set_emissao(dia(emissao).into());
        n.invoke_sugerir_prevista();
        assert_eq!(n.get_conf_prevista(), dia(emissao + Days::new(5)));
        // Editada pelo usuario, a prevista nao e mais recalculada.
        let campos: Vec<_> = ElementHandle::find_by_accessible_label(&j, "Entrega prevista")
            .filter(|e| e.accessible_role() == Some(AccessibleRole::TextInput))
            .collect();
        assert_eq!(campos.len(), 1);
        campos[0].set_accessible_value(dia(emissao + Days::new(6)));
        assert!(n.get_conf_prevista_editada());
        n.set_emissao(dia(emissao - Days::new(1)).into());
        n.invoke_sugerir_prevista();
        n.set_parceiro(0);
        n.invoke_sugerir_prevista();
        n.set_emissao(dia(emissao).into());
        n.invoke_sugerir_prevista();
        assert_eq!(n.get_conf_prevista(), dia(emissao + Days::new(6)));
        n.set_numero("100".into());
        n.set_serie("1".into());
        let it = j.global::<ItensUi>();
        it.set_busca_produto("P-1".into());
        it.invoke_buscar_produto();
        ocioso(&j);
        it.set_produto(0);
        it.invoke_adicionar_item();
        ocioso(&j);
        let itens = it.get_itens();
        let mut item = itens.row_data(0).unwrap();
        item.quantidade = "10".into();
        item.valor = "2".into();
        itens.set_row_data(0, item);
        it.invoke_item_editado();

        // Erros de conferencia apontam o campo.
        n.set_conf_recebida(dia(emissao - Days::new(1)).into());
        n.invoke_registrar();
        assert_eq!(erro.get_campo(), "conferencia.data_recebida");
        n.set_conf_recebida(dia(hoje).into());
        n.set_conf_observacao("x".repeat(1001).into());
        n.invoke_registrar();
        assert_eq!(erro.get_campo(), "conferencia.observacao");
        // Recebida hoje, prevista ha 4 dias: atrasada. Avaria marcada: nota 33,33.
        n.set_conf_observacao("Duas caixas amassadas".into());
        n.set_conf_sem_avaria(false);
        n.invoke_registrar();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "NOTA_REGISTRADA");

        // Detalhe da nota mostra a conferencia.
        n.set_selecionada(0);
        n.invoke_abrir_detalhe();
        esperar(&j, |j| !j.global::<NotasUi>().get_detalhe_carregando());
        let d = n.get_detalhe();
        assert!(d.com_conferencia);
        assert_eq!(d.conf_prevista, dia(emissao + Days::new(6)));
        assert!(!d.conf_no_prazo && d.conf_conforme && !d.conf_sem_avaria);
        assert_eq!(d.conf_nota, "33,33");
        assert_eq!(d.conf_observacao, "Duas caixas amassadas");
        n.set_detalhe_aberto(false);

        // Aba Qualidade: so a nota automatica (33,33), classe C, sugerir bloqueio.
        j.invoke_navegar(Tela::Parceiros);
        ocioso(&j);
        let i = pa
            .get_linhas()
            .iter()
            .position(|l| l.nome == "Ferragens Silva")
            .unwrap();
        assert_eq!(pa.get_linhas().row_data(i).unwrap().classe, "C");
        pa.invoke_abrir_detalhe(i32::try_from(i).unwrap());
        ocioso(&j);
        pa.set_aba(3);
        let q = pa.get_qualidade();
        assert!(q.carregada);
        assert_eq!(
            (q.nota.as_str(), q.classe.as_str(), q.automatica.as_str()),
            ("33,33", "C", "33,33")
        );
        assert_eq!(
            (q.manual.as_str(), q.conferencias, q.avaliacoes),
            ("", 1, 0)
        );
        assert!(q.sugerir_bloqueio);
        let barras: Vec<_> = pa.get_historico().iter().collect();
        assert_eq!(barras.len(), 12);
        assert!(barras[..11].iter().all(|b| b.vazia));
        assert_eq!(
            (barras[11].valor.as_str(), barras[11].classe.as_str()),
            ("33,33", "C")
        );
        assert!(barras[11].atual);

        // Nova avaliacao: sem notas, erro no campo; 5/5/5 vale 100 e a final sobe.
        pa.invoke_nova_avaliacao();
        assert!(pa.get_avaliacao_aberta());
        pa.invoke_avaliar();
        assert_eq!(erro.get_campo(), "preco");
        pa.set_av_preco(5);
        pa.set_av_atendimento(5);
        pa.set_av_documentacao(5);
        pa.set_av_comentario("Atendimento excelente".into());
        pa.invoke_avaliar();
        ocioso(&j);
        assert!(!pa.get_avaliacao_aberta());
        assert_eq!(j.get_aviso(), "SALVO");
        // 33,33 * 60% + 100 * 40% = 60,00: classe B.
        let q = pa.get_qualidade();
        assert_eq!(
            (q.nota.as_str(), q.classe.as_str(), q.manual.as_str()),
            ("60,00", "B", "100,00")
        );
        assert!(!q.sugerir_bloqueio);
        let av: Vec<_> = pa.get_avaliacoes().iter().collect();
        assert_eq!(av.len(), 1);
        assert_eq!(
            (av[0].nota.as_str(), av[0].avaliador.as_str(), av[0].preco),
            ("100,00", "adm@x.com", 5)
        );
        assert_eq!(pa.get_linhas().row_data(i).unwrap().classe, "B");

        // Empresa: configuracao com os padroes, erro por campo e gravacao.
        let e = j.global::<EmpresaUi>();
        pa.invoke_fechar_detalhe();
        j.invoke_navegar(Tela::Empresa);
        ocioso(&j);
        assert!(e.get_q_carregada());
        assert_eq!(
            (e.get_q_peso().as_str(), e.get_q_janela().as_str()),
            ("60", "12")
        );
        assert_eq!(
            (
                e.get_q_limite_a().as_str(),
                e.get_q_limite_b().as_str(),
                e.get_q_limite_alerta().as_str()
            ),
            ("80", "60", "50")
        );
        e.set_q_janela("37".into());
        e.invoke_salvar_qualidade();
        assert_eq!(erro.get_campo(), "janela_meses");
        e.set_q_janela("6".into());
        e.set_q_limite_b("85".into());
        e.invoke_salvar_qualidade();
        assert_eq!(erro.get_campo(), "limite_a");
        e.set_q_limite_a("60".into());
        e.set_q_limite_b("55,5".into());
        e.invoke_salvar_qualidade();
        ocioso(&j);
        assert_eq!(j.get_aviso(), "SALVO");
        assert_eq!(e.get_q_limite_b(), "55,5");

        // Com A a partir de 60 a nota 60,00 vira A: o limite novo vale na hora.
        j.invoke_navegar(Tela::Parceiros);
        ocioso(&j);
        assert_eq!(pa.get_linhas().row_data(i).unwrap().classe, "A");
    })
    .await
    .unwrap();
}
