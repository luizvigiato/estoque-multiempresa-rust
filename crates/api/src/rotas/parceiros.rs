//! `GET`/`POST /parceiros`, `GET`/`PUT /parceiros/{id}`, `POST /parceiros/{id}/situacao` e
//! `GET`/`PUT /parceiros/{id}/produtos`.
use axum::{extract::State, http::StatusCode};
use dominio::{
    documentos::{Cnpj, Cpf},
    erros::CodigoErro,
    fornecedores::{SituacaoEntrada, SituacaoFornecedor, exige_motivo, transicao},
    permissoes::Permissao,
    produtos::FiltroParceiros,
    produtos::{ParceiroEntrada, ParceiroSaida, ProdutoSaida},
};
use serde_json::json;
use uuid::Uuid;

use super::{
    Ip, do_texto, escapar_like, ip_de, objeto, para_texto,
    produtos::{self, opcional, so_digitos},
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
    Option<i32>,
    Option<i32>,
    Option<String>,
    Option<String>,
);

const COLUNAS: &str = "id, documento, tipo_documento, nome, fornecedor, cliente, endereco, contatos, \
                       ativo, prazo_entrega_dias, prazo_pagamento_dias, situacao_fornecedor, \
                       motivo_bloqueio";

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
        prazo_entrega_dias: l.9,
        prazo_pagamento_dias: l.10,
        situacao: l.11.map(do_texto),
        motivo_bloqueio: l.12,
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
    for (v, campo) in [
        (e.prazo_entrega_dias, "prazo_entrega_dias"),
        (e.prazo_pagamento_dias, "prazo_pagamento_dias"),
    ] {
        if v.is_some_and(|d| !(0..=365).contains(&d)) {
            return Err(invalido(campo));
        }
    }
    Ok((doc, tipo, nome))
}

/// Lista parceiros por nome.
#[utoipa::path(get, path = "/parceiros", security(("bearer" = [])), params(FiltroParceiros), responses(
    (status = 200, body = Vec<ParceiroSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "DADOS_INVALIDOS (campo papel: fornecedor ou cliente; situacao invalida)"),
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
           AND ($3::text IS NULL OR situacao_fornecedor = $3) \
         ORDER BY nome, id"
    ))
    .bind(busca)
    .bind(papel)
    .bind(f.situacao.map(|s| para_texto(&s)))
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

/// Cria parceiro (CPF ou CNPJ; fornecedor e/ou cliente). Fornecedor nasce `em_homologacao`.
#[utoipa::path(post, path = "/parceiros", security(("bearer" = [])), request_body = ParceiroEntrada, responses(
    (status = 201, body = ParceiroSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 409, description = "CONFLITO (documento ja cadastrado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo documento, nome, fornecedor: nenhum papel, endereco, contatos, prazo_entrega_dias ou prazo_pagamento_dias: 0-365)"),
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
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, cliente, \
                               endereco, contatos, ativo, prazo_entrega_dias, prazo_pagamento_dias, \
                               situacao_fornecedor) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, \
                 CASE WHEN $5 THEN 'em_homologacao' END) \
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
    .bind(e.prazo_entrega_dias)
    .bind(e.prazo_pagamento_dias)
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
    (status = 422, description = "DADOS_INVALIDOS (campo documento, nome, fornecedor: nenhum papel, endereco, contatos, prazo_entrega_dias ou prazo_pagamento_dias: 0-365)"),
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
        "SELECT {COLUNAS} FROM parceiro WHERE id = $1 FOR NO KEY UPDATE"
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let antes = saida(antes);
    // Bloqueio so sai com fornecedor.bloquear: tirar o papel seria um atalho.
    if !e.fornecedor && antes.situacao == Some(SituacaoFornecedor::Bloqueado) {
        return Err(ErroApi::com_campo(CodigoErro::Conflito, "fornecedor"));
    }
    let l: Linha = sqlx::query_as(&format!(
        "UPDATE parceiro SET documento = $2, tipo_documento = $3, nome = $4, fornecedor = $5, \
                cliente = $6, endereco = $7, contatos = $8, ativo = $9, \
                prazo_entrega_dias = $10, prazo_pagamento_dias = $11, \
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
    .bind(e.prazo_entrega_dias)
    .bind(e.prazo_pagamento_dias)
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

/// Teto do motivo de bloqueio/desbloqueio, em caracteres.
const MAX_MOTIVO: usize = 500;

/// Muda a situacao do fornecedor. A permissao depende da transicao (`dominio::fornecedores`):
/// homologar, inativar e reativar com `fornecedor.editar`; bloquear e sair do bloqueio com
/// `fornecedor.bloquear` e motivo.
#[utoipa::path(post, path = "/parceiros/{id}/situacao", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do parceiro")),
    request_body = SituacaoEntrada, responses(
    (status = 200, body = ParceiroSaida),
    (status = 403, description = "PERMISSAO_NEGADA (fornecedor.editar ou fornecedor.bloquear, conforme a transicao)"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (campo situacao: transicao nao permitida ou mesma situacao)"),
    (status = 422, description = "DADOS_INVALIDOS (campo situacao: parceiro nao e fornecedor; motivo: obrigatorio ao bloquear ou desbloquear, ate 500 caracteres)"),
))]
pub async fn situacao(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<SituacaoEntrada>,
) -> Result<axum::Json<ParceiroSaida>, ErroApi> {
    // Sem nenhuma das duas nao ha transicao possivel: 403 antes de revelar o parceiro.
    if !auth
        .permissoes_globais
        .contains(&Permissao::FornecedorBloquear)
    {
        auth.exigir_global(Permissao::FornecedorEditar)?;
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let antes: Linha = sqlx::query_as(&format!(
        "SELECT {COLUNAS} FROM parceiro WHERE id = $1 FOR NO KEY UPDATE"
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let antes = saida(antes);
    let Some(de) = antes.situacao else {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "situacao"));
    };
    let Some(permissao) = transicao(de, e.situacao) else {
        return Err(ErroApi::com_campo(CodigoErro::Conflito, "situacao"));
    };
    auth.exigir_global(permissao)?;
    let motivo = if exige_motivo(de, e.situacao) {
        Some(texto(e.motivo.as_deref().unwrap_or_default(), "motivo")?.to_owned())
    } else {
        opcional(e.motivo.as_deref())
    };
    if motivo
        .as_ref()
        .is_some_and(|m| m.chars().count() > MAX_MOTIVO)
    {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "motivo"));
    }
    // `motivo_bloqueio` so existe enquanto bloqueado; o motivo de sair fica na auditoria.
    let l: Linha = sqlx::query_as(&format!(
        "UPDATE parceiro SET situacao_fornecedor = $2, \
                motivo_bloqueio = CASE WHEN $2 = 'bloqueado' THEN $3 END \
         WHERE id = $1 RETURNING {COLUNAS}"
    ))
    .bind(id)
    .bind(para_texto(&e.situacao))
    .bind(&motivo)
    .fetch_one(&mut *tx)
    .await?;
    let depois = saida(l);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "situacao",
            entidade: "parceiro",
            entidade_id: id.to_string(),
            antes: Some(json!({"situacao": de, "motivo": antes.motivo_bloqueio})),
            depois: Some(json!({"situacao": e.situacao, "motivo": motivo})),
            filial_id: None,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}

/// Produtos que o fornecedor fornece, por codigo.
#[utoipa::path(get, path = "/parceiros/{id}/produtos", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do parceiro")), responses(
    (status = 200, body = Vec<ProdutoSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
))]
pub async fn produtos(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<Vec<ProdutoSaida>>, ErroApi> {
    auth.exigir(Permissao::FornecedorVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    sqlx::query("SELECT 1 FROM parceiro WHERE id = $1")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let linhas: Vec<produtos::Linha> = sqlx::query_as(&format!(
        "SELECT {} FROM produto \
         WHERE id IN (SELECT produto_id FROM produto_fornecedor WHERE parceiro_id = $1) \
         ORDER BY codigo",
        produtos::COLUNAS
    ))
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(axum::Json(
        linhas.into_iter().map(produtos::saida).collect(),
    ))
}

/// Teto de `PUT /parceiros/{id}/produtos`.
const MAX_PRODUTOS: usize = 1000;

/// Substitui o conjunto de produtos fornecidos. Produto inativo e aceito: o vinculo e historico.
#[utoipa::path(put, path = "/parceiros/{id}/produtos", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do parceiro")),
    request_body = Vec<Uuid>, responses(
    (status = 204),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 422, description = "DADOS_INVALIDOS (campo produtos: parceiro nao e fornecedor, mais de 1000 ou produto fora da empresa)"),
))]
pub async fn definir_produtos(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(mut ids): Json<Vec<Uuid>>,
) -> Result<StatusCode, ErroApi> {
    auth.exigir_global(Permissao::FornecedorEditar)?;
    let invalido = || ErroApi::com_campo(CodigoErro::DadosInvalidos, "produtos");
    ids.sort_unstable();
    ids.dedup();
    if ids.len() > MAX_PRODUTOS {
        return Err(invalido());
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let fornecedor: bool =
        sqlx::query_scalar("SELECT fornecedor FROM parceiro WHERE id = $1 FOR NO KEY UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if !fornecedor {
        return Err(invalido());
    }
    // RLS esconde produtos de outra empresa: contam como inexistentes.
    let achados: i64 = sqlx::query_scalar("SELECT count(*) FROM produto WHERE id = ANY($1)")
        .bind(&ids)
        .fetch_one(&mut *tx)
        .await?;
    if usize::try_from(achados).ok() != Some(ids.len()) {
        return Err(invalido());
    }
    let mut antes: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM produto_fornecedor WHERE parceiro_id = $1 RETURNING produto_id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    antes.sort_unstable();
    sqlx::query(
        "INSERT INTO produto_fornecedor (empresa_id, parceiro_id, produto_id) \
         SELECT $1, $2, unnest($3::uuid[])",
    )
    .bind(auth.ctx.empresa_id)
    .bind(id)
    .bind(&ids)
    .execute(&mut *tx)
    .await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "atualizar",
            entidade: "produto_fornecedor",
            entidade_id: id.to_string(),
            antes: Some(json!({ "produtos": antes })),
            depois: Some(json!({ "produtos": ids })),
            filial_id: None,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
