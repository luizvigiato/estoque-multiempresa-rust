//! Autenticacao: senhas Argon2id, sessoes opacas e o extrator `Autenticado`.
pub mod cifra;
pub mod dois_fatores;
pub mod extrator;
pub mod limite;
pub mod permissoes;
pub mod rotas;
pub mod senha;
pub mod sessao;
pub mod totp;

pub use extrator::Autenticado;

use sqlx::{PgPool, Postgres, Transaction};

/// Transacao como `estoque_app` sem empresa: so enxerga as funcoes `auth_*`.
async fn iniciar_sem_empresa(pool: &PgPool) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL ROLE estoque_app")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}
