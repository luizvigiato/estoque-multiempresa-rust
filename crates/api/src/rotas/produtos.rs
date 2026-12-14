//! `GET`/`POST /produtos`, `GET`/`PUT /produtos/{id}` e `PUT /produtos/{id}/minimo`.
use axum::{extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use dominio::{
    documentos::validar_ean13,
    erros::CodigoErro,
    permissoes::Permissao,
    produtos::{
        FiltroProdutos, MinimoEntrada, ProdutoEntrada, ProdutoSaida, Unidade, validar_ncm,
        validar_quantidade,
    },
};
use rust_decimal::Decimal;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Ip, ip_de, texto};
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
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<Uuid>,
    String,
    bool,
    DateTime<Utc>,
);

const COLUNAS: &str = "id, codigo, ean::text, descricao, unidade, ncm::text, categoria, \
                       fornecedor_principal_id, rastreio, ativo, criado_em";

/// Enum serde <-> texto do banco (`UNIDADE` / `snake_case`).
fn para_texto<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn do_texto<T: DeserializeOwned>(s: String) -> T {
    serde_json::from_value(serde_json::Value::String(s)).expect("valor do banco validado por CHECK")
}

fn saida(l: Linha) -> ProdutoSaida {
    ProdutoSaida {
        id: l.0,
        codigo: l.1,
        ean: l.2,
        descricao: l.3,
        unidade: do_texto(l.4),
        ncm: l.5,
        categoria: l.6,
        fornecedor_principal_id: l.7,
        rastreio: do_texto(l.8),
        ativo: l.9,
        criado_em: l.10,
    }
}

/// Texto opcional: aparado; vazio vira `None`.
pub(crate) fn opcional(v: Option<&str>) -> Option<String> {
    v.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

pub(crate) fn so_digitos(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// Campos normalizados de um produto, prontos para gravar.
struct Dados {
    codigo: String,
    ean: Option<String>,
    descricao: String,
    ncm: Option<String>,
    categoria: Option<String>,
}

fn validar(e: &ProdutoEntrada) -> Result<Dados, ErroApi> {
    let invalido = |c: &str| ErroApi::com_campo(CodigoErro::DadosInvalidos, c);
    let ean = opcional(e.ean.as_deref()).map(|v| so_digitos(&v));
    if let Some(v) = &ean {
        validar_ean13(v).map_err(|_| invalido("ean"))?;
    }
    let ncm = opcional(e.ncm.as_deref()).map(|v| so_digitos(&v));
    if ncm.as_deref().is_some_and(|v| !validar_ncm(v)) {
        return Err(invalido("ncm"));
    }
    Ok(Dados {
        codigo: texto(&e.codigo, "codigo")?.to_owned(),
        ean,
        descricao: texto(&e.descricao, "descricao")?.to_owned(),
        ncm,
        categoria: opcional(e.categoria.as_deref()),
    })
}

/// O fornecedor principal precisa existir (RLS esconde outra empresa) e ser fornecedor.
async fn checar_fornecedor(tx: &mut PgConnection, id: Option<Uuid>) -> Result<(), ErroApi> {
    let Some(id) = id else { return Ok(()) };
    let ok: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM parceiro WHERE id = $1 AND fornecedor)")
            .bind(id)
            .fetch_one(tx)
            .await?;
    if ok {
        Ok(())
    } else {
        Err(ErroApi::com_campo(
            CodigoErro::DadosInvalidos,
            "fornecedor_principal_id",
        ))
    }
}

/// Escapa `%`, `_` e `\` para uso literal em `LIKE`.
fn escapar_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Lista produtos por `codigo`; `busca` procura em codigo, EAN e descricao.
#[utoipa::path(get, path = "/produtos", security(("bearer" = [])), params(FiltroProdutos), responses(
    (status = 200, body = Vec<ProdutoSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "DADOS_INVALIDOS (parametro malformado)"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<FiltroProdutos>,
) -> Result<axum::Json<Vec<ProdutoSaida>>, ErroApi> {
    auth.exigir(Permissao::ProdutoVer)?;
    let busca = opcional(f.busca.as_deref()).map(|b| escapar_like(&b));
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let linhas: Vec<Linha> = sqlx::query_as(&format!(
        "SELECT {COLUNAS} FROM produto \
         WHERE ($1::text IS NULL OR codigo ILIKE '%' || $1 || '%' \
                OR ean::text ILIKE '%' || $1 || '%' OR descricao ILIKE '%' || $1 || '%') \
           AND ($2::bool IS NULL OR ativo = $2) \
           AND ($3::text IS NULL OR codigo > $3) \
         ORDER BY codigo LIMIT $4"
    ))
    .bind(busca)
    .bind(f.ativos)
    .bind(f.apos_codigo)
    .bind(f.limite.unwrap_or(50).clamp(1, 200))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(axum::Json(linhas.into_iter().map(saida).collect()))
}

/// Busca um produto da empresa.
#[utoipa::path(get, path = "/produtos/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do produto")), responses(
    (status = 200, body = ProdutoSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
))]
pub async fn obter(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<ProdutoSaida>, ErroApi> {
    auth.exigir(Permissao::ProdutoVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let l: Linha = sqlx::query_as(&format!("SELECT {COLUNAS} FROM produto WHERE id = $1"))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(axum::Json(saida(l)))
}

/// Cria produto.
#[utoipa::path(post, path = "/produtos", security(("bearer" = [])), request_body = ProdutoEntrada, responses(
    (status = 201, body = ProdutoSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 409, description = "CONFLITO (codigo ou EAN ja cadastrado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo codigo, descricao, ean, ncm ou fornecedor_principal_id)"),
))]
pub async fn criar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<ProdutoEntrada>,
) -> Result<(StatusCode, axum::Json<ProdutoSaida>), ErroApi> {
    auth.exigir_global(Permissao::ProdutoEditar)?;
    let d = validar(&e)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    checar_fornecedor(&mut tx, e.fornecedor_principal_id).await?;
    let l: Linha = sqlx::query_as(&format!(
        "INSERT INTO produto (empresa_id, codigo, ean, descricao, unidade, ncm, categoria, \
                              fornecedor_principal_id, rastreio, ativo) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING {COLUNAS}"
    ))
    .bind(auth.ctx.empresa_id)
    .bind(d.codigo)
    .bind(d.ean)
    .bind(d.descricao)
    .bind(para_texto(&e.unidade))
    .bind(d.ncm)
    .bind(d.categoria)
    .bind(e.fornecedor_principal_id)
    .bind(para_texto(&e.rastreio))
    .bind(e.ativo)
    .fetch_one(&mut *tx)
    .await?;
    let depois = saida(l);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "criar",
            entidade: "produto",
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

/// Atualiza produto; o `rastreio` nao muda depois de haver movimentacao.
#[utoipa::path(put, path = "/produtos/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do produto")),
    request_body = ProdutoEntrada, responses(
    (status = 200, body = ProdutoSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (codigo/EAN ja cadastrado; campo rastreio: produto ja movimentado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo codigo, descricao, ean, ncm ou fornecedor_principal_id)"),
))]
pub async fn atualizar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<ProdutoEntrada>,
) -> Result<axum::Json<ProdutoSaida>, ErroApi> {
    auth.exigir_global(Permissao::ProdutoEditar)?;
    let d = validar(&e)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let antes: Linha = sqlx::query_as(&format!(
        "SELECT {COLUNAS} FROM produto WHERE id = $1 FOR UPDATE"
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let antes = saida(antes);
    checar_fornecedor(&mut tx, e.fornecedor_principal_id).await?;
    if antes.rastreio != e.rastreio {
        let movimentado: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM movimentacao WHERE produto_id = $1)")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        if movimentado {
            return Err(ErroApi::com_campo(CodigoErro::Conflito, "rastreio"));
        }
    }
    let l: Linha = sqlx::query_as(&format!(
        "UPDATE produto SET codigo = $2, ean = $3, descricao = $4, unidade = $5, ncm = $6, \
                categoria = $7, fornecedor_principal_id = $8, rastreio = $9, ativo = $10 \
         WHERE id = $1 RETURNING {COLUNAS}"
    ))
    .bind(id)
    .bind(d.codigo)
    .bind(d.ean)
    .bind(d.descricao)
    .bind(para_texto(&e.unidade))
    .bind(d.ncm)
    .bind(d.categoria)
    .bind(e.fornecedor_principal_id)
    .bind(para_texto(&e.rastreio))
    .bind(e.ativo)
    .fetch_one(&mut *tx)
    .await?;
    let depois = saida(l);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "atualizar",
            entidade: "produto",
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

/// Define o estoque minimo do produto na filial ativa; `0` remove.
#[utoipa::path(put, path = "/produtos/{id}/minimo", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do produto")),
    request_body = MinimoEntrada, responses(
    (status = 204, description = "Minimo gravado"),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 422, description = "FILIAL_OBRIGATORIA; DADOS_INVALIDOS (campo quantidade)"),
))]
pub async fn minimo(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<MinimoEntrada>,
) -> Result<StatusCode, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::ProdutoEditar)?;
    let q = e.quantidade;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let unidade: String = sqlx::query_scalar("SELECT unidade FROM produto WHERE id = $1")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    if q < Decimal::ZERO
        || (!q.is_zero() && validar_quantidade(q, do_texto::<Unidade>(unidade)).is_err())
    {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "quantidade"));
    }
    let antes: Option<Decimal> = sqlx::query_scalar(
        "SELECT quantidade FROM produto_minimo WHERE filial_id = $1 AND produto_id = $2 FOR UPDATE",
    )
    .bind(filial)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if q.is_zero() {
        sqlx::query("DELETE FROM produto_minimo WHERE filial_id = $1 AND produto_id = $2")
            .bind(filial)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query(
            "INSERT INTO produto_minimo (empresa_id, filial_id, produto_id, quantidade) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (filial_id, produto_id) DO UPDATE SET quantidade = EXCLUDED.quantidade",
        )
        .bind(auth.ctx.empresa_id)
        .bind(filial)
        .bind(id)
        .bind(q)
        .execute(&mut *tx)
        .await?;
    }
    if antes.is_some() || !q.is_zero() {
        auditoria::registrar(
            &mut tx,
            &auth.ctx,
            Evento {
                acao: if antes.is_some() {
                    "atualizar"
                } else {
                    "criar"
                },
                entidade: "produto_minimo",
                entidade_id: id.to_string(),
                antes: antes.map(|a| json!({ "quantidade": a.to_string() })),
                depois: (!q.is_zero()).then(|| json!({ "quantidade": q.to_string() })),
                filial_id: Some(filial),
                ip: ip_de(&ip),
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
