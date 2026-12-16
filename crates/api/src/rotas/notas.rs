//! `POST`/`GET /notas`, `GET /notas/{id}` e `POST /notas/{id}/estornar`.
//! Notas sao so registro: imutaveis; correcao e o estorno da nota inteira.
use std::collections::HashMap;

use axum::{extract::State, http::StatusCode};
use chrono::{DateTime, Days, NaiveDate, Utc};
use dominio::{
    documentos::ChaveNfe,
    erros::CodigoErro,
    estoque::{
        EstornoEntrada, FiltroNotas, ItemNotaEntrada, ItemNotaSaida, NotaEntrada, NotaResumo,
        NotaSaida, PaginaNotas, TipoMovimentacao, TipoNota,
    },
    fornecedores::{ConferenciaEntrada, ConferenciaSaida, nota_conferencia},
    permissoes::Permissao,
    produtos::{Rastreio, Unidade, validar_quantidade},
};
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Ip, do_texto, ip_de, para_texto, produtos::opcional, texto};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::{Contexto, iniciar},
    erro::{ErroApi, Json, Path, Query},
    estado::Estado,
    estoque::{Movimento, movimentar, no_item, resolver_series_entrada, resolver_series_saida},
};

type LinhaNota = (
    Uuid,
    String,
    String,
    String,
    Option<String>,
    NaiveDate,
    Uuid,
    String,
    Uuid,
    Decimal,
    bool,
    DateTime<Utc>,
);

const SELECT_NOTA: &str = "SELECT n.id, n.tipo, n.numero, n.serie, n.chave::text, n.emissao, \
       n.parceiro_id, p.nome, n.filial_id, n.total, n.estornada, n.criado_em \
       FROM nota n JOIN parceiro p ON p.id = n.parceiro_id";

type LinhaItem = (
    Uuid,
    String,
    Decimal,
    Decimal,
    Decimal,
    Option<String>,
    Option<NaiveDate>,
    Vec<String>,
);

fn resumo(l: LinhaNota) -> NotaResumo {
    NotaResumo {
        id: l.0,
        tipo: do_texto(l.1),
        numero: l.2,
        serie: l.3,
        chave: l.4,
        emissao: l.5,
        parceiro_id: l.6,
        parceiro_nome: l.7,
        filial_id: l.8,
        total: l.9,
        estornada: l.10,
        criado_em: l.11,
    }
}

/// Nota da filial com itens (por produto e lote); o custo do item e o da movimentacao
/// que o realizou.
pub async fn carregar(tx: &mut PgConnection, id: Uuid, filial: Uuid) -> Result<NotaSaida, ErroApi> {
    let n: LinhaNota = sqlx::query_as(&format!(
        "{SELECT_NOTA} WHERE n.id = $1 AND n.filial_id = $2"
    ))
    .bind(id)
    .bind(filial)
    .fetch_one(&mut *tx)
    .await?;
    // nota_item.id = id da movimentacao do item (gravados juntos em `criar`).
    let itens: Vec<LinhaItem> = sqlx::query_as(
        "SELECT i.produto_id, pr.descricao, i.quantidade, i.valor_unitario, m.custo_unitario, \
                l.codigo, l.validade, array_remove(array_agg(s.numero ORDER BY s.numero), NULL) \
         FROM nota_item i \
         JOIN produto pr ON pr.id = i.produto_id \
         JOIN movimentacao m ON m.id = i.id \
         LEFT JOIN lote l ON l.id = i.lote_id \
         LEFT JOIN movimentacao_serie ms ON ms.movimentacao_id = m.id \
         LEFT JOIN serie s ON s.id = ms.serie_id \
         WHERE i.nota_id = $1 \
         GROUP BY i.id, pr.descricao, m.custo_unitario, l.codigo, l.validade \
         ORDER BY i.id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let conferencia = sqlx::query_as::<
        _,
        (NaiveDate, NaiveDate, bool, bool, Option<String>, Decimal),
    >(
        "SELECT data_prevista, data_recebida, quantidade_conforme, sem_avaria, observacao, nota \
         FROM conferencia WHERE nota_id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .map(|c| ConferenciaSaida {
        data_prevista: c.0,
        data_recebida: c.1,
        quantidade_conforme: c.2,
        sem_avaria: c.3,
        no_prazo: c.1 <= c.0,
        nota: c.5,
        observacao: c.4,
    });
    let r = resumo(n);
    Ok(NotaSaida {
        id: r.id,
        tipo: r.tipo,
        numero: r.numero,
        serie: r.serie,
        chave: r.chave,
        emissao: r.emissao,
        parceiro_id: r.parceiro_id,
        parceiro_nome: r.parceiro_nome,
        filial_id: r.filial_id,
        total: r.total,
        estornada: r.estornada,
        criado_em: r.criado_em,
        conferencia,
        itens: itens
            .into_iter()
            .map(|i| ItemNotaSaida {
                produto_id: i.0,
                produto_descricao: i.1,
                quantidade: i.2,
                valor_unitario: i.3,
                custo_unitario: i.4,
                lote_codigo: i.5,
                validade: i.6,
                series: i.7,
            })
            .collect(),
    })
}

/// (id, produto, lote, quantidade, series) de uma movimentacao da nota.
type MovNota = (Uuid, Uuid, Option<Uuid>, Decimal, Vec<String>);

/// Item validado, com o indice da requisicao para apontar erros.
pub(super) struct Item<'a> {
    pub(super) indice: usize,
    pub(super) e: &'a ItemNotaEntrada,
    pub(super) lote_id: Option<Uuid>,
    pub(super) series: Vec<String>,
}

/// Limites de `numeric(18,4)` (quantidade) e `numeric(18,6)` (valor unitario).
fn cabe(v: Decimal, casas: u32) -> bool {
    v.abs() < Decimal::from(10_i64.pow(18 - casas)) && v.normalize().scale() <= casas
}

/// Regras do item conforme unidade e rastreio; devolve as series normalizadas.
fn validar_item(
    i: usize,
    it: &ItemNotaEntrada,
    unidade: Unidade,
    rastreio: Rastreio,
    entrada: bool,
) -> Result<Vec<String>, ErroApi> {
    let invalido =
        |c: &str| ErroApi::com_campo(CodigoErro::DadosInvalidos, format!("itens[{i}].{c}"));
    if validar_quantidade(it.quantidade, unidade).is_err() || !cabe(it.quantidade, 4) {
        return Err(invalido("quantidade"));
    }
    if it.valor_unitario < Decimal::ZERO || !cabe(it.valor_unitario, 6) {
        return Err(invalido("valor_unitario"));
    }
    let com_lote = rastreio == Rastreio::Lote;
    // Entrada informa o lote (codigo); saida aponta um lote existente (lote_id).
    let (exige_lote, exige_lote_id) = (com_lote && entrada, com_lote && !entrada);
    if it.lote.is_some() != exige_lote
        || it.lote.as_ref().is_some_and(|l| l.codigo.trim().is_empty())
    {
        return Err(invalido("lote"));
    }
    if it.lote_id.is_some() != exige_lote_id {
        return Err(invalido("lote_id"));
    }
    let series: Vec<String> = it.series.iter().map(|s| s.trim().to_owned()).collect();
    if rastreio == Rastreio::Serie {
        let mut unicas = series.clone();
        unicas.sort();
        unicas.dedup();
        if unicas.len() != series.len()
            || series.iter().any(String::is_empty)
            || Decimal::from(series.len()) != it.quantidade
        {
            return Err(invalido("series"));
        }
    } else if !series.is_empty() {
        return Err(invalido("series"));
    }
    Ok(series)
}

/// Produtos ativos da empresa e regras de cada item, na ordem da requisicao.
/// Tetos por documento: cada item e cada serie viram linhas e travas na mesma transacao.
const MAX_ITENS: usize = 500;
const MAX_SERIES_POR_ITEM: usize = 1000;

pub(super) async fn validar_itens<'a>(
    tx: &mut PgConnection,
    entrada_itens: &'a [ItemNotaEntrada],
    entrada: bool,
) -> Result<Vec<Item<'a>>, ErroApi> {
    if entrada_itens.len() > MAX_ITENS {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "itens"));
    }
    if let Some(i) = entrada_itens
        .iter()
        .position(|it| it.series.len() > MAX_SERIES_POR_ITEM)
    {
        return Err(ErroApi::com_campo(
            CodigoErro::DadosInvalidos,
            format!("itens[{i}].series"),
        ));
    }
    // FOR SHARE em ordem de id: o rastreio nao muda (PUT /produtos trava FOR UPDATE) ate o fim.
    let mut ids: Vec<Uuid> = entrada_itens.iter().map(|i| i.produto_id).collect();
    ids.sort_unstable();
    ids.dedup();
    let produtos: HashMap<Uuid, (String, String)> = sqlx::query_as::<_, (Uuid, String, String)>(
        "SELECT id, unidade, rastreio FROM produto WHERE id = ANY($1) AND ativo ORDER BY id FOR SHARE",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|(id, u, r)| (id, (u, r)))
    .collect();
    let mut itens = Vec::with_capacity(entrada_itens.len());
    for (indice, it) in entrada_itens.iter().enumerate() {
        let Some((unidade, rastreio)) = produtos.get(&it.produto_id) else {
            return Err(ErroApi::com_campo(
                CodigoErro::DadosInvalidos,
                format!("itens[{indice}].produto_id"),
            ));
        };
        let series = validar_item(
            indice,
            it,
            do_texto(unidade.clone()),
            do_texto(rastreio.clone()),
            entrada,
        )?;
        itens.push(Item {
            indice,
            e: it,
            lote_id: it.lote_id,
            series,
        });
    }

    Ok(itens)
}

/// Entrada cria ou reusa o lote pelo codigo; saida confere que o lote e do produto.
pub(super) async fn resolver_lotes(
    tx: &mut PgConnection,
    empresa_id: Uuid,
    itens: &mut [Item<'_>],
) -> Result<(), ErroApi> {
    // Lotes antes das movimentacoes, em ordem de (produto, codigo).
    itens.sort_by(|a, b| {
        let codigo = |i: &Item| i.e.lote.as_ref().map(|l| l.codigo.trim().to_owned());
        (a.e.produto_id, codigo(a)).cmp(&(b.e.produto_id, codigo(b)))
    });
    for it in itens.iter_mut() {
        if let Some(l) = &it.e.lote {
            sqlx::query(
                "INSERT INTO lote (empresa_id, produto_id, codigo, validade) VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (empresa_id, produto_id, codigo) DO NOTHING",
            )
            .bind(empresa_id)
            .bind(it.e.produto_id)
            .bind(l.codigo.trim())
            .bind(l.validade)
            .execute(&mut *tx)
            .await?;
            let (id, validade): (Uuid, Option<NaiveDate>) = sqlx::query_as(
                "SELECT id, validade FROM lote WHERE produto_id = $1 AND codigo = $2",
            )
            .bind(it.e.produto_id)
            .bind(l.codigo.trim())
            .fetch_one(&mut *tx)
            .await?;
            // Validade informada precisa bater com a do lote ja gravado.
            if l.validade.is_some() && l.validade != validade {
                return Err(ErroApi::com_campo(
                    CodigoErro::DadosInvalidos,
                    format!("itens[{}].lote", it.indice),
                ));
            }
            it.lote_id = Some(id);
        } else if let Some(lote) = it.lote_id {
            let existe: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM lote WHERE id = $1 AND produto_id = $2)",
            )
            .bind(lote)
            .bind(it.e.produto_id)
            .fetch_one(&mut *tx)
            .await?;
            if !existe {
                return Err(ErroApi::com_campo(
                    CodigoErro::DadosInvalidos,
                    format!("itens[{}].lote_id", it.indice),
                ));
            }
        }
    }

    Ok(())
}

/// Series, movimentacao e `nota_item` de cada item.
async fn movimentar_itens(
    tx: &mut PgConnection,
    ctx: &Contexto,
    filial: Uuid,
    nota_id: Uuid,
    entrada: bool,
    itens: &mut [Item<'_>],
) -> Result<(), ErroApi> {
    // Movimentacoes em ordem de (produto, lote): travas de saldo sempre na mesma ordem.
    itens.sort_by_key(|i| (i.e.produto_id, i.lote_id));
    for it in itens.iter() {
        let series = if it.series.is_empty() {
            Ok(Vec::new())
        } else if entrada {
            resolver_series_entrada(&mut *tx, it.e.produto_id, filial, &it.series).await
        } else {
            resolver_series_saida(&mut *tx, it.e.produto_id, filial, &it.series).await
        }
        .map_err(no_item(it.indice))?;
        let q = it.e.quantidade;
        let mov = movimentar(
            &mut *tx,
            ctx,
            Movimento {
                filial_id: filial,
                produto_id: it.e.produto_id,
                lote_id: it.lote_id,
                tipo: if entrada {
                    TipoMovimentacao::Entrada
                } else {
                    TipoMovimentacao::Saida
                },
                quantidade: if entrada { q } else { -q },
                custo_unitario: entrada.then_some(it.e.valor_unitario),
                nota_id: Some(nota_id),
                transferencia_id: None,
                estorna_id: None,
                justificativa: None,
                series: &series,
            },
        )
        .await
        .map_err(no_item(it.indice))?;
        sqlx::query(
            "INSERT INTO nota_item (id, empresa_id, nota_id, produto_id, lote_id, quantidade, valor_unitario) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(mov)
        .bind(ctx.empresa_id)
        .bind(nota_id)
        .bind(it.e.produto_id)
        .bind(it.lote_id)
        .bind(q)
        .bind(it.e.valor_unitario)
        .execute(&mut *tx)
        .await?;
    }

    Ok(())
}

/// Confere o parceiro da nota (papel, ativo e, na entrada, fornecedor `ativo`) e devolve
/// (prazo de entrega, hoje do banco).
async fn parceiro_da_nota(
    tx: &mut PgConnection,
    id: Uuid,
    entrada: bool,
) -> Result<(Option<i32>, NaiveDate), ErroApi> {
    // FOR SHARE: a situacao nao muda entre esta leitura e o commit da nota.
    // `current_date` do banco e o "hoje" da conferencia (mesmo relogio da qualidade).
    let parceiro: Option<(bool, Option<String>, Option<i32>, NaiveDate)> = sqlx::query_as(
        "SELECT ativo AND CASE WHEN $2 THEN fornecedor ELSE cliente END, situacao_fornecedor, \
                prazo_entrega_dias, current_date \
         FROM parceiro WHERE id = $1 FOR SHARE",
    )
    .bind(id)
    .bind(entrada)
    .fetch_optional(&mut *tx)
    .await?;
    match parceiro {
        Some((true, situacao, prazo, hoje)) => {
            if entrada && situacao.as_deref() != Some("ativo") {
                return Err(ErroApi::com_campo(
                    CodigoErro::FornecedorIndisponivel,
                    "parceiro_id",
                ));
            }
            Ok((prazo, hoje))
        }
        _ => Err(ErroApi::com_campo(
            CodigoErro::DadosInvalidos,
            "parceiro_id",
        )),
    }
}

/// Teto da observacao da conferencia, em caracteres.
const MAX_TEXTO_CONFERENCIA: usize = 1000;

/// Valida e grava a conferencia da nota de entrada. Sem data prevista, vale a emissao
/// mais o prazo de entrega do fornecedor (ou a propria emissao, sem prazo).
async fn gravar_conferencia(
    tx: &mut PgConnection,
    empresa_id: Uuid,
    nota_id: Uuid,
    emissao: NaiveDate,
    c: &ConferenciaEntrada,
    prazo: Option<i32>,
    hoje: NaiveDate,
) -> Result<(), ErroApi> {
    let invalido = |campo: &str| ErroApi::com_campo(CodigoErro::DadosInvalidos, campo);
    if c.data_recebida < emissao || c.data_recebida > hoje {
        return Err(invalido("conferencia.data_recebida"));
    }
    if c.data_prevista.is_some_and(|p| p < emissao) {
        return Err(invalido("conferencia.data_prevista"));
    }
    let observacao = opcional(c.observacao.as_deref());
    if observacao
        .as_ref()
        .is_some_and(|o| o.chars().count() > MAX_TEXTO_CONFERENCIA)
    {
        return Err(invalido("conferencia.observacao"));
    }
    let prevista = match c.data_prevista {
        Some(p) => p,
        None => emissao
            .checked_add_days(Days::new(
                prazo.and_then(|p| u64::try_from(p).ok()).unwrap_or(0),
            ))
            .ok_or_else(|| invalido("emissao"))?,
    };
    sqlx::query(
        "INSERT INTO conferencia (empresa_id, nota_id, data_prevista, data_recebida, \
                                  quantidade_conforme, sem_avaria, observacao, nota) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(empresa_id)
    .bind(nota_id)
    .bind(prevista)
    .bind(c.data_recebida)
    .bind(c.quantidade_conforme)
    .bind(c.sem_avaria)
    .bind(observacao)
    .bind(nota_conferencia(
        c.quantidade_conforme,
        c.sem_avaria,
        c.data_recebida <= prevista,
    ))
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Registra nota de entrada ou de saida na filial ativa e movimenta o estoque.
/// Os itens da resposta vem ordenados por produto e lote (ordem de processamento).
#[utoipa::path(post, path = "/notas", security(("bearer" = [])), request_body = NotaEntrada, responses(
    (status = 201, body = NotaSaida),
    (status = 403, description = "PERMISSAO_NEGADA (estoque.entrada ou estoque.saida, conforme o tipo)"),
    (status = 409, description = "CONFLITO (campo numero ou chave: nota ja registrada; itens[i].series: serie ja em estoque)"),
    (status = 422, description = "FILIAL_OBRIGATORIA; ESTOQUE_SALDO_INSUFICIENTE (campo itens[i].quantidade); \
        FORNECEDOR_INDISPONIVEL (campo parceiro_id: entrada de fornecedor fora de ativo); \
        DADOS_INVALIDOS (campo conferencia: obrigatoria na entrada, proibida na saida; \
        conferencia.data_recebida: fora de [emissao, hoje]; conferencia.data_prevista: antes da emissao; \
        conferencia.observacao: mais de 1000 caracteres; numero, serie, chave, parceiro_id, itens, itens[i].produto_id, \
        itens[i].quantidade, itens[i].valor_unitario, itens[i].lote, itens[i].lote_id ou itens[i].series)"),
))]
pub async fn criar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<NotaEntrada>,
) -> Result<(StatusCode, axum::Json<NotaSaida>), ErroApi> {
    let filial = auth.filial()?;
    let entrada = e.tipo == TipoNota::Entrada;
    auth.exigir(if entrada {
        Permissao::EstoqueEntrada
    } else {
        Permissao::EstoqueSaida
    })?;
    let invalido = |c: &str| ErroApi::com_campo(CodigoErro::DadosInvalidos, c);
    let numero = texto(&e.numero, "numero")?;
    let serie = texto(&e.serie, "serie")?;
    let chave = opcional(e.chave.as_deref())
        .map(|c| ChaveNfe::parse(&c).map(|c| c.digitos().to_owned()))
        .transpose()
        .map_err(|_| invalido("chave"))?;
    if e.itens.is_empty() {
        return Err(invalido("itens"));
    }
    // Conferencia obrigatoria na entrada e proibida na saida.
    if entrada != e.conferencia.is_some() {
        return Err(invalido("conferencia"));
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let (prazo, hoje) = parceiro_da_nota(&mut tx, e.parceiro_id, entrada).await?;
    let mut itens = validar_itens(&mut tx, &e.itens, entrada).await?;
    let mut total = Decimal::ZERO;
    for it in &itens {
        total =
            it.e.quantidade
                .checked_mul(it.e.valor_unitario)
                .and_then(|v| {
                    total.checked_add(
                        v.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero),
                    )
                })
                // `nota.total` e numeric(18, 2): com o teto de itens, estourar o Decimal
                // nao basta; o total precisa caber na coluna.
                .filter(|t| cabe(*t, 2))
                .ok_or_else(|| {
                    ErroApi::com_campo(
                        CodigoErro::DadosInvalidos,
                        format!("itens[{}].quantidade", it.indice),
                    )
                })?;
    }
    let nota_id: Uuid = sqlx::query_scalar(
        "INSERT INTO nota (empresa_id, filial_id, tipo, numero, serie, chave, emissao, parceiro_id, \
                           observacao, total, criado_por) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id",
    )
    .bind(auth.ctx.empresa_id)
    .bind(filial)
    .bind(para_texto(&e.tipo))
    .bind(numero)
    .bind(serie)
    .bind(chave)
    .bind(e.emissao)
    .bind(e.parceiro_id)
    .bind(opcional(e.observacao.as_deref()))
    .bind(total)
    .bind(auth.ctx.usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(c) = &e.conferencia {
        gravar_conferencia(
            &mut tx,
            auth.ctx.empresa_id,
            nota_id,
            e.emissao,
            c,
            prazo,
            hoje,
        )
        .await?;
    }

    resolver_lotes(&mut tx, auth.ctx.empresa_id, &mut itens).await?;
    movimentar_itens(&mut tx, &auth.ctx, filial, nota_id, entrada, &mut itens).await?;

    let depois = carregar(&mut tx, nota_id, filial).await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "criar",
            entidade: "nota",
            entidade_id: nota_id.to_string(),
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

/// Lista notas da filial ativa, da mais recente a mais antiga.
#[utoipa::path(get, path = "/notas", security(("bearer" = [])), params(FiltroNotas), responses(
    (status = 200, body = PaginaNotas),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "FILIAL_OBRIGATORIA; DADOS_INVALIDOS (parametro malformado)"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<FiltroNotas>,
) -> Result<axum::Json<PaginaNotas>, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::ProdutoVer)?;
    let limite = f.limite.unwrap_or(50).clamp(1, 200);
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // Busca limite + 1 para saber se ha proxima pagina.
    let linhas: Vec<LinhaNota> = sqlx::query_as(&format!(
        "{SELECT_NOTA} WHERE n.filial_id = $1 \
           AND ($2::text IS NULL OR n.tipo = $2) \
           AND ($3::date IS NULL OR n.emissao >= $3) \
           AND ($4::date IS NULL OR n.emissao <= $4) \
           AND ($5::uuid IS NULL OR n.id < $5) \
         ORDER BY n.id DESC LIMIT $6"
    ))
    .bind(filial)
    .bind(f.tipo.map(|t| para_texto(&t)))
    .bind(f.de)
    .bind(f.ate)
    .bind(f.antes_de_id)
    .bind(limite + 1)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut itens: Vec<NotaResumo> = linhas.into_iter().map(resumo).collect();
    let limite = usize::try_from(limite).unwrap_or(50);
    let proximo = if itens.len() > limite {
        itens.truncate(limite);
        itens.last().map(|i| i.id)
    } else {
        None
    };
    Ok(axum::Json(PaginaNotas { itens, proximo }))
}

/// Busca uma nota da filial ativa.
#[utoipa::path(get, path = "/notas/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id da nota")), responses(
    (status = 200, body = NotaSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 422, description = "FILIAL_OBRIGATORIA"),
))]
pub async fn obter(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<NotaSaida>, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::ProdutoVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let nota = carregar(&mut tx, id, filial).await?;
    tx.commit().await?;
    Ok(axum::Json(nota))
}

/// Estorna a nota inteira: cada movimentacao ganha a oposta, pelo mesmo custo, e as
/// series voltam ao estado anterior.
#[utoipa::path(post, path = "/notas/{id}/estornar", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id da nota")),
    request_body = EstornoEntrada, responses(
    (status = 200, body = NotaSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (nota ja estornada; serie devolvida ja voltou ao estoque)"),
    (status = 422, description = "FILIAL_OBRIGATORIA; ESTOQUE_SALDO_INSUFICIENTE (entrada ja consumida); \
        DADOS_INVALIDOS (campo justificativa)"),
))]
pub async fn estornar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<EstornoEntrada>,
) -> Result<axum::Json<NotaSaida>, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::EstoqueAjustar)?;
    let justificativa = texto(&e.justificativa, "justificativa")?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let estornada: bool = sqlx::query_scalar(
        "SELECT estornada FROM nota WHERE id = $1 AND filial_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(filial)
    .fetch_one(&mut *tx)
    .await?;
    if estornada {
        return Err(ErroApi::novo(CodigoErro::Conflito));
    }
    let antes = carregar(&mut tx, id, filial).await?;
    // Mesma ordem de (produto, lote) da criacao (NULLS FIRST como `Option` em Rust).
    let movs: Vec<MovNota> = sqlx::query_as(
        "SELECT m.id, m.produto_id, m.lote_id, m.quantidade, \
                array_remove(array_agg(s.numero ORDER BY s.numero), NULL) \
         FROM movimentacao m \
         LEFT JOIN movimentacao_serie ms ON ms.movimentacao_id = m.id \
         LEFT JOIN serie s ON s.id = ms.serie_id \
         WHERE m.nota_id = $1 AND m.tipo <> 'estorno' \
         GROUP BY m.id ORDER BY m.produto_id, m.lote_id NULLS FIRST, m.id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    for (original, produto, lote, q, numeros) in movs {
        let series = if numeros.is_empty() {
            Vec::new()
        } else if q > Decimal::ZERO {
            // Entrada estornada: a serie precisa ainda estar aqui, como o saldo.
            resolver_series_saida(&mut tx, produto, filial, &numeros)
                .await
                .map_err(|e| match e.codigo {
                    CodigoErro::DadosInvalidos => {
                        ErroApi::novo(CodigoErro::EstoqueSaldoInsuficiente)
                    }
                    _ => e,
                })?
        } else {
            resolver_series_entrada(&mut tx, produto, filial, &numeros)
                .await
                .map_err(|e| ErroApi::novo(e.codigo))?
        };
        movimentar(
            &mut tx,
            &auth.ctx,
            Movimento {
                filial_id: filial,
                produto_id: produto,
                lote_id: lote,
                tipo: TipoMovimentacao::Estorno,
                quantidade: -q,
                custo_unitario: None,
                nota_id: Some(id),
                transferencia_id: None,
                estorna_id: Some(original),
                justificativa: Some(justificativa),
                series: &series,
            },
        )
        .await?;
    }
    sqlx::query("UPDATE nota SET estornada = true WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let depois = carregar(&mut tx, id, filial).await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "estornar",
            entidade: "nota",
            entidade_id: id.to_string(),
            antes: Some(json!(antes)),
            depois: Some(json!(depois)),
            filial_id: Some(filial),
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}
