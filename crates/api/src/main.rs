use api::{app, config::Config, estado::Estado};
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let cfg = Config::do_ambiente()?;
    let pool = PgPoolOptions::new().connect(&cfg.database_url).await?;
    let listener = tokio::net::TcpListener::bind(&cfg.endereco).await?;
    tracing::info!(endereco = %cfg.endereco, "api no ar");
    axum::serve(listener, app(Estado { pool })).await?;
    Ok(())
}
