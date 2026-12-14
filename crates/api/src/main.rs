use api::{app, auth::limite::LimiteLogin, config::Config, estado::Estado};
use sqlx::postgres::PgPoolOptions;
use std::{net::SocketAddr, sync::Arc, time::Duration};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let cfg = Config::do_ambiente()?;
    // Pool esgotado responde erro em 5 s em vez de enfileirar pedidos indefinidamente.
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(5))
        .connect(&cfg.database_url)
        .await?;
    let listener = tokio::net::TcpListener::bind(&cfg.endereco).await?;
    tracing::info!(endereco = %cfg.endereco, "api no ar");
    let servico = app(Estado {
        docs: cfg.docs,
        limite_login: Arc::new(LimiteLogin::novo(
            cfg.login_por_minuto,
            Duration::from_secs(60),
        )),
        ..Estado::novo(pool)
    })
    .into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, servico).await?;
    Ok(())
}
