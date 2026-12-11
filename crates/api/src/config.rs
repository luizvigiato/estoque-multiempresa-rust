//! Configuracao lida do ambiente (com `.env` opcional).
use anyhow::Context;

pub struct Config {
    pub database_url: String,
    pub endereco: String,
}

impl Config {
    pub fn do_ambiente() -> anyhow::Result<Self> {
        dotenvy::dotenv().ok();
        Ok(Self {
            database_url: std::env::var("API_DATABASE_URL").context("API_DATABASE_URL ausente")?,
            endereco: std::env::var("API_ENDERECO").context("API_ENDERECO ausente")?,
        })
    }
}
