//! Saldos, lotes (FEFO), series em estoque, ajustes e linha do tempo do produto.
use axum::{extract::State, http::StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use dominio::{
    erros::CodigoErro,
    estoque::FiltroSaldos,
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
    para_texto,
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
pub struct PorProduto {
    pub produto_id: Uuid,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FiltroTempo {
    /// So as movimentacoes deste numero de serie.
    pub serie: Option<String>,
}

/// Linha de saldo com a filial (posicao de estoque de varias filiais).
pub(crate) struct LinhaSaldo {
    pub filial_nome: String,
    pub saldo: SaldoSaida,
}

type TuplaSaldo = (
    String,
    Uuid,
    String,
    String,
    String,
    Decimal,
    Decimal,
    Decimal,
    Option<Decimal>,
);

/// Saldos das filiais ativas em `filiais` (`None` = todas as ativas), por filial e codigo.
/// Regras de linha e `busca`/`abaixo_minimo` como em `GET /estoque/saldos`.
pub(crate) async fn consultar_saldos(
    tx: &mut PgConnection,
    filiais: Option<&[Uuid]>,
    busca: Option<String>,
    abaixo_minimo: bool,
    limite: Option<i64>,
) -> Result<Vec<LinhaSaldo>, ErroApi> {
    let linhas: Vec<TuplaSaldo> = sqlx::query_as(
        "SELECT f.nome, p.id, p.codigo, p.descricao, p.unidade, coalesce(s.quantidade, 0), \
                coalesce(s.custo_medio, 0), \
                round(coalesce(s.quantidade, 0) * coalesce(s.custo_medio, 0), 2), m.quantidade \
         FROM filial f CROSS JOIN produto p \
         LEFT JOIN saldo s ON s.produto_id = p.id AND s.filial_id = f.id \
         LEFT JOIN produto_minimo m ON m.produto_id = p.id AND m.filial_id = f.id \
         WHERE f.ativa AND ($1::uuid[] IS NULL OR f.id = ANY($1)) \
           AND (coalesce(s.quantidade, 0) > 0 OR (p.ativo AND (m.quantidade IS NOT NULL OR $2::text IS NOT NULL))) \
           AND ($2::text IS NULL OR p.codigo ILIKE '%' || $2 || '%' \
                OR p.ean::text ILIKE '%' || $2 || '%' OR p.descricao ILIKE '%' || $2 || '%') \
           AND (NOT $3 OR coalesce(s.quantidade, 0) < m.quantidade) \
         ORDER BY f.nome, f.id, p.codigo LIMIT $4",
    )
    .bind(filiais)
    .bind(busca)
    .bind(abaixo_minimo)
    .bind(limite)
    .fetch_all(tx)
    .await?;
    Ok(linhas
        .into_iter()
        .map(|l| LinhaSaldo {
            filial_nome: l.0,
            saldo: SaldoSaida {
                produto_id: l.1,
                codigo: l.2,
                descricao: l.3,
                unidade: do_texto::<Unidade>(l.4),
                quantidade: l.5,
                custo_medio: l.6,
                valor: l.7,
                minimo: l.8,
                abaixo_minimo: l.8.is_some_and(|m| l.5 < m),
            },
        })
        .collect())
}

/// Saldos da filial ativa: produtos com saldo ou ativos com minimo definido; com `busca`,
/// tambem os ativos sem saldo que casam com ela (zerados: permite o ajuste de saldo inicial).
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
    let linhas = consultar_saldos(
        &mut tx,
        Some(&[filial]),
        busca,
        f.abaixo_minimo.unwrap_or(false),
        None,
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(linhas.into_iter().map(|l| l.saldo).collect()))
}

/// Lote com saldo e o produto dele.
pub(crate) struct LinhaLote {
    pub lote: LoteSaldo,
    pub produto_codigo: String,
    pub produto_descricao: String,
}

/// Lotes com saldo na filial, em ordem FEFO (vence primeiro, sem validade por ultimo);
/// `produto` restringe a um produto e `dias`, a validade ate `current_date + dias`.
pub(crate) async fn consultar_lotes(
    tx: &mut PgConnection,
    filial: Uuid,
    produto: Option<Uuid>,
    dias: Option<i32>,
    limite: Option<i64>,
) -> Result<Vec<LinhaLote>, ErroApi> {
    let linhas: Vec<(Uuid, String, Option<NaiveDate>, Decimal, String, String)> = sqlx::query_as(
        "SELECT l.id, l.codigo, l.validade, sl.quantidade, p.codigo, p.descricao \
         FROM saldo_lote sl JOIN lote l ON l.id = sl.lote_id JOIN produto p ON p.id = l.produto_id \
         WHERE sl.filial_id = $1 AND ($2::uuid IS NULL OR l.produto_id = $2) AND sl.quantidade > 0 \
           AND ($3::int IS NULL OR l.validade <= current_date + $3) \
         ORDER BY l.validade NULLS LAST, l.codigo, p.codigo LIMIT $4",
    )
    .bind(filial)
    .bind(produto)
    .bind(dias)
    .bind(limite)
    .fetch_all(tx)
    .await?;
    Ok(linhas
        .into_iter()
        .map(|l| LinhaLote {
            lote: LoteSaldo {
                lote_id: l.0,
                codigo: l.1,
                validade: l.2,
                quantidade: l.3,
            },
            produto_codigo: l.4,
            produto_descricao: l.5,
        })
        .collect())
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
    let linhas = consultar_lotes(&mut tx, filial, Some(f.produto_id), None, None).await?;
    tx.commit().await?;
    Ok(axum::Json(linhas.into_iter().map(|l| l.lote).collect()))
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

/// Recorte de `movimentacoes`; campos `None` nao filtram.
#[derive(Default)]
pub(crate) struct FiltroMov<'a> {
    pub produto: Option<Uuid>,
    pub id: Option<Uuid>,
    pub serie: Option<&'a str>,
    pub filiais: Option<&'a [Uuid]>,
    /// Inclusivo.
    pub de: Option<DateTime<Utc>>,
    /// Inclusivo.
    pub ate: Option<DateTime<Utc>>,
    pub tipo: Option<TipoMovimentacao>,
    pub limite: Option<i64>,
}

/// Movimentacoes (todas as filiais da empresa), cronologicas, no recorte do filtro.
pub(crate) async fn movimentacoes(
    tx: &mut PgConnection,
    f: FiltroMov<'_>,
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
         WHERE ($1::uuid IS NULL OR m.produto_id = $1) AND ($2::uuid IS NULL OR m.id = $2) \
           AND ($4::uuid[] IS NULL OR m.filial_id = ANY($4)) \
           AND ($3::text IS NULL OR EXISTS ( \
                SELECT 1 FROM movimentacao_serie x JOIN serie sx ON sx.id = x.serie_id \
                WHERE x.movimentacao_id = m.id AND sx.numero = $3)) \
           AND ($5::timestamptz IS NULL OR m.criado_em >= $5) \
           AND ($6::timestamptz IS NULL OR m.criado_em <= $6) \
           AND ($7::text IS NULL OR m.tipo = $7) \
         GROUP BY m.id, f.nome, l.codigo, u.email \
         ORDER BY m.criado_em, m.id LIMIT $8",
    )
    .bind(f.produto)
    .bind(f.id)
    .bind(f.serie)
    .bind(f.filiais)
    .bind(f.de)
    .bind(f.ate)
    .bind(f.tipo.map(|t| para_texto(&t)))
    .bind(f.limite)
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
    let depois = movimentacoes(
        &mut tx,
        FiltroMov {
            produto: Some(e.produto_id),
            id: Some(id),
            ..Default::default()
        },
    )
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
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let serie = opcional(f.serie.as_deref());
    let v = linha(&mut tx, &auth, id, serie.as_deref(), None).await?;
    tx.commit().await?;
    Ok(axum::Json(v))
}

/// Regras de `GET /produtos/{id}/linha-do-tempo`: sem `produto.ver` global, so as filiais
/// onde o usuario tem a permissao (nenhuma = 403); produto inexistente = 404.
pub(crate) async fn linha(
    tx: &mut PgConnection,
    auth: &Autenticado,
    produto: Uuid,
    serie: Option<&str>,
    limite: Option<i64>,
) -> Result<Vec<MovimentacaoSaida>, ErroApi> {
    // Global: todas as filiais; senao so as filiais onde ha produto.ver.
    let filiais = auth.filiais_com(Permissao::ProdutoVer);
    if filiais.as_ref().is_some_and(Vec::is_empty) {
        return Err(ErroApi::novo(CodigoErro::PermissaoNegada));
    }
    let _: Uuid = sqlx::query_scalar("SELECT id FROM produto WHERE id = $1")
        .bind(produto)
        .fetch_one(&mut *tx)
        .await?;
    movimentacoes(
        tx,
        FiltroMov {
            produto: Some(produto),
            serie,
            filiais: filiais.as_deref(),
            limite,
            ..Default::default()
        },
    )
    .await
}
