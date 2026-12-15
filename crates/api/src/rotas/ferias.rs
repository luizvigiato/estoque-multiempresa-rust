//! `GET`/`POST /colaboradores/{id}/ferias` e `POST /ferias/{id}/cancelar`.
//!
//! Ferias sao so registro: inserir e cancelar com motivo (definitivo). A sobreposicao de
//! periodos nao cancelados e barrada pelo banco (`ferias_sem_sobreposicao`), inclusive entre
//! requisicoes simultaneas. Visibilidade como em `/colaboradores` (fora do alcance = 404).
use axum::{extract::State, http::StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use dominio::{
    erros::CodigoErro,
    permissoes::Permissao,
    rh::{CancelamentoEntrada, FeriasEntrada, FeriasSaida},
};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    Ip,
    colaboradores::{exigir_alguma, exigir_na, lotacao},
    do_texto, ip_de, para_texto,
    produtos::opcional,
};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Json, Path},
    estado::Estado,
};

type Linha = (
    Uuid,
    String,
    NaiveDate,
    NaiveDate,
    i32,
    Option<String>,
    Option<DateTime<Utc>>,
    Option<String>,
    String,
    DateTime<Utc>,
);

const SELECT: &str = "SELECT f.id, f.tipo, f.inicio, f.fim, f.dias, f.observacao, f.cancelada_em, \
       f.motivo_cancelamento, u.email, f.criado_em \
       FROM ferias f JOIN usuario u ON u.id = f.registrado_por";

fn saida(l: Linha) -> FeriasSaida {
    FeriasSaida {
        id: l.0,
        tipo: do_texto(l.1),
        inicio: l.2,
        fim: l.3,
        dias: l.4,
        observacao: l.5,
        cancelada_em: l.6,
        motivo_cancelamento: l.7,
        registrado_por_email: l.8,
        criado_em: l.9,
    }
}

async fn buscar(tx: &mut PgConnection, id: Uuid) -> Result<FeriasSaida, ErroApi> {
    let l: Linha = sqlx::query_as(&format!("{SELECT} WHERE f.id = $1"))
        .bind(id)
        .fetch_one(tx)
        .await?;
    Ok(saida(l))
}

/// Periodo na auditoria: a saida mais o colaborador (que a saida nao repete).
fn auditado(f: &FeriasSaida, colaborador: Uuid) -> serde_json::Value {
    let mut v = json!(f);
    v["colaborador_id"] = json!(colaborador);
    v
}

/// Periodos do colaborador (cancelados inclusive), mais recentes primeiro.
#[utoipa::path(get, path = "/colaboradores/{id}/ferias", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do colaborador")), responses(
    (status = 200, body = Vec<FeriasSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO (inclusive lotado fora das filiais com rh.ver)"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<Vec<FeriasSaida>>, ErroApi> {
    exigir_alguma(&auth, Permissao::RhVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    lotacao(&mut tx, &auth, id, false).await?;
    let linhas: Vec<Linha> = sqlx::query_as(&format!(
        "{SELECT} WHERE f.colaborador_id = $1 ORDER BY f.inicio DESC, f.id DESC"
    ))
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(axum::Json(linhas.into_iter().map(saida).collect()))
}

/// Registra um periodo (`dias` calculado). Colaborador desligado nao recebe ferias novas.
#[utoipa::path(post, path = "/colaboradores/{id}/ferias", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do colaborador")),
    request_body = FeriasEntrada, responses(
    (status = 201, body = FeriasSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (campo inicio: sobrepoe periodo nao cancelado; colaborador_id: desligado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo fim: antes do inicio ou acima de 30 dias, 10 no abono; observacao: ate 1000 caracteres)"),
))]
pub async fn registrar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<FeriasEntrada>,
) -> Result<(StatusCode, axum::Json<FeriasSaida>), ErroApi> {
    exigir_alguma(&auth, Permissao::RhEditar)?;
    e.validar()
        .map_err(|c| ErroApi::com_campo(CodigoErro::DadosInvalidos, c))?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // Trava antes de conferir a visibilidade para que a lotacao conferida seja a que vale
    // ate o commit; FOR SHARE tambem faz um desligamento concorrente esperar ou ja ter
    // terminado. Inexistente aqui = 404, como fora do alcance.
    let situacao: String =
        sqlx::query_scalar("SELECT situacao FROM colaborador WHERE id = $1 FOR SHARE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    let filial = lotacao(&mut tx, &auth, id, false).await?;
    exigir_na(&auth, Permissao::RhEditar, filial)?;
    if situacao == "desligado" {
        return Err(ErroApi::com_campo(CodigoErro::Conflito, "colaborador_id"));
    }
    let novo: Uuid = sqlx::query_scalar(
        "INSERT INTO ferias (empresa_id, colaborador_id, tipo, inicio, fim, observacao, \
                             registrado_por) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
    )
    .bind(auth.ctx.empresa_id)
    .bind(id)
    .bind(para_texto(&e.tipo))
    .bind(e.inicio)
    .bind(e.fim)
    .bind(opcional(e.observacao.as_deref()))
    .bind(auth.ctx.usuario_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.code().as_deref() == Some("23P01") => {
            ErroApi::com_campo(CodigoErro::Conflito, "inicio")
        }
        _ => e.into(),
    })?;
    let depois = buscar(&mut tx, novo).await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "criar",
            entidade: "ferias",
            entidade_id: novo.to_string(),
            antes: None,
            depois: Some(auditado(&depois, id)),
            filial_id: filial,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, axum::Json(depois)))
}

/// Cancela o periodo (definitivo; libera as datas para um registro novo).
#[utoipa::path(post, path = "/ferias/{id}/cancelar", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do periodo de ferias")),
    request_body = CancelamentoEntrada, responses(
    (status = 200, body = FeriasSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO (inclusive colaborador lotado fora das filiais com rh.ver)"),
    (status = 409, description = "CONFLITO (ja cancelado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo motivo: obrigatorio, ate 500 caracteres)"),
))]
pub async fn cancelar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<CancelamentoEntrada>,
) -> Result<axum::Json<FeriasSaida>, ErroApi> {
    exigir_alguma(&auth, Permissao::RhEditar)?;
    let motivo = e.motivo.trim();
    if !(1..=500).contains(&motivo.chars().count()) {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "motivo"));
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let (colaborador, cancelada): (Uuid, bool) = sqlx::query_as(
        "SELECT colaborador_id, cancelada_em IS NOT NULL FROM ferias WHERE id = $1 \
         FOR NO KEY UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let filial = lotacao(&mut tx, &auth, colaborador, false).await?;
    exigir_na(&auth, Permissao::RhEditar, filial)?;
    // Sem isso o trigger `ferias_cancelamento_definitivo` viraria erro interno.
    if cancelada {
        return Err(ErroApi::novo(CodigoErro::Conflito));
    }
    let antes = buscar(&mut tx, id).await?;
    sqlx::query(
        "UPDATE ferias SET cancelada_em = now(), cancelada_por = $2, motivo_cancelamento = $3 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(auth.ctx.usuario_id)
    .bind(motivo)
    .execute(&mut *tx)
    .await?;
    let depois = buscar(&mut tx, id).await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "cancelar",
            entidade: "ferias",
            entidade_id: id.to_string(),
            antes: Some(auditado(&antes, colaborador)),
            depois: Some(auditado(&depois, colaborador)),
            filial_id: filial,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}
