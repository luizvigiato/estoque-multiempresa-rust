//! Movimentacao do livro-razao e series, compartilhadas por notas, ajustes e transferencias.
//! Custo, valor e saldo ficam com o trigger `aplicar_movimentacao`.
use dominio::{erros::CodigoErro, estoque::TipoMovimentacao};
use rust_decimal::Decimal;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{db::tenant::Contexto, erro::ErroApi, rotas::para_texto};

pub struct Movimento<'a> {
    pub filial_id: Uuid,
    pub produto_id: Uuid,
    pub lote_id: Option<Uuid>,
    pub tipo: TipoMovimentacao,
    /// Com sinal (o trigger confere o sinal pelo tipo).
    pub quantidade: Decimal,
    /// `None`: o trigger usa o custo medio (ou o da original, no estorno).
    pub custo_unitario: Option<Decimal>,
    pub nota_id: Option<Uuid>,
    pub transferencia_id: Option<Uuid>,
    pub estorna_id: Option<Uuid>,
    pub justificativa: Option<&'a str>,
    pub series: &'a [Uuid],
}

/// Insere a movimentacao e os vinculos de serie; devolve o id da movimentacao.
///
/// # Errors
/// `ESTOQUE_SALDO_INSUFICIENTE` se o saldo ficaria negativo; erros de banco.
pub async fn movimentar(
    tx: &mut PgConnection,
    ctx: &Contexto,
    m: Movimento<'_>,
) -> Result<Uuid, ErroApi> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO movimentacao (empresa_id, filial_id, produto_id, lote_id, tipo, quantidade, \
                                   custo_unitario, nota_id, transferencia_id, estorna_id, justificativa) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id",
    )
    .bind(ctx.empresa_id)
    .bind(m.filial_id)
    .bind(m.produto_id)
    .bind(m.lote_id)
    .bind(para_texto(&m.tipo))
    .bind(m.quantidade)
    .bind(m.custo_unitario)
    .bind(m.nota_id)
    .bind(m.transferencia_id)
    .bind(m.estorna_id)
    .bind(m.justificativa)
    .fetch_one(&mut *tx)
    .await?;
    if !m.series.is_empty() {
        sqlx::query(
            "INSERT INTO movimentacao_serie (empresa_id, produto_id, movimentacao_id, serie_id) \
             SELECT $1, $2, $3, unnest($4::uuid[])",
        )
        .bind(ctx.empresa_id)
        .bind(m.produto_id)
        .bind(id)
        .bind(m.series)
        .execute(&mut *tx)
        .await?;
    }
    Ok(id)
}

/// Series que entram na filial: cria as novas e reativa as `baixada`; devolve os ids
/// na ordem de `numeros`.
///
/// # Errors
/// `CONFLITO` campo `series` se alguma ja esta `em_estoque` ou `em_transito`.
pub async fn resolver_series_entrada(
    tx: &mut PgConnection,
    produto_id: Uuid,
    filial_id: Uuid,
    numeros: &[String],
) -> Result<Vec<Uuid>, ErroApi> {
    // Trava em ordem de numero: entradas concorrentes das mesmas series nao se cruzam.
    let ativas: bool = sqlx::query_scalar(
        "SELECT coalesce(bool_or(situacao <> 'baixada'), false) FROM ( \
             SELECT situacao FROM serie WHERE produto_id = $1 AND numero = ANY($2) \
             ORDER BY numero FOR UPDATE) s",
    )
    .bind(produto_id)
    .bind(numeros)
    .fetch_one(&mut *tx)
    .await?;
    if ativas {
        return Err(ErroApi::com_campo(CodigoErro::Conflito, "series"));
    }
    sqlx::query(
        "UPDATE serie SET situacao = 'em_estoque', filial_id = $3 \
         WHERE produto_id = $1 AND numero = ANY($2)",
    )
    .bind(produto_id)
    .bind(numeros)
    .bind(filial_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO serie (empresa_id, produto_id, numero, filial_id, situacao) \
         SELECT p.empresa_id, p.id, n, $3, 'em_estoque' FROM produto p, unnest($2::text[]) n \
         WHERE p.id = $1 AND NOT EXISTS (SELECT 1 FROM serie s WHERE s.produto_id = $1 AND s.numero = n)",
    )
    .bind(produto_id)
    .bind(numeros)
    .bind(filial_id)
    .execute(&mut *tx)
    .await?;
    ids_das_series(tx, produto_id, numeros).await
}

/// Series que saem da filial: precisam estar `em_estoque` nela; viram `baixada`.
///
/// # Errors
/// `DADOS_INVALIDOS` campo `series` se alguma nao esta em estoque na filial.
pub async fn resolver_series_saida(
    tx: &mut PgConnection,
    produto_id: Uuid,
    filial_id: Uuid,
    numeros: &[String],
) -> Result<Vec<Uuid>, ErroApi> {
    let travadas: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ( \
             SELECT 1 FROM serie WHERE produto_id = $1 AND numero = ANY($2) \
                AND situacao = 'em_estoque' AND filial_id = $3 \
             ORDER BY numero FOR UPDATE) s",
    )
    .bind(produto_id)
    .bind(numeros)
    .bind(filial_id)
    .fetch_one(&mut *tx)
    .await?;
    if usize::try_from(travadas).ok() != Some(numeros.len()) {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "series"));
    }
    sqlx::query("UPDATE serie SET situacao = 'baixada' WHERE produto_id = $1 AND numero = ANY($2)")
        .bind(produto_id)
        .bind(numeros)
        .execute(&mut *tx)
        .await?;
    ids_das_series(tx, produto_id, numeros).await
}

async fn ids_das_series(
    tx: &mut PgConnection,
    produto_id: Uuid,
    numeros: &[String],
) -> Result<Vec<Uuid>, ErroApi> {
    Ok(sqlx::query_scalar(
        "SELECT s.id FROM unnest($2::text[]) WITH ORDINALITY n (numero, i) \
         JOIN serie s ON s.produto_id = $1 AND s.numero = n.numero ORDER BY n.i",
    )
    .bind(produto_id)
    .bind(numeros)
    .fetch_all(tx)
    .await?)
}

/// Aponta o erro para o item `i` da requisicao: `campo` vira `itens[i].campo`; saldo
/// insuficiente sem campo vira `itens[i].quantidade`.
pub fn no_item(i: usize) -> impl FnOnce(ErroApi) -> ErroApi {
    move |mut e| {
        e.campo = match (e.campo.take(), e.codigo) {
            (Some(c), _) => Some(format!("itens[{i}].{c}")),
            (None, CodigoErro::EstoqueSaldoInsuficiente) => Some(format!("itens[{i}].quantidade")),
            (None, _) => None,
        };
        e
    }
}
