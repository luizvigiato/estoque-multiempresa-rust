use sqlx::PgPool;
use uuid::Uuid;

/// Insere empresa e filial matriz como superusuario (fora do RLS).
pub async fn criar_empresa_teste(pool: &PgPool, cnpj: &str) -> (Uuid, Uuid) {
    let empresa: Uuid = sqlx::query_scalar(
        "INSERT INTO empresa (razao_social, nome_fantasia, cnpj, regime_tributario) \
         VALUES ('Razao', 'Fantasia', $1, 'simples') RETURNING id",
    )
    .bind(cnpj)
    .fetch_one(pool)
    .await
    .unwrap();
    let filial: Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj, matriz) VALUES ($1, 'Matriz', $2, true) RETURNING id",
    )
    .bind(empresa)
    .bind(cnpj)
    .fetch_one(pool)
    .await
    .unwrap();
    (empresa, filial)
}
