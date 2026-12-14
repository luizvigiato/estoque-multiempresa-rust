//! `GET`/`POST /parceiros` e `GET`/`PUT /parceiros/{id}`.
use axum::{extract::State, http::StatusCode};
use dominio::{
    documentos::{Cnpj, Cpf},
    erros::CodigoErro,
    permissoes::Permissao,
    produtos::FiltroParceiros,
    produtos::{ParceiroEntrada, ParceiroSaida},
};
use serde_json::json;
use uuid::Uuid;

use super::{
    Ip, escapar_like, ip_de, objeto,
    produtos::{opcional, so_digitos},
    texto,
};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Json, Path, Query},
    estado::Estado,
};

type Linha = (
    Uuid,
    String,
    String,
    String,
    bool,
    bool,
    serde_json::Value,
    serde_json::Value,
    bool,
);

const COLUNAS: &str =
    "id, documento, tipo_documento, nome, fornecedor, cliente, endereco, contatos, ativo";

fn saida(l: Linha) -> ParceiroSaida {
    ParceiroSaida {
        id: l.0,
        documento: l.1,
        tipo_documento: l.2,
        nome: l.3,
        fornecedor: l.4,
        cliente: l.5,
        endereco: l.6,
        contatos: l.7,
        ativo: l.8,
        prazo_entrega_dias: None,
        prazo_pagamento_dias: None,
        situacao: None,
        motivo_bloqueio: None,
    }
}

/// Valida a entrada e devolve (documento so com digitos, tipo, nome).
fn validar(e: &ParceiroEntrada) -> Result<(String, &'static str, &str), ErroApi> {
    let invalido = |c: &str| ErroApi::com_campo(CodigoErro::DadosInvalidos, c);
    let d = so_digitos(&e.documento);
    let (doc, tipo) = match d.len() {
        11 => (Cpf::parse(&d).map(|c| c.digitos().to_owned()), "cpf"),
        14 => (Cnpj::parse(&d).map(|c| c.digitos().to_owned()), "cnpj"),
        _ => return Err(invalido("documento")),
    };
    let doc = doc.map_err(|_| invalido("documento"))?;
    let nome = texto(&e.nome, "nome")?;
    if !e.fornecedor && !e.cliente {
        return Err(invalido("fornecedor"));
    }
    objeto(&e.endereco, "endereco")?;
    objeto(&e.contatos, "contatos")?;
    Ok((doc, tipo, nome))
}

/// Lista parceiros por nome.
#[utoipa::path(get, path = "/parceiros", security(("bearer" = [])), params(FiltroParceiros), responses(
    (status = 200, body = Vec<ParceiroSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "DADOS_INVALIDOS (campo papel: fornecedor ou cliente)"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<FiltroParceiros>,
) -> Result<axum::Json<Vec<ParceiroSaida>>, ErroApi> {
    auth.exigir(Permissao::FornecedorVer)?;
    let papel = opcional(f.papel.as_deref());
    if papel
        .as_deref()
        .is_some_and(|p| !matches!(p, "fornecedor" | "cliente"))
    {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "papel"));
    }
    let busca = opcional(f.busca.as_deref()).map(|b| escapar_like(&b));
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // shortcut: lista inteira, sem paginacao; paginar por cursor (como /produtos) se os
    // parceiros de uma empresa passarem de alguns milhares.
    let linhas: Vec<Linha> = sqlx::query_as(&format!(
        "SELECT {COLUNAS} FROM parceiro \
         WHERE ($1::text IS NULL OR nome ILIKE '%' || $1 || '%' OR documento ILIKE '%' || $1 || '%') \
           AND ($2::text IS NULL OR ($2 = 'fornecedor' AND fornecedor) OR ($2 = 'cliente' AND cliente)) \
         ORDER BY nome, id"
    ))
    .bind(busca)
    .bind(papel)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(axum::Json(linhas.into_iter().map(saida).collect()))
}

/// Busca um parceiro da empresa.
#[utoipa::path(get, path = "/parceiros/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do parceiro")), responses(
    (status = 200, body = ParceiroSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
))]
pub async fn obter(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<ParceiroSaida>, ErroApi> {
    auth.exigir(Permissao::FornecedorVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let l: Linha = sqlx::query_as(&format!("SELECT {COLUNAS} FROM parceiro WHERE id = $1"))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(axum::Json(saida(l)))
}

/// Cria parceiro (CPF ou CNPJ; fornecedor e/ou cliente).
#[utoipa::path(post, path = "/parceiros", security(("bearer" = [])), request_body = ParceiroEntrada, responses(
    (status = 201, body = ParceiroSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 409, description = "CONFLITO (documento ja cadastrado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo documento, nome, fornecedor: nenhum papel, endereco ou contatos)"),
))]
pub async fn criar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<ParceiroEntrada>,
) -> Result<(StatusCode, axum::Json<ParceiroSaida>), ErroApi> {
    auth.exigir_global(Permissao::FornecedorEditar)?;
    let (doc, tipo, nome) = validar(&e)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let l: Linha = sqlx::query_as(&format!(
        // Task 3: nasce em_homologacao.
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, cliente, \
                               endereco, contatos, ativo, situacao_fornecedor) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, CASE WHEN $5 THEN 'ativo' END) \
         RETURNING {COLUNAS}"
    ))
    .bind(auth.ctx.empresa_id)
    .bind(doc)
    .bind(tipo)
    .bind(nome)
    .bind(e.fornecedor)
    .bind(e.cliente)
    .bind(&e.endereco)
    .bind(&e.contatos)
    .bind(e.ativo)
    .fetch_one(&mut *tx)
    .await?;
    let depois = saida(l);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "criar",
            entidade: "parceiro",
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

/// Atualiza parceiro.
#[utoipa::path(put, path = "/parceiros/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do parceiro")),
    request_body = ParceiroEntrada, responses(
    (status = 200, body = ParceiroSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (documento ja cadastrado; campo fornecedor: bloqueado nao perde o papel)"),
    (status = 422, description = "DADOS_INVALIDOS (campo documento, nome, fornecedor: nenhum papel, endereco ou contatos)"),
))]
pub async fn atualizar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<ParceiroEntrada>,
) -> Result<axum::Json<ParceiroSaida>, ErroApi> {
    auth.exigir_global(Permissao::FornecedorEditar)?;
    let (doc, tipo, nome) = validar(&e)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let antes: Linha = sqlx::query_as(&format!(
        "SELECT {COLUNAS} FROM parceiro WHERE id = $1 FOR UPDATE"
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let antes = saida(antes);
    // Bloqueio so sai com fornecedor.bloquear: tirar o papel seria um atalho.
    let situacao: Option<String> =
        sqlx::query_scalar("SELECT situacao_fornecedor FROM parceiro WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if !e.fornecedor && situacao.as_deref() == Some("bloqueado") {
        return Err(ErroApi::com_campo(CodigoErro::Conflito, "fornecedor"));
    }
    let l: Linha = sqlx::query_as(&format!(
        "UPDATE parceiro SET documento = $2, tipo_documento = $3, nome = $4, fornecedor = $5, \
                cliente = $6, endereco = $7, contatos = $8, ativo = $9, \
                situacao_fornecedor = CASE WHEN $5 THEN coalesce(situacao_fornecedor, 'em_homologacao') END, \
                motivo_bloqueio = CASE WHEN $5 THEN motivo_bloqueio END \
         WHERE id = $1 RETURNING {COLUNAS}"
    ))
    .bind(id)
    .bind(doc)
    .bind(tipo)
    .bind(nome)
    .bind(e.fornecedor)
    .bind(e.cliente)
    .bind(&e.endereco)
    .bind(&e.contatos)
    .bind(e.ativo)
    .fetch_one(&mut *tx)
    .await?;
    let depois = saida(l);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "atualizar",
            entidade: "parceiro",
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
