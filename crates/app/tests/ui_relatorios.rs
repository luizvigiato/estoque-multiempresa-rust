//! Tela Relatorios contra a API real em processo (um `#[test]` por binario): lista conforme as
//! permissoes, previa generica, exportacao CSV/PDF por um `Arquivos` falso (auditada), erros
//! de periodo no campo certo e troca de filial limpando a previa.
mod comum;

use app::{
    AppWindow, ErroCampo, ItensUi, RelatoriosUi, Tela,
    config::Config,
    telas::{documentos::Arquivos, relatorios, shell},
};
use comum::transferencias::{EMAIL, SENHA, cenario, ocioso, selecionar_filial};
use dominio::{
    auth::PedidoLogin,
    permissoes::Permissao,
    relatorios::{FiltroRelatorio, TipoRelatorio},
};
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

/// `salvar_como` anota o nome sugerido e devolve o destino da vez.
struct ArquivosFalsos {
    destino: Mutex<PathBuf>,
    nomes: Mutex<Vec<String>>,
}

impl Arquivos for ArquivosFalsos {
    fn escolher(&self) -> Option<PathBuf> {
        None
    }
    fn salvar_como(&self, nome: &str) -> Option<PathBuf> {
        self.nomes.lock().unwrap().push(nome.to_owned());
        Some(self.destino.lock().unwrap().clone())
    }
}

fn indice(t: TipoRelatorio) -> i32 {
    i32::try_from(relatorios::TIPOS.iter().position(|x| *x == t).unwrap()).unwrap()
}

fn erro(j: &AppWindow) -> (String, String) {
    let e = j.global::<ErroCampo>();
    (e.get_campo().into(), e.get_chave().into())
}

async fn exportados(pool: &PgPool, tipo: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM auditoria \
         WHERE acao = 'exportar' AND entidade = 'relatorio' AND entidade_id = $1",
    )
    .bind(tipo)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Todo codigo de coluna que a API emite tem traducao no app (`relatorios::COLUNAS`).
async fn colunas_conhecidas(pool: &PgPool, url: &str, matriz: Uuid) {
    let emp: Uuid = sqlx::query_scalar("SELECT empresa_id FROM filial WHERE id = $1")
        .bind(matriz)
        .fetch_one(pool)
        .await
        .unwrap();
    let todas: Vec<String> = Permissao::todas()
        .iter()
        .map(|p| {
            serde_json::to_value(p)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    let todas: Vec<&str> = todas.iter().map(String::as_str).collect();
    comum::criar_usuario_teste(pool, emp, "adm@x.com", SENHA, &todas, None).await;
    let anonimo = app::cliente::Cliente::novo(url);
    let token = anonimo
        .login(&PedidoLogin {
            cnpj: comum::CNPJ.into(),
            email: "adm@x.com".into(),
            senha: SENHA.into(),
        })
        .await
        .unwrap()
        .token;
    let c = anonimo.com_token(token).com_filial(Some(matriz));
    let produto: Uuid = sqlx::query_scalar("SELECT id FROM produto WHERE codigo = 'P-1'")
        .fetch_one(pool)
        .await
        .unwrap();
    let hoje = chrono::Local::now().date_naive();
    let f = FiltroRelatorio {
        de: Some(hoje - chrono::Days::new(30)),
        ate: Some(hoje),
        produto_id: Some(produto),
        ..Default::default()
    };
    for tipo in relatorios::TIPOS {
        let t = c.relatorio(tipo, &f).await.unwrap();
        for col in t.colunas {
            assert!(
                relatorios::COLUNAS.contains(&col.codigo.as_str()),
                "{tipo:?}: {}",
                col.codigo
            );
        }
    }
}

#[sqlx::test(migrations = "../api/migrations")]
async fn relatorios_previa_e_exportacao(pool: PgPool) {
    let c = cenario(pool.clone()).await;
    let usuario: Uuid = sqlx::query_scalar("SELECT id FROM usuario WHERE email = $1")
        .bind(EMAIL)
        .fetch_one(&pool)
        .await
        .unwrap();
    let emp: Uuid = sqlx::query_scalar("SELECT empresa_id FROM usuario WHERE id = $1")
        .bind(usuario)
        .fetch_one(&pool)
        .await
        .unwrap();
    // relatorio.ver so na Matriz; produto.ver na Matriz e na Loja Norte; sem auditoria.ver.
    comum::adicionar_atribuicao(&pool, emp, usuario, &["relatorio.ver"], Some(c.matriz)).await;
    colunas_conhecidas(&pool, &c.url, c.matriz).await;
    sqlx::query(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio, ativo) \
         VALUES ($1, 'X-9', 'Inativo', 'UN', 'nenhum', false)",
    )
    .bind(emp)
    .execute(&pool)
    .await
    .unwrap();
    let url = c.url.clone();
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("posicao.csv");
    let pdf = dir.path().join("posicao.pdf");
    let arquivos = Arc::new(ArquivosFalsos {
        destino: Mutex::new(csv.clone()),
        nomes: Mutex::new(Vec::new()),
    });
    let a = arquivos;
    let (csv2, pdf2) = (csv, pdf);

    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        i_slint_backend_testing::init_integration_test_with_system_time();
        let j = comum::nova_janela();
        j.window().set_size(slint::LogicalSize::new(1200.0, 1200.0));
        shell::conectar_com_arquivos(
            &j,
            rt.handle().clone(),
            Some(Config {
                url_api: url,
                ..Config::default()
            }),
            dir.path().join("c.json"),
            a.clone(),
        );
        let r = j.global::<RelatoriosUi>();
        j.invoke_entrar(comum::CNPJ.into(), EMAIL.into(), SENHA.into());
        ocioso(&j);
        selecionar_filial(&j, "Matriz");
        assert!(j.get_itens_menu().iter().any(|t| t == Tela::Relatorios));
        j.invoke_navegar(Tela::Relatorios);
        ocioso(&j);

        // Sem auditoria.ver global: a trilha de auditoria nao aparece; o resto sim.
        let tipos: Vec<i32> = r.get_tipos().iter().collect();
        assert_eq!(tipos, [0, 1, 2, 3, 4, 5]);
        assert!(!tipos.contains(&indice(TipoRelatorio::Auditoria)));
        assert!(r.get_pode_todas(), "produto.ver em duas filiais");

        // Previa da posicao de estoque: colunas pelo codigo, numericas a direita.
        r.invoke_selecionar(indice(TipoRelatorio::PosicaoEstoque));
        r.invoke_gerar();
        ocioso(&j);
        assert!(r.get_tem_previa());
        let colunas: Vec<_> = r.get_colunas().iter().collect();
        assert_eq!(colunas.len(), 7);
        assert_eq!(colunas[4].codigo, "quantidade");
        assert!(colunas[4].direita && !colunas[2].direita);
        assert_eq!(r.get_linhas().row_count(), 3);
        assert_eq!(r.get_total_linhas(), 3);
        let totais: Vec<_> = r.get_totais().iter().collect();
        assert_eq!(totais.len(), 1);
        assert!(r.get_filtros().contains("Matriz"));
        // Leitor de tela: "coluna: valor; ..." pelos rotulos da API.
        let rotulo = r.get_linhas().row_data(0).unwrap().rotulo;
        assert!(
            rotulo.contains("Código: ") && rotulo.contains("; "),
            "{rotulo}"
        );

        // Exportar CSV: nome sugerido pela API, BOM, linha `exportar` na auditoria.
        r.invoke_exportar(0);
        ocioso(&j);
        assert_eq!(j.get_aviso(), "RELATORIO_EXPORTADO");
        let bytes = std::fs::read(&csv2).unwrap();
        assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        assert!(String::from_utf8_lossy(&bytes).contains("P-1"));
        {
            let nomes = a.nomes.lock().unwrap();
            assert!(nomes[0].starts_with("posicao_estoque-"));
            let ext = std::path::Path::new(&nomes[0]).extension();
            assert_eq!(ext.and_then(|e| e.to_str()), Some("csv"));
        }
        // PDF.
        *a.destino.lock().unwrap() = pdf2.clone();
        r.invoke_exportar(1);
        ocioso(&j);
        assert!(std::fs::read(&pdf2).unwrap().starts_with(b"%PDF"));

        // Trocar de filial limpa a previa.
        selecionar_filial(&j, "Loja Norte");
        assert!(!r.get_tem_previa());
        assert_eq!(r.get_linhas().row_count(), 0);
        // Na Loja Norte nao ha relatorio.ver: o menu volta ao Inicio.
        assert_eq!(j.get_tela_atual(), Tela::Inicio);
        selecionar_filial(&j, "Matriz");
        j.invoke_navegar(Tela::Relatorios);
        ocioso(&j);

        // Historico: a busca de produto inclui os inativos.
        r.invoke_selecionar(indice(TipoRelatorio::HistoricoProduto));
        ocioso(&j);
        let opcoes: Vec<_> = j.global::<ItensUi>().get_opcoes_produto().iter().collect();
        assert!(opcoes.iter().any(|o| o.starts_with("X-9")), "{opcoes:?}");

        // Periodo: erros no campo certo, antes de chamar a API.
        r.invoke_selecionar(indice(TipoRelatorio::Movimentacoes));
        assert!(!r.get_tem_previa(), "outro relatorio comeca sem previa");
        r.set_de("01/12/2026".into());
        r.set_ate(String::new().into());
        r.invoke_gerar();
        assert_eq!(erro(&j), ("ate".into(), "OBRIGATORIO".into()));
        r.set_ate("30/11/2026".into());
        r.invoke_gerar();
        assert_eq!(erro(&j), ("ate".into(), "PERIODO_INVALIDO".into()));
        r.set_de("31/02/2026".into());
        r.invoke_gerar();
        assert_eq!(erro(&j), ("de".into(), "DATA_INVALIDA".into()));
        r.set_de("01/01/2025".into());
        r.set_ate("31/12/2026".into());
        r.invoke_exportar(0);
        assert_eq!(erro(&j), ("de".into(), "PERIODO_LONGO".into()));
        // Periodo valido: gera.
        r.set_de("01/12/2026".into());
        r.invoke_gerar();
        ocioso(&j);
        assert_eq!(erro(&j).0, "");
        assert!(r.get_tem_previa());
        assert_eq!(r.get_colunas().row_count(), 10);

        // Sair da tela esquece a previa.
        j.invoke_navegar(Tela::Inicio);
        ocioso(&j);
        assert!(!r.get_tem_previa());
        assert_eq!(r.get_linhas().row_count(), 0);
    })
    .await
    .unwrap();
    assert_eq!(exportados(&pool, "posicao_estoque").await, 2);
    assert_eq!(exportados(&pool, "movimentacoes").await, 0);
}
