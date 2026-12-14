//! Estado compartilhado entre os handlers.
use std::{sync::Arc, time::Duration};

use object_store::{ObjectStore, memory::InMemory};
use sqlx::PgPool;
use tokio::sync::Semaphore;

use crate::auth::limite::LimiteLogin;

#[derive(Clone)]
pub struct Estado {
    pub pool: PgPool,
    /// Vagas para verificar senha: cada Argon2 ocupa um nucleo e ~19 MiB.
    pub argon2: Arc<Semaphore>,
    /// Pedidos de `/auth/login` por IP (10 por minuto em `novo`).
    pub limite_login: Arc<LimiteLogin>,
    /// Serve `/docs` e `/openapi.json` (env `API_DOCS=1`); desligado em `novo`.
    pub docs: bool,
    /// Conteudo dos documentos (S3/MinIO no binario; `InMemory` em `novo`).
    pub arquivos: Arc<dyn ObjectStore>,
}

impl Estado {
    #[must_use]
    pub fn novo(pool: PgPool) -> Self {
        let nucleos = std::thread::available_parallelism().map_or(2, |n| n.get().max(2));
        Self {
            pool,
            argon2: Arc::new(Semaphore::new(nucleos)),
            limite_login: Arc::new(LimiteLogin::novo(10, Duration::from_secs(60))),
            docs: false,
            arquivos: Arc::new(InMemory::new()),
        }
    }
}
