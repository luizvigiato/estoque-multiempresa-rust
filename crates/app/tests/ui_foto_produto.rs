//! Foto do produto no dialogo de edicao contra a API real em processo (um `#[test]` por
//! binario), com a selecao de arquivo por um `Arquivos` falso.
mod comum;

use app::{
    AppWindow, ErroCampo, ProdutosUi, Tela, config::Config, telas::documentos::Arquivos,
    telas::shell,
};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const SENHA: &str = "senha-segura-123";

struct ArquivoEscolhido(Mutex<Option<PathBuf>>);

impl Arquivos for ArquivoEscolhido {
    fn escolher(&self) -> Option<PathBuf> {
        self.0.lock().unwrap().clone()
    }
    fn salvar_como(&self, _: &str) -> Option<PathBuf> {
        None
    }
}

fn ocioso(j: &AppWindow) {
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

fn imagem(j: &AppWindow, rotulo: &str) -> usize {
    ElementHandle::find_by_accessible_label(j, rotulo)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Image))
        .count()
}

fn botoes(j: &AppWindow, rotulo: &str) -> usize {
    ElementHandle::find_by_accessible_label(j, rotulo)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .count()
}

async fn auditados(pool: &PgPool, acao: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM auditoria WHERE acao = $1 AND entidade = 'documento'")
        .bind(acao)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn envia_troca_e_remove_foto(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, comum::CNPJ).await;
    criar_usuario_teste(
        &pool,
        emp,
        "adm@x.com",
        SENHA,
        &["produto.ver", "produto.editar"],
        None,
    )
    .await;
    let produto: Uuid = sqlx::query_scalar(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, 'P-1', 'Parafuso', 'UN', 'nenhum') RETURNING id",
    )
    .bind(emp)
    .fetch_one(&pool)
    .await
    .unwrap();
    let url = subir_api(pool.clone()).await;

    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("foto.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([200, 30, 30, 255]))
            .save(&png)
            .unwrap();
        // Extensao de imagem, conteudo PDF: o app recusa antes de enviar.
        let falsa = dir.path().join("falsa.png");
        std::fs::write(&falsa, b"%PDF-1.4\n%%EOF\n").unwrap();
        let grande = dir.path().join("grande.png");
        std::fs::File::create(&grande)
            .unwrap()
            .set_len(2 * 1024 * 1024 + 1)
            .unwrap();
        let arquivos = Arc::new(ArquivoEscolhido(Mutex::new(None)));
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
            arquivos.clone(),
        );
        let escolher = |p: &PathBuf| *arquivos.0.lock().unwrap() = Some(p.clone());
        let pr = j.global::<ProdutosUi>();
        let erro = j.global::<ErroCampo>();
        j.invoke_entrar(comum::CNPJ.into(), "adm@x.com".into(), SENHA.into());
        ocioso(&j);
        j.invoke_navegar(Tela::Produtos);
        ocioso(&j);
        let abrir = || {
            pr.invoke_editar(pr.get_linhas().row_data(0).unwrap());
            ocioso(&j);
        };

        // Sem foto: marcador acessivel e "Enviar foto".
        abrir();
        assert!(!pr.get_tem_foto());
        assert_eq!(imagem(&j, "Produto sem foto"), 1);
        assert_eq!(botoes(&j, "Enviar foto"), 1);
        assert_eq!(botoes(&j, "Remover foto"), 0);

        // Conteudo que nao e imagem e arquivo grande: recusados no app, nada enviado.
        escolher(&falsa);
        pr.invoke_trocar_foto();
        ocioso(&j);
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("arquivo", "DADOS_INVALIDOS")
        );
        escolher(&grande);
        pr.invoke_trocar_foto();
        ocioso(&j);
        assert_eq!(erro.get_chave(), "ARQUIVO_GRANDE_DEMAIS");
        assert!(!pr.get_tem_foto());

        // PNG: enviada e mostrada.
        escolher(&png);
        pr.invoke_trocar_foto();
        ocioso(&j);
        assert!(pr.get_tem_foto());
        let tamanho = pr.get_foto().size();
        assert_eq!((tamanho.width, tamanho.height), (3, 2));
        assert_eq!(imagem(&j, "Foto do produto Parafuso"), 1);
        assert_eq!(botoes(&j, "Trocar foto"), 1);

        // Reaberto: a foto vem da API.
        pr.set_dialogo_aberto(false);
        abrir();
        assert!(pr.get_tem_foto());
        assert_eq!(pr.get_foto().size().width, 3);

        // Trocar: a API remove a anterior.
        pr.invoke_trocar_foto();
        ocioso(&j);
        assert!(pr.get_tem_foto());

        // Remover pede confirmacao na mesma linha.
        pr.set_removendo_foto(true);
        assert_eq!(botoes(&j, "Remover"), 1);
        pr.invoke_remover_foto();
        ocioso(&j);
        assert!(!pr.get_tem_foto() && !pr.get_removendo_foto());
        assert_eq!(pr.get_foto().size().width, 0);
        assert_eq!(imagem(&j, "Produto sem foto"), 1);
    })
    .await
    .unwrap();

    // Duas enviadas (a segunda trocou a primeira) e a ultima removida, tudo auditado.
    assert_eq!(auditados(&pool, "criar").await, 2);
    assert_eq!(auditados(&pool, "excluir").await, 2);
    let ativas: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM documento WHERE entidade = 'produto' \
         AND entidade_id = $1 AND removido_em IS NULL",
    )
    .bind(produto)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ativas, 0);
}
