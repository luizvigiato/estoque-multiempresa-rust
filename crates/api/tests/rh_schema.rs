mod comum;

use api::db::tenant::{Contexto, iniciar};
use comum::criar_empresa_teste;
use sqlx::PgPool;
use uuid::Uuid;

const CNPJ_A: &str = "11222333000181";
const CNPJ_B: &str = "45723174000110";

struct Base {
    empresa: Uuid,
    filial: Uuid,
    usuario: Uuid,
    colaborador: Uuid,
}

async fn base(pool: &PgPool, cnpj: &str) -> Base {
    let (empresa, filial) = criar_empresa_teste(pool, cnpj).await;
    // Colaborador minimo (como o Plano 1 e a CLI criam): so nome e CPF.
    let colaborador: Uuid = sqlx::query_scalar(
        "INSERT INTO colaborador (empresa_id, nome, cpf) VALUES ($1, 'C', '11144477735') RETURNING id",
    )
    .bind(empresa)
    .fetch_one(pool)
    .await
    .unwrap();
    let usuario: Uuid = sqlx::query_scalar(
        "INSERT INTO usuario (empresa_id, colaborador_id, email, senha_hash) \
         VALUES ($1, $2, $3, 'h') RETURNING id",
    )
    .bind(empresa)
    .bind(colaborador)
    .bind(format!("{cnpj}@x.com"))
    .fetch_one(pool)
    .await
    .unwrap();
    Base {
        empresa,
        filial,
        usuario,
        colaborador,
    }
}

async fn tx_app(pool: &PgPool, b: &Base) -> sqlx::Transaction<'static, sqlx::Postgres> {
    iniciar(
        pool,
        &Contexto {
            empresa_id: b.empresa,
            usuario_id: Some(b.usuario),
        },
    )
    .await
    .unwrap()
}

fn codigo(e: &sqlx::Error) -> String {
    e.as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .unwrap_or_default()
        .into_owned()
}

/// Executa `sql` (com $1 = id) como `estoque_app` numa transacao propria.
async fn como_app(pool: &PgPool, b: &Base, sql: &str, id: Uuid) -> Result<u64, sqlx::Error> {
    let mut tx = tx_app(pool, b).await;
    let r = sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(r.rows_affected())
}

/// Registra ferias como `estoque_app`.
async fn inserir_ferias(
    pool: &PgPool,
    b: &Base,
    inicio: &str,
    fim: &str,
) -> Result<Uuid, sqlx::Error> {
    let mut tx = tx_app(pool, b).await;
    let id = sqlx::query_scalar(
        "INSERT INTO ferias (empresa_id, colaborador_id, tipo, inicio, fim, registrado_por) \
         VALUES ($1, $2, 'fracionada', $3::date, $4::date, $5) RETURNING id",
    )
    .bind(b.empresa)
    .bind(b.colaborador)
    .bind(inicio)
    .bind(fim)
    .bind(b.usuario)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

async fn cancelar(pool: &PgPool, b: &Base, id: Uuid) {
    let mut tx = tx_app(pool, b).await;
    let n = sqlx::query(
        "UPDATE ferias SET cancelada_em = now(), cancelada_por = $2, \
                           motivo_cancelamento = 'erro' WHERE id = $1",
    )
    .bind(id)
    .bind(b.usuario)
    .execute(&mut *tx)
    .await
    .unwrap()
    .rows_affected();
    tx.commit().await.unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn ferias_sobrepostas_barradas(pool: PgPool) {
    let b = base(&pool, CNPJ_A).await;
    let primeira = inserir_ferias(&pool, &b, "2027-01-10", "2027-01-20")
        .await
        .unwrap();
    let dias: i32 = sqlx::query_scalar("SELECT dias FROM ferias WHERE id = $1")
        .bind(primeira)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(dias, 11);
    // Encosta no ultimo dia (intervalo fechado): sobrepoe.
    let e = inserir_ferias(&pool, &b, "2027-01-20", "2027-01-25")
        .await
        .unwrap_err();
    assert_eq!(codigo(&e), "23P01", "{e}");
    // Dia seguinte ao fim: livre.
    inserir_ferias(&pool, &b, "2027-01-21", "2027-01-25")
        .await
        .unwrap();
    let e = inserir_ferias(&pool, &b, "2027-01-05", "2027-01-04")
        .await
        .unwrap_err();
    assert_eq!(codigo(&e), "23514", "{e}");

    cancelar(&pool, &b, primeira).await;
    inserir_ferias(&pool, &b, "2027-01-10", "2027-01-20")
        .await
        .unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn ferias_so_cancela(pool: PgPool) {
    let b = base(&pool, CNPJ_A).await;
    let id = inserir_ferias(&pool, &b, "2027-02-01", "2027-02-10")
        .await
        .unwrap();
    for sql in [
        "UPDATE ferias SET inicio = '2027-02-02' WHERE id = $1",
        "UPDATE ferias SET tipo = 'integral' WHERE id = $1",
        "DELETE FROM ferias WHERE id = $1",
    ] {
        let e = como_app(&pool, &b, sql, id).await.unwrap_err();
        assert_eq!(codigo(&e), "42501", "{sql}: {e}");
    }
    // Cancelar exige motivo e autor juntos.
    let e = como_app(
        &pool,
        &b,
        "UPDATE ferias SET cancelada_em = now() WHERE id = $1",
        id,
    )
    .await
    .unwrap_err();
    assert_eq!(codigo(&e), "23514", "{e}");

    cancelar(&pool, &b, id).await;
    for sql in [
        "UPDATE ferias SET cancelada_em = NULL, cancelada_por = NULL, \
                           motivo_cancelamento = NULL WHERE id = $1",
        "UPDATE ferias SET motivo_cancelamento = 'outro' WHERE id = $1",
    ] {
        let e = como_app(&pool, &b, sql, id).await.unwrap_err();
        assert_eq!(codigo(&e), "23514", "{sql}: {e}");
        assert!(e.to_string().contains("cancelamento"), "{e}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn desligado_exige_data(pool: PgPool) {
    let b = base(&pool, CNPJ_A).await;
    let situacao: String = sqlx::query_scalar("SELECT situacao FROM colaborador WHERE id = $1")
        .bind(b.colaborador)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(situacao, "ativo");
    for sql in [
        "UPDATE colaborador SET situacao = 'desligado' WHERE id = $1",
        "UPDATE colaborador SET desligamento = '2027-01-01' WHERE id = $1",
        "UPDATE colaborador SET situacao = 'ferias' WHERE id = $1",
        "UPDATE colaborador SET admissao = '2027-01-02', desligamento = '2027-01-01', \
                                situacao = 'desligado' WHERE id = $1",
        "UPDATE colaborador SET salario = 0 WHERE id = $1",
        "UPDATE colaborador SET tipo_contrato = 'freela' WHERE id = $1",
    ] {
        let e = como_app(&pool, &b, sql, b.colaborador).await.unwrap_err();
        assert_eq!(codigo(&e), "23514", "{sql}: {e}");
    }
    let n = como_app(
        &pool,
        &b,
        "UPDATE colaborador SET admissao = '2026-01-01', desligamento = '2026-01-01', \
                                situacao = 'desligado', tipo_contrato = 'clt', \
                                salario = 1500.50 WHERE id = $1",
        b.colaborador,
    )
    .await
    .unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn documento_aceita_colaborador(pool: PgPool) {
    let b = base(&pool, CNPJ_A).await;
    let inserir = |filial: Option<Uuid>| {
        let pool = pool.clone();
        let (empresa, colaborador, usuario) = (b.empresa, b.colaborador, b.usuario);
        async move {
            sqlx::query(
                "INSERT INTO documento (empresa_id, entidade, entidade_id, filial_id, tipo, \
                                        nome_arquivo, content_type, tamanho, sha256, \
                                        chave_objeto, enviado_por) \
                 VALUES ($1, 'colaborador', $2, $3, 'aso', 'a.pdf', 'application/pdf', 10, \
                         repeat('a', 64), gen_random_uuid()::text, $4)",
            )
            .bind(empresa)
            .bind(colaborador)
            .bind(filial)
            .bind(usuario)
            .execute(&pool)
            .await
        }
    };
    // Documento de colaborador nao tem filial.
    let e = inserir(Some(b.filial)).await.unwrap_err();
    assert_eq!(codigo(&e), "23514", "{e}");
    inserir(None).await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn lotacao_nao_referencia_outra_empresa(pool: PgPool) {
    let a = base(&pool, CNPJ_A).await;
    let b = base(&pool, CNPJ_B).await;
    let e = sqlx::query("UPDATE colaborador SET filial_id = $2 WHERE id = $1")
        .bind(a.colaborador)
        .bind(b.filial)
        .execute(&pool)
        .await
        .unwrap_err();
    assert_eq!(codigo(&e), "23503", "{e}");
}

#[sqlx::test(migrations = "./migrations")]
async fn outra_empresa_invisivel(pool: PgPool) {
    let a = base(&pool, CNPJ_A).await;
    let b = base(&pool, CNPJ_B).await;
    inserir_ferias(&pool, &b, "2027-03-01", "2027-03-10")
        .await
        .unwrap();
    let mut tx = tx_app(&pool, &a).await;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM ferias")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let e = sqlx::query(
        "INSERT INTO ferias (empresa_id, colaborador_id, tipo, inicio, fim, registrado_por) \
         VALUES ($1, $2, 'integral', '2027-04-01', '2027-04-30', $3)",
    )
    .bind(b.empresa)
    .bind(b.colaborador)
    .bind(b.usuario)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert!(e.to_string().contains("row-level security"), "{e}");
}
