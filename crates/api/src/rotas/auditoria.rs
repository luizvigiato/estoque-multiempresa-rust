//! `GET /auditoria` (consulta paginada) e `GET /auditoria/verificar`.
use axum::extract::State;
use chrono::{DateTime, Utc};
use dominio::{
    auditoria::{FiltroAuditoria, ItemAuditoria, PaginaAuditoria, ResultadoVerificacao},
    permissoes::Permissao,
};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Ip, ip_de};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Query},
    estado::Estado,
};

type Linha = (
    i64,
    DateTime<Utc>,
    Option<Uuid>,
    Option<String>,
    String,
    String,
    String,
    Option<Value>,
    Option<Value>,
    Option<String>,
);

fn item(l: Linha) -> ItemAuditoria {
    ItemAuditoria {
        id: l.0,
        criado_em: l.1,
        usuario_id: l.2,
        usuario_email: l.3,
        acao: l.4,
        entidade: l.5,
        entidade_id: l.6,
        antes: l.7,
        depois: l.8,
        ip: l.9,
    }
}

/// Eventos da trilha no recorte de `f` (sem `limite`), do mais recente ao mais antigo,
/// ate `limite` linhas.
pub(crate) async fn consultar(
    tx: &mut PgConnection,
    f: &FiltroAuditoria,
    limite: i64,
) -> Result<Vec<ItemAuditoria>, ErroApi> {
    // Todos os filtros sao parametros vinculados.
    let linhas: Vec<Linha> = sqlx::query_as(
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
    .bind(&f.entidade)
    .bind(&f.entidade_id)
    .bind(f.usuario_id)
    .bind(f.de)
    .bind(f.ate)
    .bind(f.antes_de_id)
    .bind(limite)
    .fetch_all(tx)
    .await?;
    Ok(linhas.into_iter().map(item).collect())
}

/// Lista eventos da trilha, do mais recente ao mais antigo.
#[utoipa::path(get, path = "/auditoria", security(("bearer" = [])), params(FiltroAuditoria), responses(
    (status = 200, body = PaginaAuditoria),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "DADOS_INVALIDOS (parametro malformado)"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<FiltroAuditoria>,
) -> Result<axum::Json<PaginaAuditoria>, ErroApi> {
    auth.exigir_global(Permissao::AuditoriaVer)?;
    let limite = f.limite.unwrap_or(50).clamp(1, 200);
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // Busca limite + 1 para saber se ha proxima pagina.
    let mut itens = consultar(&mut tx, &f, limite + 1).await?;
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
