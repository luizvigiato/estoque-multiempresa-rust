mod comum;

use api::auditoria::{Evento, registrar, verificar};
use api::db::tenant::{Contexto, iniciar};
use api::{app, estado::Estado};
use axum::http::{Method, StatusCode};
use comum::{chamar, criar_empresa_teste, criar_usuario_teste, login};
use sqlx::PgPool;
use uuid::Uuid;

fn evento(i: usize) -> Evento<'static> {
    Evento {
        acao: "criar",
        entidade: "produto",
        entidade_id: i.to_string(),
        antes: None,
        depois: Some(serde_json::json!({"b": i, "a": "x"})),
        filial_id: None,
        ip: Some("10.0.0.1".parse().unwrap()),
    }
}

async fn registrar_n(pool: &PgPool, ctx: &Contexto, n: usize) {
    for i in 0..n {
        let mut tx = iniciar(pool, ctx).await.unwrap();
        registrar(&mut tx, ctx, evento(i)).await.unwrap();
        tx.commit().await.unwrap();
    }
}

async fn preparar(pool: &PgPool) -> Contexto {
    let (empresa_id, _) = criar_empresa_teste(pool, "11222333000181").await;
    Contexto {
        empresa_id,
        usuario_id: None,
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn cadeia_valida(pool: PgPool) {
    let ctx = preparar(&pool).await;
    registrar_n(&pool, &ctx, 3).await;
    let mut c = pool.acquire().await.unwrap();
    assert_eq!(verificar(&mut c, ctx.empresa_id).await.unwrap(), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn adulteracao_detectada(pool: PgPool) {
    let ctx = preparar(&pool).await;
    registrar_n(&pool, &ctx, 3).await;
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM auditoria ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE auditoria SET depois='{\"x\":1}' WHERE id = $1")
        .bind(ids[1])
        .execute(&pool)
        .await
        .unwrap();
    let mut c = pool.acquire().await.unwrap();
    assert_eq!(
        verificar(&mut c, ctx.empresa_id).await.unwrap(),
        Some(ids[1])
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn app_nao_altera_auditoria(pool: PgPool) {
    let ctx = preparar(&pool).await;
    registrar_n(&pool, &ctx, 1).await;
    for sql in ["UPDATE auditoria SET acao = 'x'", "DELETE FROM auditoria"] {
        let mut tx = iniciar(&pool, &ctx).await.unwrap();
        let err = sqlx::query(sql).execute(&mut *tx).await.unwrap_err();
        assert!(err.to_string().contains("permission denied"), "{err}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn auditoria_concorrente_cadeia_valida(pool: PgPool) {
    let ctx = preparar(&pool).await;
    let empresa_id = ctx.empresa_id;
    let tarefas: Vec<_> = (0..20)
        .map(|i| {
            let pool = pool.clone();
            tokio::spawn(async move {
                let ctx = Contexto {
                    empresa_id,
                    usuario_id: Some(Uuid::nil()),
                };
                let mut tx = iniciar(&pool, &ctx).await.unwrap();
                registrar(&mut tx, &ctx, evento(i)).await.unwrap();
                tx.commit().await.unwrap();
            })
        })
        .collect();
    for t in tarefas {
        t.await.unwrap();
    }
    let mut c = pool.acquire().await.unwrap();
    assert_eq!(verificar(&mut c, empresa_id).await.unwrap(), None);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM auditoria")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 20);
}

#[sqlx::test(migrations = "./migrations")]
async fn json_normalizado_nao_gera_falso_alarme(pool: PgPool) {
    let ctx = preparar(&pool).await;
    let mut tx = iniciar(&pool, &ctx).await.unwrap();
    let mut ev = evento(0);
    ev.depois = Some(serde_json::json!({"z": -0.0, "a": 1.5, "m": {"y": 1, "b": [1.0, 2]}}));
    registrar(&mut tx, &ctx, ev).await.unwrap();
    tx.commit().await.unwrap();
    let mut c = pool.acquire().await.unwrap();
    assert_eq!(verificar(&mut c, ctx.empresa_id).await.unwrap(), None);
}

async fn ambiente(pool: &PgPool, permissoes: &[&str]) -> (axum::Router, Contexto, String) {
    let (empresa_id, _) = criar_empresa_teste(pool, "11222333000181").await;
    let usuario = criar_usuario_teste(
        pool,
        empresa_id,
        "a@x.com",
        "senha-forte-1",
        permissoes,
        None,
    )
    .await;
    let a = app(Estado { pool: pool.clone() });
    let token = login(&a, "a@x.com", "senha-forte-1").await;
    let ctx = Contexto {
        empresa_id,
        usuario_id: Some(usuario),
    };
    (a, ctx, token)
}

async fn registrar_lote(pool: &PgPool, ctx: &Contexto, n: usize, entidade: &'static str) {
    let mut tx = iniciar(pool, ctx).await.unwrap();
    for i in 0..n {
        let mut ev = evento(i);
        ev.entidade = entidade;
        registrar(&mut tx, ctx, ev).await.unwrap();
    }
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn lista_filtrada_por_entidade(pool: PgPool) {
    let (a, ctx, token) = ambiente(&pool, &["auditoria.ver"]).await;
    registrar_lote(&pool, &ctx, 3, "produto").await;
    registrar_lote(&pool, &ctx, 2, "filial").await;
    let (st, v) = chamar(
        &a,
        Method::GET,
        "/auditoria?entidade=filial",
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let itens = v["itens"].as_array().unwrap();
    assert_eq!(itens.len(), 2);
    assert!(itens.iter().all(|i| i["entidade"] == "filial"));
    assert_eq!(itens[0]["usuario_email"], "a@x.com");
    assert_eq!(itens[0]["ip"], "10.0.0.1");
    assert!(itens[0]["id"].as_i64() > itens[1]["id"].as_i64());
    assert!(v["proximo"].is_null());
    let (st, v) = chamar(
        &a,
        Method::GET,
        "/auditoria?usuario_id=nao-e-uuid",
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["codigo"], "DADOS_INVALIDOS");
}

#[sqlx::test(migrations = "./migrations")]
async fn paginacao_cursor(pool: PgPool) {
    let (a, ctx, token) = ambiente(&pool, &["auditoria.ver"]).await;
    registrar_lote(&pool, &ctx, 60, "produto").await;
    let (_, v) = chamar(
        &a,
        Method::GET,
        "/auditoria?entidade=produto&limite=50",
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(v["itens"].as_array().unwrap().len(), 50);
    let proximo = v["proximo"].as_i64().unwrap();
    let uri = format!("/auditoria?entidade=produto&limite=50&antes_de_id={proximo}");
    let (_, v) = chamar(&a, Method::GET, &uri, Some(&token), None, None).await;
    assert_eq!(v["itens"].as_array().unwrap().len(), 10);
    assert!(v["proximo"].is_null());
}

#[sqlx::test(migrations = "./migrations")]
async fn verificar_endpoint_valida(pool: PgPool) {
    let (a, ctx, token) = ambiente(&pool, &["auditoria.ver"]).await;
    registrar_lote(&pool, &ctx, 3, "produto").await;
    let (st, v) = chamar(
        &a,
        Method::GET,
        "/auditoria/verificar",
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["valida"], true);
    assert!(v["primeiro_invalido"].is_null());
    let (_, v) = chamar(
        &a,
        Method::GET,
        "/auditoria?entidade=auditoria",
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(v["itens"][0]["acao"], "verificar");
    let (_, v) = chamar(
        &a,
        Method::GET,
        "/auditoria/verificar",
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(v["valida"], true);
}

#[sqlx::test(migrations = "./migrations")]
async fn auditoria_sem_permissao_403(pool: PgPool) {
    let (a, _, token) = ambiente(&pool, &["empresa.editar"]).await;
    for uri in ["/auditoria", "/auditoria/verificar"] {
        let (st, v) = chamar(&a, Method::GET, uri, Some(&token), None, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(v["codigo"], "PERMISSAO_NEGADA");
    }
}
