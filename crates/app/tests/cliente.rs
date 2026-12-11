mod comum;

use app::cliente::{Cliente, ErroCliente};
use comum::{criar_empresa_teste, criar_usuario_teste};
use dominio::{auth::PedidoLogin, cadastros::FilialEntrada, erros::CodigoErro};
use serde_json::json;
use sqlx::PgPool;
use std::net::SocketAddr;

const SENHA: &str = "senha-segura-123";

async fn subir(pool: PgPool) -> Cliente {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = api::app(api::estado::Estado { pool });
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    Cliente::novo(&url)
}

fn pedido(email: &str, senha: &str) -> PedidoLogin {
    PedidoLogin {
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

#[sqlx::test(migrations = "../api/migrations")]
async fn sem_filial_nao_envia_header(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(&pool, emp, "g@x.com", SENHA, &["empresa.editar"], None).await;
    let c = subir(pool).await;
    let c = logado(&c, "g@x.com").await.com_filial(None);
    assert!(c.empresa().await.is_ok());
}
