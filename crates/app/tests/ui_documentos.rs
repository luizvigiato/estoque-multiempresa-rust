//! Documentos de fornecedor e anexos de nota contra a API real em processo (um `#[test]` por
//! binario), com a selecao e a gravacao de arquivo por um `Arquivos` falso.
mod comum;

use app::{
    AppWindow, DocumentosUi, ErroCampo, NotasUi, ParceirosUi, Tela, cliente::Cliente,
    config::Config, telas::documentos::Arquivos, telas::shell,
};
use chrono::{Days, Local};
use comum::{adicionar_atribuicao, criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use dominio::{
    auth::PedidoLogin,
    estoque::{ItemNotaEntrada, NotaEntrada, TipoNota},
};
use rust_decimal_macros::dec;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

const SENHA: &str = "senha-segura-123";
const PDF: &[u8] = b"%PDF-1.4\n%teste de documento\n%%EOF\n";

/// `escolher` devolve o arquivo da vez; `salvar_como` anota o nome sugerido e grava em `destino`.
struct ArquivosFalsos {
    escolhido: Mutex<Option<PathBuf>>,
    destino: PathBuf,
    nomes: Mutex<Vec<String>>,
}

impl Arquivos for ArquivosFalsos {
    fn escolher(&self) -> Option<PathBuf> {
        self.escolhido.lock().unwrap().clone()
    }
    fn salvar_como(&self, nome: &str) -> Option<PathBuf> {
        self.nomes.lock().unwrap().push(nome.to_owned());
        Some(self.destino.clone())
    }
}

fn ocioso(j: &AppWindow) {
    esperar(j, |j| {
        !j.get_ocupado() && !j.get_carregando() && !j.global::<NotasUi>().get_detalhe_carregando()
    });
}

fn dia(d: chrono::NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn envia_baixa_e_remove_documento(pool: PgPool) {
    let (emp, filial) = criar_empresa_teste(&pool, "11222333000181").await;
    let adm = criar_usuario_teste(
        &pool,
        emp,
        "adm@x.com",
        SENHA,
        &["produto.ver", "fornecedor.ver", "fornecedor.editar"],
        None,
    )
    .await;
    adicionar_atribuicao(&pool, emp, adm, &["estoque.entrada"], Some(filial)).await;
    criar_usuario_teste(
        &pool,
        emp,
        "leitor@x.com",
        SENHA,
        &["produto.ver", "fornecedor.ver"],
        None,
    )
    .await;
    let produto: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, 'P-1', 'Parafuso', 'UN', 'nenhum') RETURNING id",
    )
    .bind(emp)
    .fetch_one(&pool)
    .await
    .unwrap();
    let fornecedor: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, \
                               situacao_fornecedor) \
         VALUES ($1, '11444777000161', 'cnpj', 'Ferragens Silva', true, 'ativo') RETURNING id",
    )
    .bind(emp)
    .fetch_one(&pool)
    .await
    .unwrap();
    let url = subir_api(pool).await;
    let anonimo = Cliente::novo(&url);
    let token = anonimo
        .login(&PedidoLogin {
            cnpj: comum::CNPJ.into(),
            email: "adm@x.com".into(),
            senha: SENHA.into(),
        })
        .await
        .unwrap()
        .token;
    anonimo
        .com_token(token)
        .com_filial(Some(filial))
        .criar_nota(&NotaEntrada {
            tipo: TipoNota::Entrada,
            numero: "10".into(),
            serie: "1".into(),
            chave: None,
            emissao: "2026-12-01".parse().unwrap(),
            parceiro_id: fornecedor,
            observacao: None,
            conferencia: Some(comum::conferencia()),
            itens: vec![ItemNotaEntrada {
                produto_id: produto,
                quantidade: dec!(1),
                valor_unitario: dec!(2),
                lote: None,
                lote_id: None,
                series: Vec::new(),
            }],
        })
        .await
        .unwrap();

    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("certidao.pdf");
        std::fs::write(&pdf, PDF).unwrap();
        // Esparso: passa de 10 MB sem ocupar disco (o app olha o tamanho antes de ler).
        let grande = dir.path().join("grande.pdf");
        std::fs::File::create(&grande)
            .unwrap()
            .set_len(10 * 1024 * 1024 + 1)
            .unwrap();
        let arquivos = Arc::new(ArquivosFalsos {
            escolhido: Mutex::new(None),
            destino: dir.path().join("baixado.pdf"),
            nomes: Mutex::new(Vec::new()),
        });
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
            arquivos.clone(),
        );
        let d = j.global::<DocumentosUi>();
        let pa = j.global::<ParceirosUi>();
        let erro = j.global::<ErroCampo>();
        let escolher = |p: &PathBuf| *arquivos.escolhido.lock().unwrap() = Some(p.clone());
        j.invoke_entrar(comum::CNPJ.into(), "adm@x.com".into(), SENHA.into());
        ocioso(&j);
        let matriz = j.get_filiais().iter().position(|f| f == "Matriz").unwrap();
        let matriz = i32::try_from(matriz).unwrap();
        j.set_filial_indice(matriz);
        j.invoke_selecionar_filial(matriz);
        ocioso(&j);

        // Aba Documentos do fornecedor: vazia, com Enviar e Remover.
        j.invoke_navegar(Tela::Parceiros);
        ocioso(&j);
        pa.invoke_abrir_detalhe(0);
        ocioso(&j);
        pa.set_aba(4);
        assert!(d.get_pode_ver() && d.get_pode_enviar() && d.get_pode_remover());
        assert_eq!(d.get_linhas().row_count(), 0);

        // Arquivo de mais de 10 MB: recusado no app, antes de ler e de enviar, e esquece o
        // escolhido antes (Enviar nao manda o arquivo velho).
        d.invoke_novo_envio();
        assert!(d.get_envio_aberto());
        assert_eq!(d.get_tipo(), 0, "fornecedor: certidao");
        escolher(&pdf);
        d.invoke_escolher_arquivo();
        ocioso(&j);
        assert_eq!(d.get_arquivo(), "certidao.pdf");
        escolher(&grande);
        d.invoke_escolher_arquivo();
        ocioso(&j);
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("arquivo", "ARQUIVO_GRANDE_DEMAIS")
        );
        assert_eq!(d.get_arquivo(), "");
        d.invoke_enviar();
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("arquivo", "OBRIGATORIO")
        );

        // Validade invalida; depois envia com validade em 10 dias.
        escolher(&pdf);
        d.invoke_escolher_arquivo();
        ocioso(&j);
        assert_eq!(d.get_arquivo(), "certidao.pdf");
        assert_eq!(d.get_arquivo_tamanho(), "35 bytes");
        d.set_validade("31/02/2026".into());
        d.invoke_enviar();
        assert_eq!(erro.get_campo(), "validade");
        let validade = Local::now().date_naive() + Days::new(10);
        d.set_validade(dia(validade).into());
        d.invoke_enviar();
        ocioso(&j);
        assert!(!d.get_envio_aberto(), "aviso: {}", j.get_aviso());
        assert_eq!(j.get_aviso(), "DOCUMENTO_ENVIADO");
        let linhas: Vec<_> = d.get_linhas().iter().collect();
        assert_eq!(linhas.len(), 1);
        let l = &linhas[0];
        assert_eq!(
            (l.tipo.as_str(), l.nome.as_str(), l.tamanho.as_str()),
            ("certidao", "certidao.pdf", "35 bytes")
        );
        assert_eq!(
            (l.validade.as_str(), l.dias, l.vencimento),
            (dia(validade).as_str(), 10, 2)
        );
        assert_eq!(l.enviado_por, "adm@x.com");

        // Baixar: o nome sugerido e o do documento; os bytes gravados conferem.
        d.invoke_baixar(l.id.clone());
        ocioso(&j);
        assert_eq!(*arquivos.nomes.lock().unwrap(), ["certidao.pdf"]);
        assert_eq!(std::fs::read(&arquivos.destino).unwrap(), PDF);
        assert_eq!(j.get_aviso(), "DOCUMENTO_BAIXADO");

        // Remover pede confirmacao.
        d.invoke_pedir_remocao(l.id.clone(), l.nome.clone());
        assert!(d.get_remocao_aberta());
        d.invoke_remover();
        ocioso(&j);
        assert!(!d.get_remocao_aberta());
        assert_eq!(d.get_linhas().row_count(), 0);
        assert_eq!(j.get_aviso(), "DOCUMENTO_REMOVIDO");

        // Anexo da nota de entrada: tipo padrao XML da NF-e.
        let n = j.global::<NotasUi>();
        pa.invoke_fechar_detalhe();
        j.invoke_navegar(Tela::Notas);
        ocioso(&j);
        n.set_selecionada(0);
        n.invoke_abrir_detalhe();
        ocioso(&j);
        assert!(d.get_pode_ver() && d.get_pode_enviar() && d.get_pode_remover());
        assert_eq!(d.get_linhas().row_count(), 0);
        d.invoke_novo_envio();
        assert_eq!(d.get_tipo(), 2, "nota: xml_nfe");
        assert_eq!(d.get_arquivo(), "", "novo envio esquece o arquivo anterior");
        d.invoke_enviar();
        assert_eq!(erro.get_campo(), "arquivo");
        d.invoke_escolher_arquivo();
        ocioso(&j);
        d.invoke_enviar();
        ocioso(&j);
        let linhas: Vec<_> = d.get_linhas().iter().collect();
        assert_eq!(linhas.len(), 1, "aviso: {}", j.get_aviso());
        assert_eq!(
            (linhas[0].tipo.as_str(), linhas[0].vencimento),
            ("xml_nfe", 0)
        );
        n.set_detalhe_aberto(false);

        // Sem `fornecedor.editar`: ve a lista, sem Enviar nem Remover.
        j.invoke_sair();
        j.invoke_entrar(comum::CNPJ.into(), "leitor@x.com".into(), SENHA.into());
        ocioso(&j);
        j.invoke_navegar(Tela::Parceiros);
        ocioso(&j);
        pa.invoke_abrir_detalhe(0);
        ocioso(&j);
        assert!(d.get_pode_ver() && !d.get_pode_enviar() && !d.get_pode_remover());
        assert_eq!(d.get_linhas().row_count(), 0);
    })
    .await
    .unwrap();
}
