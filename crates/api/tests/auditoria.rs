mod comum;

use api::auditoria::{Evento, registrar, verificar};
use api::db::tenant::{Contexto, iniciar};
use comum::criar_empresa_teste;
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
