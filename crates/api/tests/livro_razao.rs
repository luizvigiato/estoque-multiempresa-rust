//! Livro-razao: saldo e custo medio mantidos pelo trigger `aplicar_movimentacao`.
mod comum;

use std::time::Duration;

use api::db::tenant::{Contexto, iniciar};
use api::erro::ErroApi;
use comum::{criar_empresa_teste, criar_usuario_teste};
use dominio::erros::CodigoErro;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

const CNPJ_A: &str = "11222333000181";
const CNPJ_B: &str = "45723174000110";

struct Cenario {
    empresa: Uuid,
    filial: Uuid,
    usuario: Uuid,
    produto: Uuid,
}

/// Empresa, filial, usuario e produto (rastreio informado) criados como superusuario.
async fn cenario(pool: &PgPool, cnpj: &str, rastreio: &str) -> Cenario {
    let (empresa, filial) = criar_empresa_teste(pool, cnpj).await;
    let usuario =
        criar_usuario_teste(pool, empresa, &format!("u{cnpj}@a.com"), "s", &[], None).await;
    let produto = criar_produto(pool, empresa, "P1", rastreio).await;
    Cenario {
        empresa,
        filial,
        usuario,
        produto,
    }
}

async fn criar_produto(pool: &PgPool, empresa: Uuid, codigo: &str, rastreio: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, $2, 'Produto', 'UN', $3) RETURNING id",
    )
    .bind(empresa)
    .bind(codigo)
    .bind(rastreio)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn criar_lote(pool: &PgPool, empresa: Uuid, produto: Uuid, codigo: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO lote (empresa_id, produto_id, codigo) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(empresa)
    .bind(produto)
    .bind(codigo)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Transacao como `estoque_app` no contexto do usuario do cenario.
async fn tx(pool: &PgPool, c: &Cenario) -> Transaction<'static, Postgres> {
    iniciar(
        pool,
        &Contexto {
            empresa_id: c.empresa,
            usuario_id: Some(c.usuario),
        },
    )
    .await
    .unwrap()
}

struct Mov {
    empresa: Uuid,
    filial: Uuid,
    produto: Uuid,
    lote: Option<Uuid>,
    tipo: &'static str,
    quantidade: Decimal,
    custo: Option<Decimal>,
    estorna: Option<Uuid>,
}

impl Mov {
    fn de(c: &Cenario, tipo: &'static str, quantidade: Decimal, custo: Option<Decimal>) -> Self {
        Self {
            empresa: c.empresa,
            filial: c.filial,
            produto: c.produto,
            lote: None,
            tipo,
            quantidade,
            custo,
            estorna: None,
        }
    }
}

/// Insere a movimentacao (`usuario_id` fica a cargo do trigger); devolve `(custo_unitario, valor, id)`.
async fn mover(
    tx: &mut Transaction<'static, Postgres>,
    m: &Mov,
) -> Result<(Decimal, Decimal, Uuid), sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO movimentacao \
         (empresa_id, filial_id, produto_id, lote_id, tipo, quantidade, custo_unitario, estorna_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING custo_unitario, valor, id",
    )
    .bind(m.empresa)
    .bind(m.filial)
    .bind(m.produto)
    .bind(m.lote)
    .bind(m.tipo)
    .bind(m.quantidade)
    .bind(m.custo)
    .bind(m.estorna)
    .fetch_one(&mut **tx)
    .await
}

/// Le o saldo `(quantidade, custo_medio)` como superusuario.
async fn saldo(pool: &PgPool, c: &Cenario) -> (Decimal, Decimal) {
    sqlx::query_as(
        "SELECT quantidade, custo_medio FROM saldo WHERE filial_id = $1 AND produto_id = $2",
    )
    .bind(c.filial)
    .bind(c.produto)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn constraint(e: &sqlx::Error) -> Option<String> {
    e.as_database_error()
        .and_then(|d| d.constraint())
        .map(ToString::to_string)
}

fn sqlstate(e: &sqlx::Error) -> Option<String> {
    e.as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .map(std::borrow::Cow::into_owned)
}

#[sqlx::test(migrations = "./migrations")]
async fn custo_medio_ponderado(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let mut t = tx(&pool, &c).await;
    let (custo, valor, _) = mover(&mut t, &Mov::de(&c, "entrada", dec!(10), Some(dec!(5.00))))
        .await
        .unwrap();
    assert_eq!((custo, valor), (dec!(5), dec!(50)));
    mover(&mut t, &Mov::de(&c, "entrada", dec!(10), Some(dec!(7.00))))
        .await
        .unwrap();
    let (custo, valor, _) = mover(&mut t, &Mov::de(&c, "saida", dec!(-5), None))
        .await
        .unwrap();
    assert_eq!(custo.to_string(), "6.000000");
    assert_eq!(valor.to_string(), "30.00");
    let usuario: Uuid =
        sqlx::query_scalar("SELECT usuario_id FROM movimentacao WHERE quantidade < 0")
            .fetch_one(&mut *t)
            .await
            .unwrap();
    assert_eq!(usuario, c.usuario);
    t.commit().await.unwrap();
    let (q, cm) = saldo(&pool, &c).await;
    assert_eq!(q, dec!(15));
    assert_eq!(cm.to_string(), "6.000000");
}

#[sqlx::test(migrations = "./migrations")]
async fn custo_medio_arredonda_e_sobrevive_ao_zerar(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let mut t = tx(&pool, &c).await;
    mover(&mut t, &Mov::de(&c, "entrada", dec!(3), Some(dec!(1))))
        .await
        .unwrap();
    mover(&mut t, &Mov::de(&c, "entrada", dec!(3), Some(dec!(2))))
        .await
        .unwrap();
    mover(&mut t, &Mov::de(&c, "entrada", dec!(3), Some(dec!(2))))
        .await
        .unwrap();
    // (3*1 + 6*2) / 9 = 1.666666...
    mover(&mut t, &Mov::de(&c, "saida", dec!(-9), None))
        .await
        .unwrap();
    // Entrada sem custo com saldo zerado entra pelo ultimo custo medio.
    let (custo, _, _) = mover(&mut t, &Mov::de(&c, "ajuste", dec!(1), None))
        .await
        .unwrap();
    t.commit().await.unwrap();
    assert_eq!(custo.to_string(), "1.666667");
    assert_eq!(saldo(&pool, &c).await, (dec!(1), dec!(1.666667)));
}

#[sqlx::test(migrations = "./migrations")]
async fn saldo_negativo_barrado(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let mut t = tx(&pool, &c).await;
    let erro = mover(&mut t, &Mov::de(&c, "saida", dec!(-1), None))
        .await
        .unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("23514"), "{erro}");
    assert_eq!(constraint(&erro).as_deref(), Some("saldo_nao_negativo"));
    assert_eq!(
        ErroApi::from(erro).codigo,
        CodigoErro::EstoqueSaldoInsuficiente
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn saidas_concorrentes_nao_negativam(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let mut t = tx(&pool, &c).await;
    mover(&mut t, &Mov::de(&c, "entrada", dec!(5), Some(dec!(2))))
        .await
        .unwrap();
    t.commit().await.unwrap();

    let mut t1 = tx(&pool, &c).await;
    mover(&mut t1, &Mov::de(&c, "saida", dec!(-5), None))
        .await
        .unwrap();
    let mut t2 = tx(&pool, &c).await;
    let saida = Mov::de(&c, "saida", dec!(-5), None);
    let segunda = tokio::spawn(async move {
        mover(&mut t2, &saida).await?;
        t2.commit().await
    });

    // Garante que T2 esta bloqueada na trava da linha de saldo antes de T1 comitar.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let esperando: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if esperando > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("T2 nunca bloqueou na trava do saldo");
    t1.commit().await.unwrap();

    let erro = tokio::time::timeout(Duration::from_secs(10), segunda)
        .await
        .expect("T2 travada")
        .unwrap()
        .unwrap_err();
    assert_eq!(
        constraint(&erro).as_deref(),
        Some("saldo_nao_negativo"),
        "{erro}"
    );
    assert_eq!(saldo(&pool, &c).await.0, dec!(0));
    let saidas: i64 = sqlx::query_scalar("SELECT count(*) FROM movimentacao WHERE quantidade < 0")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(saidas, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn saldo_lote_acompanha(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "lote").await;
    let l1 = criar_lote(&pool, c.empresa, c.produto, "L1").await;
    let l2 = criar_lote(&pool, c.empresa, c.produto, "L2").await;
    let com_lote = |lote, tipo, q, custo| Mov {
        lote: Some(lote),
        ..Mov::de(&c, tipo, q, custo)
    };
    let mut t = tx(&pool, &c).await;
    mover(&mut t, &com_lote(l1, "entrada", dec!(10), Some(dec!(1))))
        .await
        .unwrap();
    mover(&mut t, &com_lote(l2, "entrada", dec!(10), Some(dec!(1))))
        .await
        .unwrap();
    mover(&mut t, &com_lote(l1, "saida", dec!(-4), None))
        .await
        .unwrap();
    t.commit().await.unwrap();
    let q: Decimal = sqlx::query_scalar("SELECT quantidade FROM saldo_lote WHERE lote_id = $1")
        .bind(l1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(q, dec!(6));
    assert_eq!(saldo(&pool, &c).await.0, dec!(16));

    // Saldo do produto (16) cobre, o do lote L1 (6) nao.
    let mut t = tx(&pool, &c).await;
    let erro = mover(&mut t, &com_lote(l1, "saida", dec!(-7), None))
        .await
        .unwrap_err();
    assert_eq!(
        constraint(&erro).as_deref(),
        Some("saldo_lote_nao_negativo"),
        "{erro}"
    );
    assert_eq!(
        ErroApi::from(erro).codigo,
        CodigoErro::EstoqueSaldoInsuficiente
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn lote_coerente_com_produto_e_rastreio(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "lote").await;
    let outro = criar_produto(&pool, c.empresa, "P2", "lote").await;
    let lote_outro = criar_lote(&pool, c.empresa, outro, "L1").await;
    let sem_rastreio = criar_produto(&pool, c.empresa, "P3", "nenhum").await;
    let lote_sem = criar_lote(&pool, c.empresa, sem_rastreio, "L1").await;

    // Lote de outro produto: barrado pela FK (empresa_id, produto_id, lote_id).
    let mut t = tx(&pool, &c).await;
    let mut m = Mov::de(&c, "entrada", dec!(1), Some(dec!(1)));
    m.lote = Some(lote_outro);
    let erro = mover(&mut t, &m).await.unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("23503"), "{erro}");
    drop(t);

    // Produto rastreado por lote sem lote_id.
    let mut t = tx(&pool, &c).await;
    let erro = mover(&mut t, &Mov::de(&c, "entrada", dec!(1), Some(dec!(1))))
        .await
        .unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("23514"), "{erro}");
    drop(t);

    // Produto sem rastreio com lote_id.
    let mut t = tx(&pool, &c).await;
    let mut m = Mov::de(&c, "entrada", dec!(1), Some(dec!(1)));
    m.produto = sem_rastreio;
    m.lote = Some(lote_sem);
    let erro = mover(&mut t, &m).await.unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("23514"), "{erro}");
}

#[sqlx::test(migrations = "./migrations")]
async fn livro_razao_imutavel(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let mut t = tx(&pool, &c).await;
    mover(&mut t, &Mov::de(&c, "entrada", dec!(1), Some(dec!(1))))
        .await
        .unwrap();
    t.commit().await.unwrap();
    let comandos = [
        "UPDATE movimentacao SET quantidade = 100",
        "DELETE FROM movimentacao",
        "UPDATE saldo SET quantidade = 100",
        "DELETE FROM saldo",
        "INSERT INTO saldo (empresa_id, filial_id, produto_id, quantidade, custo_medio) \
         SELECT empresa_id, filial_id, produto_id, 1, 1 FROM movimentacao",
        "UPDATE saldo_lote SET quantidade = 100",
        "INSERT INTO saldo_lote (empresa_id, filial_id, lote_id, quantidade) \
         SELECT empresa_id, filial_id, gen_random_uuid(), 1 FROM movimentacao",
        "UPDATE movimentacao_serie SET serie_id = serie_id",
        "DELETE FROM movimentacao_serie",
        "UPDATE nota SET total = 0",
        "DELETE FROM nota",
        "UPDATE nota_item SET quantidade = 1",
        "DELETE FROM nota_item",
        "UPDATE serie SET numero = 'x'",
    ];
    for sql in comandos {
        let mut t = tx(&pool, &c).await;
        let erro = sqlx::query(sql).execute(&mut *t).await.unwrap_err();
        assert_eq!(sqlstate(&erro).as_deref(), Some("42501"), "{sql}: {erro}");
    }
    assert_eq!(saldo(&pool, &c).await, (dec!(1), dec!(1)));
}

#[sqlx::test(migrations = "./migrations")]
async fn movimentacao_de_outra_empresa_barrada(pool: PgPool) {
    let a = cenario(&pool, CNPJ_A, "nenhum").await;
    let b = cenario(&pool, CNPJ_B, "nenhum").await;
    let mut t = tx(&pool, &a).await;
    let erro = mover(&mut t, &Mov::de(&b, "entrada", dec!(1), Some(dec!(1))))
        .await
        .unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("42501"), "{erro}");
    drop(t);

    // Empresa propria, mas filial/produto da outra: barrado pelas FKs compostas.
    let mut t = tx(&pool, &a).await;
    let mut m = Mov::de(&a, "entrada", dec!(1), Some(dec!(1)));
    m.produto = b.produto;
    let erro = mover(&mut t, &m).await.unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("23503"), "{erro}");
    drop(t);

    let mut t = tx(&pool, &a).await;
    let mut m = Mov::de(&a, "entrada", dec!(1), Some(dec!(1)));
    m.filial = b.filial;
    let erro = mover(&mut t, &m).await.unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("23503"), "{erro}");
    drop(t);

    let saldos: i64 = sqlx::query_scalar("SELECT count(*) FROM saldo")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(saldos, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn usuario_da_movimentacao_e_o_do_contexto(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let outro = criar_usuario_teste(&pool, c.empresa, "outro@a.com", "s", &[], None).await;
    let mut t = tx(&pool, &c).await;
    let erro = sqlx::query(
        "INSERT INTO movimentacao (empresa_id, filial_id, produto_id, tipo, quantidade, custo_unitario, usuario_id) \
         VALUES ($1, $2, $3, 'entrada', 1, 1, $4)",
    )
    .bind(c.empresa)
    .bind(c.filial)
    .bind(c.produto)
    .bind(outro)
    .execute(&mut *t)
    .await
    .unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("42501"), "{erro}");
}

#[sqlx::test(migrations = "./migrations")]
async fn saida_sempre_sai_pelo_custo_medio(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let mut t = tx(&pool, &c).await;
    mover(&mut t, &Mov::de(&c, "entrada", dec!(10), Some(dec!(5))))
        .await
        .unwrap();
    let (custo, valor, _) = mover(&mut t, &Mov::de(&c, "ajuste", dec!(-1), Some(dec!(99))))
        .await
        .unwrap();
    assert_eq!((custo, valor), (dec!(5), dec!(5)));
    t.commit().await.unwrap();
    assert_eq!(saldo(&pool, &c).await, (dec!(9), dec!(5)));
}

#[sqlx::test(migrations = "./migrations")]
async fn perda_em_transito_sai_pelo_custo_informado(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let mut t = tx(&pool, &c).await;
    mover(&mut t, &Mov::de(&c, "entrada", dec!(2), Some(dec!(10))))
        .await
        .unwrap();
    mover(
        &mut t,
        &Mov::de(&c, "transferencia_entrada", dec!(4), Some(dec!(6))),
    )
    .await
    .unwrap();
    // Com custo: sai por ele e desfaz a contribuicao ao custo medio.
    let (custo, valor, _) = mover(
        &mut t,
        &Mov::de(&c, "perda_transito", dec!(-1), Some(dec!(6))),
    )
    .await
    .unwrap();
    assert_eq!((custo, valor), (dec!(6), dec!(6)));
    assert_eq!(saldo_tx(&mut t, &c).await.1.to_string(), "7.600000");
    // Sem custo: sai pelo custo medio, que nao muda.
    let (custo, _, _) = mover(&mut t, &Mov::de(&c, "perda_transito", dec!(-1), None))
        .await
        .unwrap();
    assert_eq!(custo.to_string(), "7.600000");
    // Zerando o saldo, o custo medio e mantido.
    mover(
        &mut t,
        &Mov::de(&c, "perda_transito", dec!(-4), Some(dec!(1))),
    )
    .await
    .unwrap();
    t.commit().await.unwrap();
    let (q, cm) = saldo(&pool, &c).await;
    assert_eq!((q, cm.to_string()), (dec!(0), "7.600000".to_owned()));
}

async fn saldo_tx(t: &mut Transaction<'static, Postgres>, c: &Cenario) -> (Decimal, Decimal) {
    sqlx::query_as(
        "SELECT quantidade, custo_medio FROM saldo WHERE filial_id = $1 AND produto_id = $2",
    )
    .bind(c.filial)
    .bind(c.produto)
    .fetch_one(&mut **t)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn estorno_de_entrada_recalcula_custo_medio(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let mut t = tx(&pool, &c).await;
    mover(&mut t, &Mov::de(&c, "entrada", dec!(10), Some(dec!(5))))
        .await
        .unwrap();
    let (_, _, entrada) = mover(&mut t, &Mov::de(&c, "entrada", dec!(10), Some(dec!(7))))
        .await
        .unwrap();
    // Custo informado no estorno e ignorado: vale sempre o da original.
    let estorno = Mov {
        estorna: Some(entrada),
        ..Mov::de(&c, "estorno", dec!(-10), Some(dec!(99)))
    };
    let (custo, valor, _) = mover(&mut t, &estorno).await.unwrap();
    assert_eq!((custo, valor), (dec!(7), dec!(70)));
    t.commit().await.unwrap();
    let (q, cm) = saldo(&pool, &c).await;
    assert_eq!(q, dec!(10));
    assert_eq!(cm.to_string(), "5.000000");
    // Valor do saldo bate com o livro-razao: 50 + 70 - 70.
    let valor: Decimal =
        sqlx::query_scalar("SELECT sum(sign(quantidade) * valor) FROM movimentacao")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(valor, q * cm);
}

#[sqlx::test(migrations = "./migrations")]
async fn estorno_invalido_barrado(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let outra_filial: Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, 'F2', '99999999000191') RETURNING id",
    )
    .bind(c.empresa)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut t = tx(&pool, &c).await;
    let (_, _, entrada) = mover(&mut t, &Mov::de(&c, "entrada", dec!(10), Some(dec!(5))))
        .await
        .unwrap();
    let mut filial2 = Mov::de(&c, "entrada", dec!(10), Some(dec!(5)));
    filial2.filial = outra_filial;
    mover(&mut t, &filial2).await.unwrap();
    t.commit().await.unwrap();

    let estorno = |filial, q| Mov {
        filial,
        estorna: Some(entrada),
        ..Mov::de(&c, "estorno", q, None)
    };
    let casos = [
        estorno(outra_filial, dec!(-10)),
        estorno(c.filial, dec!(-4)),
        estorno(c.filial, dec!(10)),
    ];
    for m in &casos {
        let mut t = tx(&pool, &c).await;
        let erro = mover(&mut t, m).await.unwrap_err();
        assert_eq!(
            constraint(&erro).as_deref(),
            Some("estorno_invalido"),
            "{erro}"
        );
    }

    // Estorno de estorno e estorno duplo tambem sao barrados.
    let mut t = tx(&pool, &c).await;
    let (_, _, primeiro) = mover(&mut t, &estorno(c.filial, dec!(-10))).await.unwrap();
    let erro = mover(
        &mut t,
        &Mov {
            estorna: Some(primeiro),
            ..Mov::de(&c, "estorno", dec!(10), None)
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        constraint(&erro).as_deref(),
        Some("estorno_invalido"),
        "{erro}"
    );
    drop(t);
    let mut t = tx(&pool, &c).await;
    mover(&mut t, &estorno(c.filial, dec!(-10))).await.unwrap();
    // Repoe o saldo para que so o indice unico barre o segundo estorno.
    mover(&mut t, &Mov::de(&c, "entrada", dec!(10), Some(dec!(5))))
        .await
        .unwrap();
    let erro = mover(&mut t, &estorno(c.filial, dec!(-10)))
        .await
        .unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("23505"), "{erro}");
}

#[sqlx::test(migrations = "./migrations")]
async fn estorno_de_nota_irreversivel(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let parceiro: Uuid = sqlx::query_scalar(
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, \
                               situacao_fornecedor) \
         VALUES ($1, '11144477735', 'cpf', 'F', true, 'ativo') RETURNING id",
    )
    .bind(c.empresa)
    .fetch_one(&pool)
    .await
    .unwrap();
    let nota: Uuid = sqlx::query_scalar(
        "INSERT INTO nota (empresa_id, filial_id, tipo, numero, serie, emissao, parceiro_id, total, criado_por) \
         VALUES ($1, $2, 'entrada', '1', '1', current_date, $3, 0, $4) RETURNING id",
    )
    .bind(c.empresa)
    .bind(c.filial)
    .bind(parceiro)
    .bind(c.usuario)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut t = tx(&pool, &c).await;
    sqlx::query("UPDATE nota SET estornada = true WHERE id = $1")
        .bind(nota)
        .execute(&mut *t)
        .await
        .unwrap();
    let erro = sqlx::query("UPDATE nota SET estornada = false WHERE id = $1")
        .bind(nota)
        .execute(&mut *t)
        .await
        .unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("23514"), "{erro}");
}

#[sqlx::test(migrations = "./migrations")]
async fn serie_da_movimentacao_e_do_mesmo_produto(pool: PgPool) {
    let c = cenario(&pool, CNPJ_A, "nenhum").await;
    let outro = criar_produto(&pool, c.empresa, "P2", "serie").await;
    let serie: Uuid = sqlx::query_scalar(
        "INSERT INTO serie (empresa_id, produto_id, numero, filial_id, situacao) \
         VALUES ($1, $2, 'S1', $3, 'em_estoque') RETURNING id",
    )
    .bind(c.empresa)
    .bind(outro)
    .bind(c.filial)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut t = tx(&pool, &c).await;
    let (_, _, mov) = mover(&mut t, &Mov::de(&c, "entrada", dec!(1), Some(dec!(1))))
        .await
        .unwrap();
    let erro = sqlx::query(
        "INSERT INTO movimentacao_serie (empresa_id, produto_id, movimentacao_id, serie_id) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(c.empresa)
    .bind(c.produto)
    .bind(mov)
    .bind(serie)
    .execute(&mut *t)
    .await
    .unwrap_err();
    assert_eq!(sqlstate(&erro).as_deref(), Some("23503"), "{erro}");
}
