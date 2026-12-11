//! `GET`/`POST /perfis`, `PUT`/`DELETE /perfis/{id}`.
use std::str::FromStr;

use axum::{extract::State, http::StatusCode};
use dominio::{
    cadastros::{PerfilEntrada, PerfilSaida},
    erros::CodigoErro,
    permissoes::Permissao,
};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Ip, ip_de};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Json, Path},
    estado::Estado,
};

async fn buscar(c: &mut PgConnection, id: Option<Uuid>) -> Result<Vec<PerfilSaida>, ErroApi> {
    let linhas: Vec<(Uuid, String, Vec<String>)> = sqlx::query_as(
        "SELECT p.id, p.nome, \
           coalesce(array_agg(pp.permissao ORDER BY pp.permissao) FILTER (WHERE pp.permissao IS NOT NULL), '{}') \
         FROM perfil p LEFT JOIN perfil_permissao pp ON pp.perfil_id = p.id \
         WHERE ($1::uuid IS NULL OR p.id = $1) GROUP BY p.id, p.nome ORDER BY p.nome, p.id",
    )
    .bind(id)
    .fetch_all(c)
    .await?;
    Ok(linhas
        .into_iter()
        .map(|(id, nome, textos)| PerfilSaida {
            id,
            nome,
            // Mesmo criterio de `carregar_atribuicoes`: texto desconhecido no banco e ignorado.
            permissoes: textos.iter().filter_map(|t| t.parse().ok()).collect(),
        })
        .collect())
}

/// Valida nome e permissoes; devolve as permissoes sem repeticao.
fn validar(e: &PerfilEntrada) -> Result<Vec<&'static str>, ErroApi> {
    if e.nome.trim().is_empty() {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "nome"));
    }
    let mut ps = e
        .permissoes
        .iter()
        .map(|p| Permissao::from_str(p).map(Permissao::as_str))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ErroApi::com_campo(CodigoErro::DadosInvalidos, "permissoes"))?;
    ps.sort_unstable();
    ps.dedup();
    Ok(ps)
}

async fn gravar_permissoes(
    c: &mut PgConnection,
    empresa: Uuid,
    id: Uuid,
    ps: &[&str],
) -> Result<(), ErroApi> {
    sqlx::query("DELETE FROM perfil_permissao WHERE perfil_id = $1")
        .bind(id)
        .execute(&mut *c)
        .await?;
    for p in ps {
        sqlx::query(
            "INSERT INTO perfil_permissao (perfil_id, empresa_id, permissao) VALUES ($1, $2, $3)",
        )
        .bind(id)
        .bind(empresa)
        .bind(p)
        .execute(&mut *c)
        .await?;
    }
    Ok(())
}

/// Lista os perfis da empresa com suas permissoes.
#[utoipa::path(get, path = "/perfis", security(("bearer" = [])), responses(
    (status = 200, body = Vec<PerfilSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
) -> Result<axum::Json<Vec<PerfilSaida>>, ErroApi> {
    auth.exigir_global(Permissao::UsuarioGerenciar)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let v = buscar(&mut tx, None).await?;
    tx.commit().await?;
    Ok(axum::Json(v))
}

/// Cria perfil.
#[utoipa::path(post, path = "/perfis", security(("bearer" = [])), request_body = PerfilEntrada, responses(
    (status = 201, body = PerfilSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 409, description = "CONFLITO (nome ja existe)"),
    (status = 422, description = "DADOS_INVALIDOS (campo nome ou permissoes)"),
))]
pub async fn criar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<PerfilEntrada>,
) -> Result<(StatusCode, axum::Json<PerfilSaida>), ErroApi> {
    auth.exigir_global(Permissao::UsuarioGerenciar)?;
    let ps = validar(&e)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let id: Uuid =
        sqlx::query_scalar("INSERT INTO perfil (empresa_id, nome) VALUES ($1, $2) RETURNING id")
            .bind(auth.ctx.empresa_id)
            .bind(e.nome.trim())
            .fetch_one(&mut *tx)
            .await?;
    gravar_permissoes(&mut tx, auth.ctx.empresa_id, id, &ps).await?;
    let depois = buscar(&mut tx, Some(id)).await?.remove(0);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "criar",
            entidade: "perfil",
            entidade_id: id.to_string(),
            antes: None,
            depois: Some(json!(depois)),
            filial_id: None,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, axum::Json(depois)))
}

/// Substitui nome e conjunto de permissoes.
#[utoipa::path(put, path = "/perfis/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do perfil")),
    request_body = PerfilEntrada, responses(
    (status = 200, body = PerfilSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (nome ja existe)"),
    (status = 422, description = "DADOS_INVALIDOS (campo nome ou permissoes)"),
))]
pub async fn atualizar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<PerfilEntrada>,
) -> Result<axum::Json<PerfilSaida>, ErroApi> {
    auth.exigir_global(Permissao::UsuarioGerenciar)?;
    let ps = validar(&e)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM perfil WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ErroApi::novo(CodigoErro::NaoEncontrado))?;
    let antes = buscar(&mut tx, Some(id)).await?.remove(0);
    sqlx::query("UPDATE perfil SET nome = $2 WHERE id = $1")
        .bind(id)
        .bind(e.nome.trim())
        .execute(&mut *tx)
        .await?;
    gravar_permissoes(&mut tx, auth.ctx.empresa_id, id, &ps).await?;
    // Quem edita nao pode perder a propria gestao global de usuarios.
    let mantem: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM atribuicao a JOIN perfil_permissao pp ON pp.perfil_id = a.perfil_id \
         WHERE a.usuario_id = $1 AND a.filial_id IS NULL AND pp.permissao = $2)",
    )
    .bind(auth.ctx.usuario_id)
    .bind(Permissao::UsuarioGerenciar.as_str())
    .fetch_one(&mut *tx)
    .await?;
    if !mantem {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "permissoes"));
    }
    let depois = buscar(&mut tx, Some(id)).await?.remove(0);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "atualizar",
            entidade: "perfil",
            entidade_id: id.to_string(),
            antes: Some(json!(antes)),
            depois: Some(json!(depois)),
            filial_id: None,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}

/// Exclui perfil que nenhuma atribuicao usa.
#[utoipa::path(delete, path = "/perfis/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do perfil")), responses(
    (status = 204),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (perfil em uso)"),
))]
pub async fn excluir(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ErroApi> {
    auth.exigir_global(Permissao::UsuarioGerenciar)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM perfil WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ErroApi::novo(CodigoErro::NaoEncontrado))?;
    let em_uso: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM atribuicao WHERE perfil_id = $1)")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if em_uso {
        return Err(ErroApi::novo(CodigoErro::Conflito));
    }
    let antes = buscar(&mut tx, Some(id)).await?.remove(0);
    sqlx::query("DELETE FROM perfil WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "excluir",
            entidade: "perfil",
            entidade_id: id.to_string(),
            antes: Some(json!(antes)),
            depois: None,
            filial_id: None,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
