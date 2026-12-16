//! Auditoria append-only encadeada por hash (SHA-256) por empresa.
use crate::db::tenant::Contexto;
use chrono::{DateTime, SecondsFormat, SubsecRound, Utc};
use futures_util::TryStreamExt;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};
use std::net::IpAddr;
use uuid::Uuid;

pub struct Evento<'a> {
    pub acao: &'a str,
    pub entidade: &'a str,
    pub entidade_id: String,
    pub antes: Option<serde_json::Value>,
    pub depois: Option<serde_json::Value>,
    pub filial_id: Option<Uuid>,
    pub ip: Option<IpAddr>,
}

#[allow(clippy::too_many_arguments)]
fn calcular_hash(
    empresa_id: Uuid,
    usuario_id: Option<Uuid>,
    filial_id: Option<Uuid>,
    ip: Option<&str>,
    acao: &str,
    entidade: &str,
    entidade_id: &str,
    antes: Option<&str>,
    depois: Option<&str>,
    criado_em: DateTime<Utc>,
    hash_anterior: &[u8],
) -> Vec<u8> {
    let uuid = |v: Option<Uuid>| v.map(|v| v.to_string()).unwrap_or_default();
    let texto = [
        empresa_id.to_string(),
        uuid(usuario_id),
        uuid(filial_id),
        ip.unwrap_or_default().to_string(),
        acao.to_string(),
        entidade.to_string(),
        entidade_id.to_string(),
        antes.unwrap_or_default().to_string(),
        depois.unwrap_or_default().to_string(),
        criado_em.to_rfc3339_opts(SecondsFormat::Micros, true),
        hex::encode(hash_anterior),
    ]
    .join("\n");
    Sha256::digest(texto.as_bytes()).to_vec()
}

/// A cadeia exige READ COMMITTED (advisory lock + snapshot novo a cada comando).
pub async fn registrar(
    tx: &mut PgConnection,
    ctx: &Contexto,
    ev: Evento<'_>,
) -> Result<(), sqlx::Error> {
    registrar_em(tx, ctx, ev, Utc::now()).await
}

/// Como `registrar`, com o instante informado. So para dados retroativos gravados fora da
/// API (`estoque-cli seed-demo`); a cadeia segue a ordem de `id`, nao a do instante.
pub async fn registrar_em(
    tx: &mut PgConnection,
    ctx: &Contexto,
    ev: Evento<'_>,
    criado_em: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    // Serializa a cadeia da empresa ate o fim da transacao.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))")
        .bind(ctx.empresa_id.to_string())
        .execute(&mut *tx)
        .await?;
    let anterior: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT hash FROM auditoria WHERE empresa_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(ctx.empresa_id)
    .fetch_optional(&mut *tx)
    .await?;
    let hash_anterior = anterior.unwrap_or_else(|| vec![0; 32]);
    // Texto canonico do Postgres, o mesmo que `verificar` le de volta.
    let ip: Option<String> = match ev.ip {
        Some(ip) => Some(
            sqlx::query_scalar("SELECT host($1::text::inet)")
                .bind(ip.to_string())
                .fetch_one(&mut *tx)
                .await?,
        ),
        None => None,
    };
    // Texto canonico do jsonb: e o que `verificar` le de volta.
    let (antes, depois): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT $1::jsonb::text, $2::jsonb::text")
            .bind(&ev.antes)
            .bind(&ev.depois)
            .fetch_one(&mut *tx)
            .await?;
    let criado_em = criado_em.trunc_subsecs(6);
    let hash = calcular_hash(
        ctx.empresa_id,
        ctx.usuario_id,
        ev.filial_id,
        ip.as_deref(),
        ev.acao,
        ev.entidade,
        &ev.entidade_id,
        antes.as_deref(),
        depois.as_deref(),
        criado_em,
        &hash_anterior,
    );
    sqlx::query(
        "INSERT INTO auditoria (empresa_id, usuario_id, filial_id, ip, acao, entidade, entidade_id, \
         antes, depois, criado_em, hash_anterior, hash) \
         VALUES ($1, $2, $3, $4::text::inet, $5, $6, $7, $8::jsonb, $9::jsonb, $10, $11, $12)",
    )
    .bind(ctx.empresa_id)
    .bind(ctx.usuario_id)
    .bind(ev.filial_id)
    .bind(ip)
    .bind(ev.acao)
    .bind(ev.entidade)
    .bind(&ev.entidade_id)
    .bind(antes)
    .bind(depois)
    .bind(criado_em)
    .bind(hash_anterior)
    .bind(hash)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Retorna o primeiro `id` cuja cadeia ou hash nao confere, ou `None` se integra.
pub async fn verificar(
    tx: &mut PgConnection,
    empresa_id: Uuid,
) -> Result<Option<i64>, sqlx::Error> {
    verificar_ate(tx, empresa_id, None).await
}

/// Como `verificar`, mas so ate a linha `ate` (inclusive), quando informada.
pub async fn verificar_ate(
    tx: &mut PgConnection,
    empresa_id: Uuid,
    ate: Option<i64>,
) -> Result<Option<i64>, sqlx::Error> {
    // Em fluxo: a trilha cresce sem limite e nao precisa caber inteira na memoria.
    let mut linhas = sqlx::query(
        "SELECT id, usuario_id, filial_id, host(ip) AS ip, acao, entidade, entidade_id, antes::text AS antes, depois::text AS depois, \
         criado_em, hash_anterior, hash FROM auditoria \
         WHERE empresa_id = $1 AND ($2::bigint IS NULL OR id <= $2) ORDER BY id",
    )
    .bind(empresa_id)
    .bind(ate)
    .fetch(&mut *tx);
    let mut esperado_anterior = vec![0u8; 32];
    while let Some(l) = linhas.try_next().await? {
        let id: i64 = l.get("id");
        let hash_anterior: Vec<u8> = l.get("hash_anterior");
        let antes: Option<String> = l.get("antes");
        let depois: Option<String> = l.get("depois");
        let ip: Option<String> = l.get("ip");
        let calculado = calcular_hash(
            empresa_id,
            l.get("usuario_id"),
            l.get("filial_id"),
            ip.as_deref(),
            l.get("acao"),
            l.get("entidade"),
            l.get("entidade_id"),
            antes.as_deref(),
            depois.as_deref(),
            l.get("criado_em"),
            &hash_anterior,
        );
        let hash: Vec<u8> = l.get("hash");
        if hash_anterior != esperado_anterior || hash != calculado {
            return Ok(Some(id));
        }
        esperado_anterior = hash;
    }
    Ok(None)
}
