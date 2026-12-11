//! `GET`/`POST /filiais` e `PUT /filiais/{id}`.
use axum::{extract::State, http::StatusCode};
use dominio::{
    cadastros::{FilialAtualizacao, FilialEntrada, FilialSaida},
    documentos::Cnpj,
    erros::CodigoErro,
    permissoes::Permissao,
};
use serde_json::json;
use uuid::Uuid;

use super::{Ip, ip_de, objeto, texto};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Json, Path},
    estado::Estado,
};

type Linha = (Uuid, String, String, serde_json::Value, bool, bool);

const COLUNAS: &str = "id, nome, cnpj, endereco, matriz, ativa";

fn saida(l: Linha) -> FilialSaida {
    FilialSaida {
        id: l.0,
        nome: l.1,
        cnpj: l.2,
        endereco: l.3,
        matriz: l.4,
        ativa: l.5,
    }
}

/// Lista todas as filiais da empresa, ativas ou nao.
#[utoipa::path(get, path = "/filiais", security(("bearer" = [])), responses(
    (status = 200, body = Vec<FilialSaida>),
    (status = 401, description = "NAO_AUTENTICADO"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
) -> Result<axum::Json<Vec<FilialSaida>>, ErroApi> {
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let linhas: Vec<Linha> = sqlx::query_as(&format!(
        "SELECT {COLUNAS} FROM filial ORDER BY matriz DESC, nome, id"
    ))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(axum::Json(linhas.into_iter().map(saida).collect()))
}

/// Cria filial; o CNPJ precisa ter a mesma raiz da matriz.
#[utoipa::path(post, path = "/filiais", security(("bearer" = [])), request_body = FilialEntrada, responses(
    (status = 201, body = FilialSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 409, description = "CONFLITO (CNPJ ja cadastrado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo nome, endereco ou cnpj: invalido ou raiz diferente da matriz)"),
))]
pub async fn criar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<FilialEntrada>,
) -> Result<(StatusCode, axum::Json<FilialSaida>), ErroApi> {
    auth.exigir_global(Permissao::EmpresaEditar)?;
    let nome = texto(&e.nome, "nome")?;
    objeto(&e.endereco, "endereco")?;
    let cnpj_invalido = || ErroApi::com_campo(CodigoErro::DadosInvalidos, "cnpj");
    let cnpj = Cnpj::parse(&e.cnpj).map_err(|_| cnpj_invalido())?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let cnpj_matriz: String = sqlx::query_scalar("SELECT cnpj FROM filial WHERE matriz")
        .fetch_one(&mut *tx)
        .await?;
    if cnpj_matriz.get(..8) != Some(cnpj.raiz()) {
        return Err(cnpj_invalido());
    }
    let l: Linha = sqlx::query_as(&format!(
        "INSERT INTO filial (empresa_id, nome, cnpj, endereco) VALUES ($1, $2, $3, $4) \
         RETURNING {COLUNAS}"
    ))
    .bind(auth.ctx.empresa_id)
    .bind(nome)
    .bind(cnpj.digitos())
    .bind(&e.endereco)
    .fetch_one(&mut *tx)
    .await?;
    let depois = saida(l);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "criar",
            entidade: "filial",
            entidade_id: depois.id.to_string(),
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

/// Atualiza nome, endereco e situacao; o CNPJ e imutavel e a matriz nao pode ser desativada.
#[utoipa::path(put, path = "/filiais/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id da filial")),
    request_body = FilialAtualizacao, responses(
    (status = 200, body = FilialSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 422, description = "DADOS_INVALIDOS (campo nome, endereco ou ativa: matriz nao pode ser desativada)"),
))]
pub async fn atualizar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<FilialAtualizacao>,
) -> Result<axum::Json<FilialSaida>, ErroApi> {
    auth.exigir_global(Permissao::EmpresaEditar)?;
    let nome = texto(&e.nome, "nome")?;
    objeto(&e.endereco, "endereco")?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let antes: Linha = sqlx::query_as(&format!(
        "SELECT {COLUNAS} FROM filial WHERE id = $1 FOR UPDATE"
    ))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ErroApi::novo(CodigoErro::NaoEncontrado))?;
    let antes = saida(antes);
    if antes.matriz && !e.ativa {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "ativa"));
    }
    let depois: Linha = sqlx::query_as(&format!(
        "UPDATE filial SET nome = $2, endereco = $3, ativa = $4 WHERE id = $1 \
         RETURNING {COLUNAS}"
    ))
    .bind(id)
    .bind(nome)
    .bind(&e.endereco)
    .bind(e.ativa)
    .fetch_one(&mut *tx)
    .await?;
    let depois = saida(depois);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "atualizar",
            entidade: "filial",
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
