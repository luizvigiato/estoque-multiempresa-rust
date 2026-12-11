//! `GET /auditoria` (consulta paginada) e `GET /auditoria/verificar`.
use axum::extract::State;
use chrono::{DateTime, Utc};
use dominio::permissoes::Permissao;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{Ip, ip_de};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Query},
    estado::Estado,
};

#[derive(Deserialize, IntoParams)]
pub struct Filtro {
    entidade: Option<String>,
    entidade_id: Option<String>,
    usuario_id: Option<Uuid>,
    /// Inclusivo (RFC 3339).
    de: Option<DateTime<Utc>>,
    /// Inclusivo (RFC 3339).
    ate: Option<DateTime<Utc>>,
    /// Cursor: so eventos com id menor que este.
    antes_de_id: Option<i64>,
    /// Padrao 50; valores fora de 1..=200 sao ajustados ao intervalo.
    limite: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ItemAuditoria {
    id: i64,
    criado_em: DateTime<Utc>,
    usuario_id: Option<Uuid>,
    usuario_email: Option<String>,
    acao: String,
    entidade: String,
    entidade_id: String,
    antes: Option<Value>,
    depois: Option<Value>,
    ip: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PaginaAuditoria {
    itens: Vec<ItemAuditoria>,
    /// Passe como `antes_de_id` para a proxima pagina; nulo na ultima.
    proximo: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct ResultadoVerificacao {
    valida: bool,
    primeiro_invalido: Option<i64>,
}

/// Lista eventos da trilha, do mais recente ao mais antigo.
#[utoipa::path(get, path = "/auditoria", security(("bearer" = [])), params(Filtro), responses(
    (status = 200, body = PaginaAuditoria),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "DADOS_INVALIDOS (parametro malformado)"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<Filtro>,
) -> Result<axum::Json<PaginaAuditoria>, ErroApi> {
    auth.exigir_global(Permissao::AuditoriaVer)?;
    let limite = f.limite.unwrap_or(50).clamp(1, 200);
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // Todos os filtros sao parametros vinculados; busca limite + 1 para saber se ha proxima pagina.
    let mut itens: Vec<ItemAuditoria> = sqlx::query_as(
        "SELECT a.id, a.criado_em, a.usuario_id, u.email AS usuario_email, a.acao, a.entidade, \
         a.entidade_id, a.antes, a.depois, host(a.ip) AS ip \
         FROM auditoria a LEFT JOIN usuario u ON u.empresa_id = a.empresa_id AND u.id = a.usuario_id \
         WHERE ($1::text IS NULL OR a.entidade = $1) \
           AND ($2::text IS NULL OR a.entidade_id = $2) \
           AND ($3::uuid IS NULL OR a.usuario_id = $3) \
           AND ($4::timestamptz IS NULL OR a.criado_em >= $4) \
           AND ($5::timestamptz IS NULL OR a.criado_em <= $5) \
           AND ($6::bigint IS NULL OR a.id < $6) \
         ORDER BY a.id DESC LIMIT $7",
    )
    .bind(f.entidade)
    .bind(f.entidade_id)
    .bind(f.usuario_id)
    .bind(f.de)
    .bind(f.ate)
    .bind(f.antes_de_id)
    .bind(limite + 1)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let limite = usize::try_from(limite).unwrap_or(50);
    let proximo = if itens.len() > limite {
        itens.truncate(limite);
        itens.last().map(|i| i.id)
    } else {
        None
    };
    Ok(axum::Json(PaginaAuditoria { itens, proximo }))
}

/// Recalcula a cadeia de hashes da empresa; a verificacao tambem e auditada.
#[utoipa::path(get, path = "/auditoria/verificar", security(("bearer" = [])), responses(
    (status = 200, body = ResultadoVerificacao),
    (status = 403, description = "PERMISSAO_NEGADA"),
))]
pub async fn verificar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
) -> Result<axum::Json<ResultadoVerificacao>, ErroApi> {
    auth.exigir_global(Permissao::AuditoriaVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let primeiro_invalido = auditoria::verificar(&mut tx, auth.ctx.empresa_id).await?;
    let valida = primeiro_invalido.is_none();
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "verificar",
            entidade: "auditoria",
            entidade_id: auth.ctx.empresa_id.to_string(),
            antes: None,
            depois: Some(json!({ "valida": valida, "primeiro_invalido": primeiro_invalido })),
            filial_id: auth.filial_ativa,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(ResultadoVerificacao {
        valida,
        primeiro_invalido,
    }))
}
