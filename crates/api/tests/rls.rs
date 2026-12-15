mod comum;

use api::db::tenant::{Contexto, iniciar};
use comum::criar_empresa_teste;
use sqlx::PgPool;

const CNPJ_A: &str = "11222333000181";
const CNPJ_B: &str = "45723174000110";

async fn contar(tx: &mut sqlx::Transaction<'static, sqlx::Postgres>, tabela: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT count(*) FROM {tabela}"))
        .fetch_one(&mut **tx)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn empresa_a_nao_ve_empresa_b(pool: PgPool) {
    let (a, _) = criar_empresa_teste(&pool, CNPJ_A).await;
    criar_empresa_teste(&pool, CNPJ_B).await;
    let mut tx = iniciar(
        &pool,
        &Contexto {
            empresa_id: a,
            usuario_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(contar(&mut tx, "filial").await, 1);
    assert_eq!(contar(&mut tx, "empresa").await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn nao_insere_em_outra_empresa(pool: PgPool) {
    let (a, _) = criar_empresa_teste(&pool, CNPJ_A).await;
    let (b, _) = criar_empresa_teste(&pool, CNPJ_B).await;
    let mut tx = iniciar(
        &pool,
        &Contexto {
            empresa_id: a,
            usuario_id: None,
        },
    )
    .await
    .unwrap();
    let erro = sqlx::query(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, 'X', '99999999000191')",
    )
    .bind(b)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert!(erro.to_string().contains("row-level security"), "{erro}");
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_contexto_nao_ve_nada(pool: PgPool) {
    criar_empresa_teste(&pool, CNPJ_A).await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE estoque_app")
        .execute(&mut *tx)
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM filial")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn nao_atualiza_outra_empresa(pool: PgPool) {
    let (a, _) = criar_empresa_teste(&pool, CNPJ_A).await;
    let (_, filial_b) = criar_empresa_teste(&pool, CNPJ_B).await;
    let mut tx = iniciar(
        &pool,
        &Contexto {
            empresa_id: a,
            usuario_id: None,
        },
    )
    .await
    .unwrap();
    let r = sqlx::query("UPDATE filial SET nome = 'x' WHERE id = $1")
        .bind(filial_b)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(r.rows_affected(), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn fk_nao_referencia_outra_empresa(pool: PgPool) {
    let (a, _) = criar_empresa_teste(&pool, CNPJ_A).await;
    let (_, filial_b) = criar_empresa_teste(&pool, CNPJ_B).await;
    let colab: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO colaborador (empresa_id, nome, cpf) VALUES ($1, 'C', '11144477735') RETURNING id",
    )
    .bind(a)
    .fetch_one(&pool)
    .await
    .unwrap();
    let usuario: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO usuario (empresa_id, colaborador_id, email, senha_hash) \
         VALUES ($1, $2, 'a@a.com', 'h') RETURNING id",
    )
    .bind(a)
    .bind(colab)
    .fetch_one(&pool)
    .await
    .unwrap();
    let perfil: uuid::Uuid =
        sqlx::query_scalar("INSERT INTO perfil (empresa_id, nome) VALUES ($1, 'P') RETURNING id")
            .bind(a)
            .fetch_one(&pool)
            .await
            .unwrap();
    let mut tx = iniciar(
        &pool,
        &Contexto {
            empresa_id: a,
            usuario_id: None,
        },
    )
    .await
    .unwrap();
    let erro = sqlx::query(
        "INSERT INTO atribuicao (empresa_id, usuario_id, filial_id, perfil_id) VALUES ($1, $2, $3, $4)",
    )
    .bind(a)
    .bind(usuario)
    .bind(filial_b)
    .bind(perfil)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert!(erro.to_string().contains("foreign key"), "{erro}");
}

#[sqlx::test(migrations = "./migrations")]
async fn todas_tabelas_tem_rls(pool: PgPool) {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') AND c.relname <> '_sqlx_migrations'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(total >= 28, "so {total} tabelas verificadas");
    let sem: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') AND c.relname <> '_sqlx_migrations' \
         AND (NOT c.relrowsecurity OR NOT EXISTS \
              (SELECT 1 FROM pg_policies p WHERE p.schemaname = 'public' AND p.tablename = c.relname))",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(sem.is_empty(), "tabelas sem RLS/policy: {sem:?}");
}
