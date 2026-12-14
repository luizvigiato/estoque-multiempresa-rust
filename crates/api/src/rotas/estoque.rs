//! Saldos, lotes (FEFO), series em estoque, ajustes e linha do tempo do produto.
use axum::{extract::State, http::StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use dominio::{
    erros::CodigoErro,
    estoque::{
        AjusteEntrada, ItemNotaEntrada, LoteSaldo, MovimentacaoSaida, SaldoSaida, TipoMovimentacao,
    },
    permissoes::Permissao,
    produtos::Unidade,
};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    Ip, do_texto, escapar_like, ip_de,
    notas::{resolver_lotes, validar_itens},
    produtos::opcional,
    texto,
};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Json, Path, Query},
    estado::Estado,
    estoque::{Movimento, movimentar, resolver_series_entrada, resolver_series_saida},
};

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FiltroSaldos {
    pub busca: Option<String>,
    pub abaixo_minimo: Option<bool>,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PorProduto {
    pub produto_id: Uuid,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FiltroTempo {
    /// So as movimentacoes deste numero de serie.
    pub serie: Option<String>,
}

type LinhaSaldo = (
    Uuid,
    String,
    String,
    String,
    Decimal,
    Decimal,
    Decimal,
    Option<Decimal>,
);

/// Saldos da filial ativa: produtos ativos com saldo ou com minimo definido.
/// `valor = round(quantidade * custo_medio, 2)` (meio para longe do zero, como o banco).
#[utoipa::path(get, path = "/estoque/saldos", security(("bearer" = [])), params(FiltroSaldos), responses(
    (status = 200, body = Vec<SaldoSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "FILIAL_OBRIGATORIA; DADOS_INVALIDOS (parametro malformado)"),
))]
pub async fn saldos(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<FiltroSaldos>,
) -> Result<axum::Json<Vec<SaldoSaida>>, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::ProdutoVer)?;
    let busca = opcional(f.busca.as_deref()).map(|b| escapar_like(&b));
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let linhas: Vec<LinhaSaldo> = sqlx::query_as(
        "SELECT p.id, p.codigo, p.descricao, p.unidade, coalesce(s.quantidade, 0), \
                coalesce(s.custo_medio, 0), \
                round(coalesce(s.quantidade, 0) * coalesce(s.custo_medio, 0), 2), m.quantidade \
         FROM produto p \
         LEFT JOIN saldo s ON s.produto_id = p.id AND s.filial_id = $1 \
         LEFT JOIN produto_minimo m ON m.produto_id = p.id AND m.filial_id = $1 \
         WHERE (coalesce(s.quantidade, 0) > 0 OR (p.ativo AND m.quantidade IS NOT NULL)) \
           AND ($2::text IS NULL OR p.codigo ILIKE '%' || $2 || '%' \
                OR p.ean::text ILIKE '%' || $2 || '%' OR p.descricao ILIKE '%' || $2 || '%') \
           AND (NOT $3 OR coalesce(s.quantidade, 0) < m.quantidade) \
         ORDER BY p.codigo",
    )
    .bind(filial)
    .bind(busca)
    .bind(f.abaixo_minimo.unwrap_or(false))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(axum::Json(
        linhas
            .into_iter()
            .map(|l| SaldoSaida {
                produto_id: l.0,
                codigo: l.1,
                descricao: l.2,
                unidade: do_texto::<Unidade>(l.3),
                quantidade: l.4,
                custo_medio: l.5,
                valor: l.6,
                minimo: l.7,
                abaixo_minimo: l.7.is_some_and(|m| l.4 < m),
            })
            .collect(),
    ))
}

/// Lotes do produto com saldo na filial ativa, em ordem FEFO (vence primeiro, sem validade por ultimo).
#[utoipa::path(get, path = "/estoque/lotes", security(("bearer" = [])), params(PorProduto), responses(
    (status = 200, body = Vec<LoteSaldo>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "FILIAL_OBRIGATORIA; DADOS_INVALIDOS (produto_id ausente ou malformado)"),
))]
pub async fn lotes(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<PorProduto>,
) -> Result<axum::Json<Vec<LoteSaldo>>, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::ProdutoVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let linhas: Vec<(Uuid, String, Option<NaiveDate>, Decimal)> = sqlx::query_as(
        "SELECT l.id, l.codigo, l.validade, sl.quantidade \
         FROM saldo_lote sl JOIN lote l ON l.id = sl.lote_id \
         WHERE sl.filial_id = $1 AND l.produto_id = $2 AND sl.quantidade > 0 \
         ORDER BY l.validade NULLS LAST, l.codigo",
    )
    .bind(filial)
    .bind(f.produto_id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(axum::Json(
        linhas
            .into_iter()
            .map(|l| LoteSaldo {
                lote_id: l.0,
                codigo: l.1,
                validade: l.2,
                quantidade: l.3,
            })
            .collect(),
    ))
}

/// Numeros de serie do produto em estoque na filial ativa.
#[utoipa::path(get, path = "/estoque/series", security(("bearer" = [])), params(PorProduto), responses(
    (status = 200, body = Vec<String>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "FILIAL_OBRIGATORIA; DADOS_INVALIDOS (produto_id ausente ou malformado)"),
))]
pub async fn series(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<PorProduto>,
) -> Result<axum::Json<Vec<String>>, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::ProdutoVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let numeros = sqlx::query_scalar(
        "SELECT numero FROM serie \
         WHERE produto_id = $1 AND filial_id = $2 AND situacao = 'em_estoque' ORDER BY numero",
    )
    .bind(f.produto_id)
    .bind(filial)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(axum::Json(numeros))
}

type LinhaMov = (
    Uuid,
    String,
    Uuid,
    String,
    Decimal,
    Decimal,
    Decimal,
    Option<String>,
    Vec<String>,
    Option<Uuid>,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    DateTime<Utc>,
);

/// Movimentacoes do produto (todas as filiais da empresa), cronologicas; `id` e `serie`
/// restringem o resultado.
async fn movimentacoes(
    tx: &mut PgConnection,
    produto: Uuid,
    id: Option<Uuid>,
    serie: Option<&str>,
    filiais: Option<&[Uuid]>,
) -> Result<Vec<MovimentacaoSaida>, ErroApi> {
    let linhas: Vec<LinhaMov> = sqlx::query_as(
        "SELECT m.id, m.tipo, m.filial_id, f.nome, m.quantidade, m.custo_unitario, m.valor, \
                l.codigo, coalesce(array_agg(s.numero ORDER BY s.numero) FILTER (WHERE s.id IS NOT NULL), '{}'), \
                m.nota_id, m.transferencia_id, m.justificativa, u.email, m.criado_em \
         FROM movimentacao m \
         JOIN filial f ON f.id = m.filial_id \
         LEFT JOIN lote l ON l.id = m.lote_id \
         LEFT JOIN movimentacao_serie ms ON ms.movimentacao_id = m.id \
         LEFT JOIN serie s ON s.id = ms.serie_id \
         LEFT JOIN usuario u ON u.id = m.usuario_id \
         WHERE m.produto_id = $1 AND ($2::uuid IS NULL OR m.id = $2) \
           AND ($4::uuid[] IS NULL OR m.filial_id = ANY($4)) \
           AND ($3::text IS NULL OR EXISTS ( \
                SELECT 1 FROM movimentacao_serie x JOIN serie sx ON sx.id = x.serie_id \
                WHERE x.movimentacao_id = m.id AND sx.numero = $3)) \
         GROUP BY m.id, f.nome, l.codigo, u.email \
         ORDER BY m.criado_em, m.id",
    )
    .bind(produto)
    .bind(id)
    .bind(serie)
    .bind(filiais)
    .fetch_all(tx)
    .await?;
    Ok(linhas
        .into_iter()
        .map(|l| MovimentacaoSaida {
            id: l.0,
            tipo: do_texto(l.1),
            filial_id: l.2,
            filial_nome: l.3,
            quantidade: l.4,
            custo_unitario: l.5,
            valor: l.6,
            lote_codigo: l.7,
            series: l.8,
            nota_id: l.9,
            transferencia_id: l.10,
            justificativa: l.11,
            usuario_email: l.12,
            criado_em: l.13,
        })
        .collect())
}

/// Tira o prefixo `itens[0].` dos campos de erro herdados do fluxo de notas.
fn do_ajuste(mut e: ErroApi) -> ErroApi {
    e.campo = match (e.campo.take(), e.codigo) {
        (Some(c), _) => Some(match c.strip_prefix("itens[0].") {
            Some("valor_unitario") => "custo_unitario".to_owned(),
            Some(r) => r.to_owned(),
            None => c,
        }),
        (None, CodigoErro::EstoqueSaldoInsuficiente) => Some("quantidade".to_owned()),
        (None, _) => None,
    };
    e
}

/// Ajuste de inventario (positivo ou negativo) na filial ativa, com justificativa.
/// Lote e serie seguem as regras das notas: positivo informa `lote` (cria ou reusa) e as
/// series novas; negativo aponta `lote_id` e as series que saem. Negativo sai pelo custo
/// medio; positivo usa `custo_unitario` ou, sem ele, o custo medio vigente (que precisa ser > 0).
#[utoipa::path(post, path = "/estoque/ajustes", security(("bearer" = [])), request_body = AjusteEntrada, responses(
    (status = 201, body = MovimentacaoSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 409, description = "CONFLITO (campo series: serie ja em estoque)"),
    (status = 422, description = "FILIAL_OBRIGATORIA; ESTOQUE_SALDO_INSUFICIENTE (campo quantidade); \
        DADOS_INVALIDOS (campo justificativa, produto_id, quantidade, custo_unitario, lote, lote_id ou series)"),
))]
pub async fn ajustar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<AjusteEntrada>,
) -> Result<(StatusCode, axum::Json<MovimentacaoSaida>), ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::EstoqueAjustar)?;
    let justificativa = texto(&e.justificativa, "justificativa")?;
    let invalido = |c: &str| ErroApi::com_campo(CodigoErro::DadosInvalidos, c);
    if e.quantidade.is_zero() {
        return Err(invalido("quantidade"));
    }
    let positivo = e.quantidade > Decimal::ZERO;
    // Custo so vale na entrada de saldo; a saida sai pelo custo medio.
    if !positivo && e.custo_unitario.is_some() {
        return Err(invalido("custo_unitario"));
    }
    let q = e.quantidade.abs();
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // Reusa as regras de item das notas (produto ativo, unidade, lote, series).
    let item = [ItemNotaEntrada {
        produto_id: e.produto_id,
        quantidade: q,
        valor_unitario: e.custo_unitario.unwrap_or(Decimal::ZERO),
        lote: e.lote.clone(),
        lote_id: e.lote_id,
        series: e.series.clone(),
    }];
    let mut itens = validar_itens(&mut tx, &item, positivo)
        .await
        .map_err(do_ajuste)?;
    resolver_lotes(&mut tx, auth.ctx.empresa_id, &mut itens)
        .await
        .map_err(do_ajuste)?;
    let it = &itens[0];
    let series = if it.series.is_empty() {
        Ok(Vec::new())
    } else if positivo {
        resolver_series_entrada(&mut tx, e.produto_id, filial, &it.series).await
    } else {
        resolver_series_saida(&mut tx, e.produto_id, filial, &it.series).await
    }?;
    let id = movimentar(
        &mut tx,
        &auth.ctx,
        Movimento {
            filial_id: filial,
            produto_id: e.produto_id,
            lote_id: it.lote_id,
            tipo: TipoMovimentacao::Ajuste,
            quantidade: e.quantidade,
            custo_unitario: e.custo_unitario,
            nota_id: None,
            transferencia_id: None,
            estorna_id: None,
            justificativa: Some(justificativa),
            series: &series,
        },
    )
    .await
    .map_err(do_ajuste)?;
    let depois = movimentacoes(&mut tx, e.produto_id, Some(id), None, None)
        .await?
        .pop()
        .ok_or_else(|| ErroApi::novo(CodigoErro::NaoEncontrado))?;
    // O trigger decide o custo sob a trava do saldo (estoque_app nao pode trava-lo): sem
    // custo informado e sem custo medio, ele grava 0; a transacao e descartada.
    if positivo && e.custo_unitario.is_none() && depois.custo_unitario.is_zero() {
        return Err(invalido("custo_unitario"));
    }
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "ajustar",
            entidade: "movimentacao",
            entidade_id: id.to_string(),
            antes: None,
            depois: Some(json!(depois)),
            filial_id: Some(filial),
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, axum::Json(depois)))
}

/// Linha do tempo do produto em todas as filiais da empresa (nao exige filial ativa),
/// da mais antiga a mais recente; `serie` restringe a um numero de serie. Sem `produto.ver`
/// global, so aparecem as filiais onde o usuario tem a permissao.
#[utoipa::path(get, path = "/produtos/{id}/linha-do-tempo", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do produto"), FiltroTempo), responses(
    (status = 200, body = Vec<MovimentacaoSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
))]
pub async fn linha_do_tempo(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Query(f): Query<FiltroTempo>,
) -> Result<axum::Json<Vec<MovimentacaoSaida>>, ErroApi> {
    // Global: todas as filiais; senao so as filiais onde ha produto.ver.
    let filiais = auth.filiais_com(Permissao::ProdutoVer);
    if filiais.as_ref().is_some_and(Vec::is_empty) {
        return Err(ErroApi::novo(CodigoErro::PermissaoNegada));
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let _: Uuid = sqlx::query_scalar("SELECT id FROM produto WHERE id = $1")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let serie = opcional(f.serie.as_deref());
    let v = movimentacoes(&mut tx, id, None, serie.as_deref(), filiais.as_deref()).await?;
    tx.commit().await?;
    Ok(axum::Json(v))
}
