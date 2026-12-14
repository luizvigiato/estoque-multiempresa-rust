//! Transferencias entre filiais: envio (a mercadoria sai da origem e fica em transito),
//! recebimento no destino (com perda em transito) e cancelamento pela origem.
//! `transferencia_item.id` e o id da movimentacao `transferencia_saida` do item.
use std::collections::HashMap;

use axum::{extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use dominio::{
    erros::CodigoErro,
    estoque::{
        ItemNotaEntrada, ItemTransferenciaSaida, RecebimentoEntrada, SituacaoTransferencia,
        TipoMovimentacao, TransferenciaEntrada, TransferenciaSaida,
    },
    permissoes::Permissao,
    produtos::{Rastreio, Unidade, validar_quantidade},
};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    Ip, do_texto, ip_de,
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
    estoque::{Movimento, movimentar, no_item, resolver_series_saida},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Direcao {
    /// A filial ativa e a origem.
    Enviadas,
    /// A filial ativa e o destino.
    Recebidas,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FiltroTransferencias {
    pub situacao: Option<SituacaoTransferencia>,
    pub direcao: Option<Direcao>,
}

type LinhaTransferencia = (
    Uuid,
    Uuid,
    String,
    Uuid,
    String,
    String,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

type LinhaItem = (
    Uuid,
    Uuid,
    Uuid,
    String,
    Decimal,
    Option<Decimal>,
    Decimal,
    Option<String>,
    Vec<String>,
);

/// Transferencias em que a filial e origem (`enviadas`) e/ou destino (`recebidas`), da
/// mais recente a mais antiga, com itens na ordem de processamento (produto, lote).
// shortcut: sem paginacao; adotar cursor como em /notas se o volume crescer.
async fn buscar(
    tx: &mut PgConnection,
    filial: Uuid,
    direcao: Option<Direcao>,
    id: Option<Uuid>,
    situacao: Option<SituacaoTransferencia>,
) -> Result<Vec<TransferenciaSaida>, ErroApi> {
    let linhas: Vec<LinhaTransferencia> = sqlx::query_as(
        "SELECT t.id, t.origem_id, o.nome, t.destino_id, d.nome, t.situacao, t.criado_em, t.recebido_em \
         FROM transferencia t \
         JOIN filial o ON o.id = t.origem_id \
         JOIN filial d ON d.id = t.destino_id \
         WHERE (($2 AND t.origem_id = $1) OR ($3 AND t.destino_id = $1)) \
           AND ($4::uuid IS NULL OR t.id = $4) AND ($5::text IS NULL OR t.situacao = $5) \
         ORDER BY t.id DESC",
    )
    .bind(filial)
    .bind(direcao != Some(Direcao::Recebidas))
    .bind(direcao != Some(Direcao::Enviadas))
    .bind(id)
    .bind(situacao.map(|s| para_texto(&s)))
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<Uuid> = linhas.iter().map(|l| l.0).collect();
    let itens: Vec<LinhaItem> = sqlx::query_as(
        "SELECT i.transferencia_id, i.id, i.produto_id, pr.descricao, i.quantidade, \
                i.quantidade_recebida, i.custo_unitario, l.codigo, \
                ARRAY(SELECT s.numero FROM movimentacao_serie ms JOIN serie s ON s.id = ms.serie_id \
                      WHERE ms.movimentacao_id = i.id ORDER BY s.numero) \
         FROM transferencia_item i \
         JOIN produto pr ON pr.id = i.produto_id \
         LEFT JOIN lote l ON l.id = i.lote_id \
         WHERE i.transferencia_id = ANY($1) ORDER BY i.id",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    let mut por_transferencia: HashMap<Uuid, Vec<ItemTransferenciaSaida>> = HashMap::new();
    for i in itens {
        por_transferencia
            .entry(i.0)
            .or_default()
            .push(ItemTransferenciaSaida {
                item_id: i.1,
                produto_id: i.2,
                produto_descricao: i.3,
                quantidade: i.4,
                quantidade_recebida: i.5,
                custo_unitario: i.6,
                lote_codigo: i.7,
                series: i.8,
            });
    }
    Ok(linhas
        .into_iter()
        .map(|l| TransferenciaSaida {
            id: l.0,
            origem_id: l.1,
            origem_nome: l.2,
            destino_id: l.3,
            destino_nome: l.4,
            situacao: do_texto(l.5),
            criado_em: l.6,
            recebido_em: l.7,
            itens: por_transferencia.remove(&l.0).unwrap_or_default(),
        })
        .collect())
}

/// Transferencia visivel para a filial (origem ou destino); senao `NAO_ENCONTRADO`.
async fn carregar(
    tx: &mut PgConnection,
    id: Uuid,
    filial: Uuid,
) -> Result<TransferenciaSaida, ErroApi> {
    buscar(tx, filial, None, Some(id), None)
        .await?
        .pop()
        .ok_or_else(|| ErroApi::novo(CodigoErro::NaoEncontrado))
}

/// Trava a transferencia (recebimento e cancelamento se excluem) e confere que a filial
/// ativa e a origem (cancelar) ou o destino (receber) e que ainda esta pendente.
async fn travar(
    tx: &mut PgConnection,
    id: Uuid,
    filial: Uuid,
    na_origem: bool,
) -> Result<(), ErroApi> {
    let (origem, destino, situacao): (Uuid, Uuid, String) = sqlx::query_as(
        "SELECT origem_id, destino_id, situacao FROM transferencia \
         WHERE id = $1 AND $2 IN (origem_id, destino_id) FOR UPDATE",
    )
    .bind(id)
    .bind(filial)
    .fetch_one(&mut *tx)
    .await?;
    if filial != if na_origem { origem } else { destino } {
        return Err(ErroApi::novo(CodigoErro::PermissaoNegada));
    }
    if situacao != "pendente" {
        return Err(ErroApi::novo(CodigoErro::Conflito));
    }
    Ok(())
}

/// (id, produto, lote, quantidade, custo, unidade, rastreio, series enviadas).
type ItemEnviado = (
    Uuid,
    Uuid,
    Option<Uuid>,
    Decimal,
    Decimal,
    String,
    String,
    Vec<String>,
);

/// Itens da transferencia em ordem de (produto, lote), a mesma do envio.
async fn itens_enviados(tx: &mut PgConnection, id: Uuid) -> Result<Vec<ItemEnviado>, ErroApi> {
    // O rastreio do produto nao muda depois de movimentado (PUT /produtos recusa).
    Ok(sqlx::query_as(
        "SELECT i.id, i.produto_id, i.lote_id, i.quantidade, i.custo_unitario, p.unidade, p.rastreio, \
                ARRAY(SELECT s.numero FROM movimentacao_serie ms JOIN serie s ON s.id = ms.serie_id \
                      WHERE ms.movimentacao_id = i.id ORDER BY s.numero) \
         FROM transferencia_item i JOIN produto p ON p.id = i.produto_id \
         WHERE i.transferencia_id = $1 ORDER BY i.produto_id, i.lote_id NULLS FIRST, i.id",
    )
    .bind(id)
    .fetch_all(tx)
    .await?)
}

/// Muda a situacao/filial das series (que estao em transito por esta transferencia).
async fn mover_series(
    tx: &mut PgConnection,
    produto: Uuid,
    numeros: &[String],
    situacao: &str,
    filial: Option<Uuid>,
) -> Result<Vec<Uuid>, ErroApi> {
    if numeros.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_scalar(
        "UPDATE serie SET situacao = $3, filial_id = $4 \
         WHERE produto_id = $1 AND numero = ANY($2) RETURNING id",
    )
    .bind(produto)
    .bind(numeros)
    .bind(situacao)
    .bind(filial)
    .fetch_all(tx)
    .await?)
}

/// Envia mercadoria da filial ativa (origem) ao destino: cada item sai da origem pelo
/// custo medio vigente, que fica gravado no item; series ficam em transito.
/// Os itens da resposta vem ordenados por produto e lote (ordem de processamento).
#[utoipa::path(post, path = "/transferencias", security(("bearer" = [])),
    request_body = TransferenciaEntrada, responses(
    (status = 201, body = TransferenciaSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "FILIAL_OBRIGATORIA; ESTOQUE_SALDO_INSUFICIENTE (campo itens[i].quantidade); \
        DADOS_INVALIDOS (campo destino_id, itens, itens[i].produto_id, itens[i].quantidade, \
        itens[i].lote_id ou itens[i].series)"),
))]
pub async fn criar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<TransferenciaEntrada>,
) -> Result<(StatusCode, axum::Json<TransferenciaSaida>), ErroApi> {
    let origem = auth.filial()?;
    auth.exigir(Permissao::EstoqueTransferir)?;
    let invalido = |c: &str| ErroApi::com_campo(CodigoErro::DadosInvalidos, c);
    if e.itens.is_empty() {
        return Err(invalido("itens"));
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // RLS esconde filial de outra empresa.
    let destino_ok: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM filial WHERE id = $1 AND ativa)")
            .bind(e.destino_id)
            .fetch_one(&mut *tx)
            .await?;
    if !destino_ok || e.destino_id == origem {
        return Err(invalido("destino_id"));
    }
    // Reusa as regras de item de nota de saida (produto ativo, unidade, lote_id, series).
    let como_saida: Vec<ItemNotaEntrada> = e
        .itens
        .iter()
        .map(|i| ItemNotaEntrada {
            produto_id: i.produto_id,
            quantidade: i.quantidade,
            valor_unitario: Decimal::ZERO,
            lote: None,
            lote_id: i.lote_id,
            series: i.series.clone(),
        })
        .collect();
    let mut itens = validar_itens(&mut tx, &como_saida, false).await?;
    resolver_lotes(&mut tx, auth.ctx.empresa_id, &mut itens).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO transferencia (empresa_id, origem_id, destino_id, observacao, criado_por) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(auth.ctx.empresa_id)
    .bind(origem)
    .bind(e.destino_id)
    .bind(opcional(e.observacao.as_deref()))
    .bind(auth.ctx.usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    // Movimentacoes em ordem de (produto, lote): travas de saldo sempre na mesma ordem.
    itens.sort_by_key(|i| (i.e.produto_id, i.lote_id));
    for it in &itens {
        let series = if it.series.is_empty() {
            Vec::new()
        } else {
            let ids = resolver_series_saida(&mut tx, it.e.produto_id, origem, &it.series)
                .await
                .map_err(no_item(it.indice))?;
            mover_series(&mut tx, it.e.produto_id, &it.series, "em_transito", None).await?;
            ids
        };
        let mov = movimentar(
            &mut tx,
            &auth.ctx,
            Movimento {
                filial_id: origem,
                produto_id: it.e.produto_id,
                lote_id: it.lote_id,
                tipo: TipoMovimentacao::TransferenciaSaida,
                quantidade: -it.e.quantidade,
                custo_unitario: None,
                nota_id: None,
                transferencia_id: Some(id),
                estorna_id: None,
                justificativa: None,
                series: &series,
            },
        )
        .await
        .map_err(no_item(it.indice))?;
        // O custo do item e o que o trigger usou na saida.
        sqlx::query(
            "INSERT INTO transferencia_item (id, empresa_id, transferencia_id, produto_id, lote_id, \
                                             quantidade, custo_unitario) \
             SELECT id, empresa_id, $2, produto_id, lote_id, -quantidade, custo_unitario \
             FROM movimentacao WHERE id = $1",
        )
        .bind(mov)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    let depois = carregar(&mut tx, id, origem).await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "criar",
            entidade: "transferencia",
            entidade_id: id.to_string(),
            antes: None,
            depois: Some(json!(depois)),
            filial_id: Some(origem),
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, axum::Json(depois)))
}

/// Transferencias que saem e/ou chegam na filial ativa.
#[utoipa::path(get, path = "/transferencias", security(("bearer" = [])),
    params(FiltroTransferencias), responses(
    (status = 200, body = Vec<TransferenciaSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "FILIAL_OBRIGATORIA; DADOS_INVALIDOS (parametro malformado)"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<FiltroTransferencias>,
) -> Result<axum::Json<Vec<TransferenciaSaida>>, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::ProdutoVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let v = buscar(&mut tx, filial, f.direcao, None, f.situacao).await?;
    tx.commit().await?;
    Ok(axum::Json(v))
}

/// Mercadoria em transito: transferencias pendentes que saem ou chegam na filial ativa.
#[utoipa::path(get, path = "/estoque/em-transito", security(("bearer" = [])), responses(
    (status = 200, body = Vec<TransferenciaSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "FILIAL_OBRIGATORIA"),
))]
pub async fn em_transito(
    State(estado): State<Estado>,
    auth: Autenticado,
) -> Result<axum::Json<Vec<TransferenciaSaida>>, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::ProdutoVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let v = buscar(
        &mut tx,
        filial,
        None,
        None,
        Some(SituacaoTransferencia::Pendente),
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(v))
}

/// Busca uma transferencia de que a filial ativa e origem ou destino.
#[utoipa::path(get, path = "/transferencias/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id da transferencia")), responses(
    (status = 200, body = TransferenciaSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 422, description = "FILIAL_OBRIGATORIA"),
))]
pub async fn obter(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<TransferenciaSaida>, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::ProdutoVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let t = carregar(&mut tx, id, filial).await?;
    tx.commit().await?;
    Ok(axum::Json(t))
}

/// Recebimento conferido de um item: indice na requisicao, quantidade e series.
struct Conferido {
    indice: usize,
    recebida: Decimal,
    recebidas: Vec<String>,
    perdidas: Vec<String>,
}

/// Confere o recebimento contra os itens enviados (todos, cada um uma vez).
fn conferir(enviados: &[ItemEnviado], e: &RecebimentoEntrada) -> Result<Vec<Conferido>, ErroApi> {
    let invalido = |c: String| ErroApi::com_campo(CodigoErro::DadosInvalidos, c);
    let indices: HashMap<Uuid, usize> = e
        .itens
        .iter()
        .enumerate()
        .map(|(i, r)| (r.item_id, i))
        .collect();
    if indices.len() != e.itens.len()
        || indices.len() != enviados.len()
        || enviados.iter().any(|i| !indices.contains_key(&i.0))
    {
        return Err(invalido("itens".into()));
    }
    enviados
        .iter()
        .map(|(item_id, _, _, q, _, unidade, rastreio, enviadas)| {
            let indice = indices[item_id];
            let r = &e.itens[indice];
            let qr = r.quantidade_recebida;
            if qr < Decimal::ZERO
                || qr > *q
                || (!qr.is_zero()
                    && validar_quantidade(qr, do_texto::<Unidade>(unidade.clone())).is_err())
            {
                return Err(invalido(format!("itens[{indice}].quantidade_recebida")));
            }
            let mut recebidas: Vec<String> = r
                .series_recebidas
                .iter()
                .map(|s| s.trim().to_owned())
                .collect();
            recebidas.sort();
            recebidas.dedup();
            let serie = do_texto::<Rastreio>(rastreio.clone()) == Rastreio::Serie;
            if recebidas.len() != r.series_recebidas.len()
                || recebidas.iter().any(|s| !enviadas.contains(s))
                || (serie && Decimal::from(recebidas.len()) != qr)
                || (!serie && !recebidas.is_empty())
            {
                return Err(invalido(format!("itens[{indice}].series_recebidas")));
            }
            let perdidas = enviadas
                .iter()
                .filter(|s| !recebidas.contains(s))
                .cloned()
                .collect();
            Ok(Conferido {
                indice,
                recebida: qr,
                recebidas,
                perdidas,
            })
        })
        .collect()
}

/// Recebe no destino (filial ativa): cada item entra pelo custo de saida da origem; o que
/// faltar sai como perda em transito (pelo custo medio do destino apos a entrada, que
/// difere do custo da origem se o destino ja tinha saldo), com justificativa.
#[utoipa::path(post, path = "/transferencias/{id}/receber", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id da transferencia")),
    request_body = RecebimentoEntrada, responses(
    (status = 200, body = TransferenciaSaida),
    (status = 403, description = "PERMISSAO_NEGADA (inclusive se a filial ativa nao e o destino)"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (transferencia nao esta pendente)"),
    (status = 422, description = "FILIAL_OBRIGATORIA; DADOS_INVALIDOS (campo itens, justificativa_perda, \
        itens[i].quantidade_recebida ou itens[i].series_recebidas)"),
))]
pub async fn receber(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<RecebimentoEntrada>,
) -> Result<axum::Json<TransferenciaSaida>, ErroApi> {
    let destino = auth.filial()?;
    auth.exigir(Permissao::EstoqueTransferir)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    travar(&mut tx, id, destino, false).await?;
    let enviados = itens_enviados(&mut tx, id).await?;
    let conferidos = conferir(&enviados, &e)?;
    let justificativa = if enviados
        .iter()
        .zip(&conferidos)
        .any(|(i, c)| c.recebida < i.3)
    {
        Some(texto(
            e.justificativa_perda.as_deref().unwrap_or_default(),
            "justificativa_perda",
        )?)
    } else {
        None
    };
    let antes = carregar(&mut tx, id, destino).await?;
    for ((item_id, produto, lote, q, custo, ..), c) in enviados.iter().zip(&conferidos) {
        let recebidas =
            mover_series(&mut tx, *produto, &c.recebidas, "em_estoque", Some(destino)).await?;
        let perdidas =
            mover_series(&mut tx, *produto, &c.perdidas, "baixada", Some(destino)).await?;
        // Entra tudo o que foi enviado; a falta sai em seguida como perda.
        let todas: Vec<Uuid> = recebidas.iter().chain(&perdidas).copied().collect();
        movimentar(
            &mut tx,
            &auth.ctx,
            Movimento {
                filial_id: destino,
                produto_id: *produto,
                lote_id: *lote,
                tipo: TipoMovimentacao::TransferenciaEntrada,
                quantidade: *q,
                custo_unitario: Some(*custo),
                nota_id: None,
                transferencia_id: Some(id),
                estorna_id: None,
                justificativa: None,
                series: &todas,
            },
        )
        .await
        .map_err(no_item(c.indice))?;
        if c.recebida < *q {
            movimentar(
                &mut tx,
                &auth.ctx,
                Movimento {
                    filial_id: destino,
                    produto_id: *produto,
                    lote_id: *lote,
                    tipo: TipoMovimentacao::PerdaTransito,
                    quantidade: c.recebida - *q,
                    custo_unitario: None,
                    nota_id: None,
                    transferencia_id: Some(id),
                    estorna_id: None,
                    justificativa,
                    series: &perdidas,
                },
            )
            .await
            .map_err(no_item(c.indice))?;
        }
        sqlx::query("UPDATE transferencia_item SET quantidade_recebida = $2 WHERE id = $1")
            .bind(item_id)
            .bind(c.recebida)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "UPDATE transferencia SET situacao = 'recebida', justificativa_perda = $2, \
                recebido_por = $3, recebido_em = now() WHERE id = $1",
    )
    .bind(id)
    .bind(justificativa)
    .bind(auth.ctx.usuario_id)
    .execute(&mut *tx)
    .await?;
    let depois = carregar(&mut tx, id, destino).await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "receber",
            entidade: "transferencia",
            entidade_id: id.to_string(),
            antes: Some(json!(antes)),
            depois: Some(json!(depois)),
            filial_id: Some(destino),
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}

/// Cancela pela origem (filial ativa) uma transferencia pendente: cada saida e estornada
/// pelo mesmo custo e as series voltam ao estoque da origem.
#[utoipa::path(post, path = "/transferencias/{id}/cancelar", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id da transferencia")), responses(
    (status = 200, body = TransferenciaSaida),
    (status = 403, description = "PERMISSAO_NEGADA (inclusive se a filial ativa nao e a origem)"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (transferencia nao esta pendente)"),
    (status = 422, description = "FILIAL_OBRIGATORIA"),
))]
pub async fn cancelar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<TransferenciaSaida>, ErroApi> {
    let origem = auth.filial()?;
    auth.exigir(Permissao::EstoqueTransferir)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    travar(&mut tx, id, origem, true).await?;
    let antes = carregar(&mut tx, id, origem).await?;
    for (item_id, produto, lote, q, _, _, _, numeros) in itens_enviados(&mut tx, id).await? {
        let series = mover_series(&mut tx, produto, &numeros, "em_estoque", Some(origem)).await?;
        movimentar(
            &mut tx,
            &auth.ctx,
            Movimento {
                filial_id: origem,
                produto_id: produto,
                lote_id: lote,
                tipo: TipoMovimentacao::Estorno,
                quantidade: q,
                custo_unitario: None,
                nota_id: None,
                transferencia_id: Some(id),
                estorna_id: Some(item_id),
                justificativa: None,
                series: &series,
            },
        )
        .await?;
    }
    sqlx::query("UPDATE transferencia SET situacao = 'cancelada' WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let depois = carregar(&mut tx, id, origem).await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "cancelar",
            entidade: "transferencia",
            entidade_id: id.to_string(),
            antes: Some(json!(antes)),
            depois: Some(json!(depois)),
            filial_id: Some(origem),
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}
