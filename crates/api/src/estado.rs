//! Estado compartilhado entre os handlers.
use sqlx::PgPool;

#[derive(Clone)]
pub struct Estado {
    pub pool: PgPool,
}
