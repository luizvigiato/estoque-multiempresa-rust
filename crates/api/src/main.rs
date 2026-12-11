use api::{app, config::Config, estado::Estado};
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let cfg = Config::do_ambiente()?;
    let pool = PgPoolOptions::new().connect(&cfg.database_url).await?;
    let listener = tokio::net::TcpListener::bind(&cfg.endereco).await?;
    tracing::info!(endereco = %cfg.endereco, "api no ar");
    let servico = app(Estado { pool }).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, servico).await?;
    Ok(())
}
