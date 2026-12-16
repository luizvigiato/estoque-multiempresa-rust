//! Configuracao lida do ambiente (com `.env` opcional).
use anyhow::Context;

use crate::auth::cifra::Chave2fa;

pub struct Config {
    pub database_url: String,
    pub endereco: String,
    /// `API_DOCS=1` serve Swagger UI e `/openapi.json`.
    pub docs: bool,
    /// `API_LOGIN_POR_MINUTO` (padrao 10, 0 desliga): logins por IP por minuto.
    pub login_por_minuto: u32,
    pub s3: ConfigS3,
    /// `API_CHAVE_2FA` (32 bytes em hex): cifra os segredos TOTP. Ausente: 2FA indisponivel.
    pub chave_2fa: Option<Chave2fa>,
}

/// Bucket S3/MinIO dos documentos (`S3_*`, todos obrigatorios).
pub struct ConfigS3 {
    pub endpoint: String,
    pub bucket: String,
    pub regiao: String,
    pub acesso: String,
    pub segredo: String,
}

// Credenciais nunca vao para log.
impl std::fmt::Debug for ConfigS3 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigS3")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("regiao", &self.regiao)
            .finish_non_exhaustive()
    }
}

fn var(nome: &str) -> anyhow::Result<String> {
    std::env::var(nome).with_context(|| format!("{nome} ausente"))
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
            s3: ConfigS3 {
                endpoint: var("S3_ENDPOINT")?,
                bucket: var("S3_BUCKET")?,
                regiao: var("S3_REGIAO")?,
                acesso: var("S3_ACESSO")?,
                segredo: var("S3_SEGREDO")?,
            },
            chave_2fa: match std::env::var("API_CHAVE_2FA") {
                Ok(v) if !v.trim().is_empty() => Some(Chave2fa::de_hex(&v)?),
                _ => None,
            },
        })
    }
}
