use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

pub struct Contexto {
    pub empresa_id: Uuid,
    pub usuario_id: Option<Uuid>,
}

/// Abre uma transacao restrita a empresa do contexto (RLS via `estoque_app`).
pub async fn iniciar(
    pool: &PgPool,
    ctx: &Contexto,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL ROLE estoque_app")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "SELECT set_config('app.empresa_id', $1, true), set_config('app.usuario_id', $2, true)",
    )
    .bind(ctx.empresa_id.to_string())
    .bind(ctx.usuario_id.map(|u| u.to_string()).unwrap_or_default())
    .execute(&mut *tx)
    .await?;
    Ok(tx)
}
