//! Estado compartilhado entre os handlers.
use std::sync::Arc;

use sqlx::PgPool;
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct Estado {
    pub pool: PgPool,
    /// Vagas para verificar senha: cada Argon2 ocupa um nucleo e ~19 MiB.
    pub argon2: Arc<Semaphore>,
}

impl Estado {
    #[must_use]
    pub fn novo(pool: PgPool) -> Self {
        let nucleos = std::thread::available_parallelism().map_or(2, |n| n.get().max(2));
        Self {
            pool,
            argon2: Arc::new(Semaphore::new(nucleos)),
        }
    }
}
