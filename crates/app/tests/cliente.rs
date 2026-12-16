mod comum;

use app::cliente::{Cliente, ErroCliente};
use comum::{criar_empresa_teste, criar_usuario_teste};
use dominio::{auth::PedidoLogin, cadastros::FilialEntrada, erros::CodigoErro};
use serde_json::json;
use sqlx::PgPool;

const SENHA: &str = "senha-segura-123";

async fn subir(pool: PgPool) -> Cliente {
    Cliente::novo(&comum::subir_api(pool).await)
}

fn pedido(email: &str, senha: &str) -> PedidoLogin {
    PedidoLogin {
        cnpj: comum::CNPJ.into(),
        email: email.into(),
        senha: senha.into(),
    }
}

async fn logado(c: &Cliente, email: &str) -> Cliente {
    c.com_token(c.login(&pedido(email, SENHA)).await.unwrap().token)
}

fn filial(cnpj: &str) -> FilialEntrada {
    FilialEntrada {
        nome: "F".into(),
        cnpj: cnpj.into(),
        endereco: json!({}),
    }
}

#[sqlx::test(migrations = "../api/migrations")]
async fn login_e_eu_ok(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, emp, "a@x.com", SENHA, &[], None).await;
    let c = subir(pool).await;
    c.saude().await.unwrap();
    let c = logado(&c, "a@x.com").await;
    assert_eq!(c.eu().await.unwrap().usuario.email, "a@x.com");
    c.logout().await.unwrap();
    assert_eq!(c.eu().await.unwrap_err().to_string(), "NAO_AUTENTICADO");
}

#[sqlx::test(migrations = "../api/migrations")]
async fn credenciais_invalidas_vira_erro_api(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, emp, "a@x.com", SENHA, &[], None).await;
    let c = subir(pool).await;
    let e = c.login(&pedido("a@x.com", "errada")).await.err().unwrap();
    assert!(matches!(
        e,
        ErroCliente::Api {
            codigo: CodigoErro::CredenciaisInvalidas,
            ..
        }
    ));
    assert_eq!(e.to_string(), "CREDENCIAIS_INVALIDAS");
}

#[tokio::test]
async fn erro_de_rede_vira_erro_cliente_rede() {
    let e = Cliente::novo("http://127.0.0.1:1")
        .saude()
        .await
        .unwrap_err();
    assert_eq!(e, ErroCliente::Rede);
    assert_eq!(e.to_string(), "REDE");
}

#[sqlx::test(migrations = "../api/migrations")]
async fn cria_e_lista_filial(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, emp, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let c = logado(&subir(pool).await, "a@x.com").await;
    let nova = c.criar_filial(&filial("11222333000262")).await.unwrap();
    let lista = c.filiais().await.unwrap();
    assert!(lista.iter().any(|f| f.id == nova.id));
}

#[sqlx::test(migrations = "../api/migrations")]
async fn conflito_e_campo_preservados(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, emp, "a@x.com", SENHA, &["empresa.editar"], None).await;
    let c = logado(&subir(pool).await, "a@x.com").await;
    c.criar_filial(&filial("11222333000262")).await.unwrap();
    let e = c.criar_filial(&filial("11222333000262")).await.unwrap_err();
    assert!(
        matches!(
            e,
            ErroCliente::Api {
                codigo: CodigoErro::Conflito,
                ..
            }
        ),
        "{e:?}"
    );
    let e = c.criar_filial(&filial("123")).await.unwrap_err();
    assert!(
        matches!(&e, ErroCliente::Api { campo: Some(c), .. } if c == "cnpj"),
        "{e:?}"
    );
}

#[sqlx::test(migrations = "../api/migrations")]
async fn filial_header_enviado(pool: PgPool) {
    let (emp, x) = criar_empresa_teste(&pool, "11222333000181").await;
    let y: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, 'Y', '11222333000262') RETURNING id",
    )
    .bind(emp)
    .fetch_one(&pool)
    .await
    .unwrap();
    criar_usuario_teste(&pool, emp, "a@x.com", SENHA, &[], Some(x)).await;
    let c = logado(&subir(pool).await, "a@x.com").await;
    let e = c.com_filial(Some(y)).eu().await.unwrap_err();
    assert!(
        matches!(
            e,
            ErroCliente::Api {
                codigo: CodigoErro::FilialSemAcesso,
                ..
            }
        ),
        "{e:?}"
    );
}

#[tokio::test]
async fn resposta_nao_json_vira_inesperado() {
    let rota = axum::Router::new()
        .fallback(|| async { (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom") });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, rota).await.unwrap() });
    let e = Cliente::novo(&url).empresa().await.unwrap_err();
    assert_eq!(e, ErroCliente::Inesperado(500));
}

#[tokio::test]
async fn prazo_da_api_vira_erro_prazo() {
    let rota = axum::Router::new().fallback(|| async { axum::http::StatusCode::REQUEST_TIMEOUT });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, rota).await.unwrap() });
    let e = Cliente::novo(&url).empresa().await.unwrap_err();
    assert_eq!(e, ErroCliente::Prazo);
    assert_eq!(e.to_string(), "PRAZO_ESGOTADO");
}

#[sqlx::test(migrations = "../api/migrations")]
async fn sem_filial_nao_envia_header(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, emp, "g@x.com", SENHA, &["empresa.editar"], None).await;
    let c = subir(pool).await;
    let c = logado(&c, "g@x.com").await.com_filial(None);
    assert!(c.empresa().await.is_ok());
}

#[sqlx::test(migrations = "../api/migrations")]
async fn cliente_cria_produto_e_nota(pool: PgPool) {
    use dominio::{
        estoque::{FiltroNotas, FiltroSaldos, ItemNotaEntrada, NotaEntrada, TipoNota},
        produtos::{
            FiltroProdutos, MinimoEntrada, ParceiroEntrada, ProdutoEntrada, Rastreio, Unidade,
        },
    };
    use rust_decimal_macros::dec;
    let (emp, filial) = criar_empresa_teste(&pool, "11222333000181").await;
    // Edicao de cadastros e global; ver e movimentar, por filial.
    let u = criar_usuario_teste(
        &pool,
        emp,
        "e@x.com",
        SENHA,
        &["produto.editar", "fornecedor.editar"],
        None,
    )
    .await;
    comum::adicionar_atribuicao(
        &pool,
        emp,
        u,
        &["produto.ver", "fornecedor.ver", "estoque.entrada"],
        Some(filial),
    )
    .await;
    let c = logado(&subir(pool).await, "e@x.com")
        .await
        .com_filial(Some(filial));
    let produto = c
        .criar_produto(&ProdutoEntrada {
            codigo: "P1".into(),
            ean: None,
            descricao: "Parafuso".into(),
            unidade: Unidade::Un,
            ncm: None,
            categoria: None,
            fornecedor_principal_id: None,
            rastreio: Rastreio::Nenhum,
            ativo: true,
        })
        .await
        .unwrap();
    let parceiro = c
        .criar_parceiro(&ParceiroEntrada {
            documento: "11.222.333/0001-81".into(),
            nome: "Fornecedor".into(),
            fornecedor: true,
            cliente: false,
            endereco: json!({}),
            contatos: json!({}),
            ativo: true,
            prazo_entrega_dias: None,
            prazo_pagamento_dias: None,
        })
        .await
        .unwrap();
    comum::homologar(&c, parceiro.id).await;
    c.definir_minimo(
        produto.id,
        &MinimoEntrada {
            quantidade: dec!(5),
        },
    )
    .await
    .unwrap();
    let nota = c
        .criar_nota(&NotaEntrada {
            tipo: TipoNota::Entrada,
            numero: "1".into(),
            serie: "1".into(),
            chave: None,
            emissao: chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            parceiro_id: parceiro.id,
            observacao: None,
            conferencia: Some(comum::conferencia()),
            itens: vec![ItemNotaEntrada {
                produto_id: produto.id,
                quantidade: dec!(10),
                valor_unitario: dec!(2.5),
                lote: None,
                lote_id: None,
                series: vec![],
            }],
        })
        .await
        .unwrap();
    assert_eq!(nota.total, dec!(25));
    assert_eq!(c.nota(nota.id).await.unwrap().itens.len(), 1);
    assert_eq!(
        c.notas(&FiltroNotas::default()).await.unwrap().itens.len(),
        1
    );
    assert_eq!(
        c.produtos(&FiltroProdutos::default()).await.unwrap().len(),
        1
    );
    let saldos = c.saldos(&FiltroSaldos::default()).await.unwrap();
    assert_eq!(saldos[0].quantidade, dec!(10));
    assert!(c.em_transito().await.unwrap().is_empty());
    assert_eq!(c.linha_do_tempo(produto.id, None).await.unwrap().len(), 1);
}

#[sqlx::test(migrations = "../api/migrations")]
async fn envia_baixa_e_remove_documento_de_fornecedor(pool: PgPool) {
    use dominio::{fornecedores::TipoEntidadeDocumento::Parceiro, produtos::ParceiroEntrada};
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(
        &pool,
        emp,
        "a@x.com",
        SENHA,
        &["fornecedor.ver", "fornecedor.editar"],
        None,
    )
    .await;
    let c = logado(&subir(pool).await, "a@x.com").await;
    let f = c
        .criar_parceiro(&ParceiroEntrada {
            documento: "11444777000161".into(),
            nome: "Fornecedor".into(),
            fornecedor: true,
            cliente: false,
            endereco: json!({}),
            contatos: json!({}),
            ativo: true,
            prazo_entrega_dias: None,
            prazo_pagamento_dias: None,
        })
        .await
        .unwrap();
    let pdf = b"%PDF-1.4\n%fim\n".to_vec();
    let validade = Some(chrono::Local::now().date_naive() + chrono::Days::new(10));
    let d = c
        .enviar_documento(Parceiro, f.id, "certidao", validade, "cnd.pdf", pdf.clone())
        .await
        .unwrap();
    assert_eq!((d.nome_arquivo.as_str(), d.validade), ("cnd.pdf", validade));
    assert_eq!(c.documentos(Parceiro, f.id).await.unwrap().len(), 1);
    assert_eq!(c.documentos_vencendo(30).await.unwrap().len(), 1);
    assert_eq!(c.baixar_documento(d.id).await.unwrap(), pdf);
    c.remover_documento(d.id).await.unwrap();
    assert!(c.documentos(Parceiro, f.id).await.unwrap().is_empty());
}

#[sqlx::test(migrations = "../api/migrations")]
async fn painel_relatorio_e_exportacao(pool: PgPool) {
    use dominio::relatorios::{FiltroRelatorio, FormatoRelatorio, TipoRelatorio};
    let (emp, filial) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(
        &pool,
        emp,
        "a@x.com",
        SENHA,
        &["produto.ver", "relatorio.ver"],
        Some(filial),
    )
    .await;
    let c = logado(&subir(pool).await, "a@x.com")
        .await
        .com_filial(Some(filial));
    let p = c.painel().await.unwrap();
    assert_eq!(
        (p.abaixo_minimo, p.fornecedores_classe_c),
        (Some(0), None),
        "fornecedor sem permissao vem null"
    );
    let filtro = FiltroRelatorio::default();
    let t = c
        .relatorio(TipoRelatorio::AbaixoMinimo, &filtro)
        .await
        .unwrap();
    assert_eq!((t.tipo, t.total_linhas), (TipoRelatorio::AbaixoMinimo, 0));
    // Data de Sao Paulo no nome (a do container pode ser outra perto da meia-noite).
    let nome_ok = |n: &str, ext: &str| {
        n.strip_prefix("abaixo_minimo-")
            .and_then(|r| r.strip_suffix(ext))
            .is_some_and(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
    };
    let (nome, bytes) = c
        .exportar_relatorio(
            TipoRelatorio::AbaixoMinimo,
            &FiltroRelatorio {
                formato: FormatoRelatorio::Csv,
                ..filtro.clone()
            },
        )
        .await
        .unwrap();
    assert!(nome_ok(&nome, ".csv"), "{nome}");
    assert!(bytes.starts_with(b"\xEF\xBB\xBF"), "CSV com BOM");
    let (nome, bytes) = c
        .exportar_relatorio(
            TipoRelatorio::AbaixoMinimo,
            &FiltroRelatorio {
                formato: FormatoRelatorio::Pdf,
                ..filtro
            },
        )
        .await
        .unwrap();
    assert!(nome_ok(&nome, ".pdf"), "{nome}");
    assert!(bytes.starts_with(b"%PDF"));
}
