//! Configuracao lida do ambiente (com `.env` opcional).
use anyhow::Context;

pub struct Config {
    pub database_url: String,
    pub endereco: String,
    /// `API_DOCS=1` serve Swagger UI e `/openapi.json`.
    pub docs: bool,
    /// `API_LOGIN_POR_MINUTO` (padrao 10, 0 desliga): logins por IP por minuto.
    pub login_por_minuto: u32,
}

impl Config {
    pub fn do_ambiente() -> anyhow::Result<Self> {
        dotenvy::dotenv().ok();
        Ok(Self {
            database_url: std::env::var("API_DATABASE_URL").context("API_DATABASE_URL ausente")?,
            endereco: std::env::var("API_ENDERECO").context("API_ENDERECO ausente")?,
            docs: std::env::var("API_DOCS").is_ok_and(|v| v == "1"),
            login_por_minuto: match std::env::var("API_LOGIN_POR_MINUTO") {
                Ok(v) => v.parse().context("API_LOGIN_POR_MINUTO invalido")?,
                Err(_) => 10,
            },
        })
    }
}
