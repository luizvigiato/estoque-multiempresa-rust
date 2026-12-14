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
    fornecedor: Uuid,
}

async fn base(pool: &PgPool, cnpj: &str) -> Base {
    let (empresa, filial) = criar_empresa_teste(pool, cnpj).await;
    let colab: Uuid = sqlx::query_scalar(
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
    .bind(colab)
    .bind(format!("{cnpj}@x.com"))
    .fetch_one(pool)
    .await
    .unwrap();
    let fornecedor: Uuid = sqlx::query_scalar(
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, \
                               situacao_fornecedor) \
         VALUES ($1, '11444777000161', 'cnpj', 'F', true, 'ativo') RETURNING id",
    )
    .bind(empresa)
    .fetch_one(pool)
    .await
    .unwrap();
    Base {
        empresa,
        filial,
        usuario,
        fornecedor,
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

async fn inserir_parceiro(
    pool: &PgPool,
    empresa: Uuid,
    fornecedor: bool,
    situacao: Option<&str>,
    motivo: Option<&str>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, cliente, \
                               situacao_fornecedor, motivo_bloqueio) \
         VALUES ($1, '52998224725', 'cpf', 'P', $2, NOT $2, $3, $4) RETURNING id",
    )
    .bind(empresa)
    .bind(fornecedor)
    .bind(situacao)
    .bind(motivo)
    .fetch_one(pool)
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn fornecedor_exige_situacao(pool: PgPool) {
    let (empresa, _) = criar_empresa_teste(&pool, CNPJ_A).await;
    let e = inserir_parceiro(&pool, empresa, true, None, None)
        .await
        .unwrap_err();
    assert_eq!(codigo(&e), "23514", "{e}");
    let e = inserir_parceiro(&pool, empresa, false, Some("ativo"), None)
        .await
        .unwrap_err();
    assert_eq!(codigo(&e), "23514", "{e}");
    let e = inserir_parceiro(&pool, empresa, true, Some("suspenso"), None)
        .await
        .unwrap_err();
    assert_eq!(codigo(&e), "23514", "{e}");
    inserir_parceiro(&pool, empresa, true, Some("em_homologacao"), None)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn bloqueado_sem_motivo_barrado(pool: PgPool) {
    let (empresa, _) = criar_empresa_teste(&pool, CNPJ_A).await;
    let e = inserir_parceiro(&pool, empresa, true, Some("bloqueado"), None)
        .await
        .unwrap_err();
    assert_eq!(codigo(&e), "23514", "{e}");
    inserir_parceiro(&pool, empresa, true, Some("bloqueado"), Some("atraso"))
        .await
        .unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn avaliacao_e_conferencia_imutaveis(pool: PgPool) {
    let b = base(&pool, CNPJ_A).await;
    let mut tx = tx_app(&pool, &b).await;
    let nota: Uuid = sqlx::query_scalar(
        "INSERT INTO nota (empresa_id, filial_id, tipo, numero, serie, emissao, parceiro_id, \
                           total, criado_por) \
         VALUES ($1, $2, 'entrada', '1', '1', current_date, $3, 0, $4) RETURNING id",
    )
    .bind(b.empresa)
    .bind(b.filial)
    .bind(b.fornecedor)
    .bind(b.usuario)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conferencia (empresa_id, nota_id, data_prevista, data_recebida, \
                                  quantidade_conforme, sem_avaria, nota) \
         VALUES ($1, $2, current_date, current_date, true, true, 100)",
    )
    .bind(b.empresa)
    .bind(nota)
    .execute(&mut *tx)
    .await
    .unwrap();
    let avaliacao: Uuid = sqlx::query_scalar(
        "INSERT INTO avaliacao_fornecedor (empresa_id, parceiro_id, preco, atendimento, \
                                           documentacao, nota, avaliado_por) \
         VALUES ($1, $2, 5, 4, 3, 75, $3) RETURNING id",
    )
    .bind(b.empresa)
    .bind(b.fornecedor)
    .bind(b.usuario)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    for (sql, id) in [
        ("UPDATE conferencia SET nota = 0 WHERE nota_id = $1", nota),
        ("DELETE FROM conferencia WHERE nota_id = $1", nota),
        (
            "UPDATE avaliacao_fornecedor SET nota = 0 WHERE id = $1",
            avaliacao,
        ),
        ("DELETE FROM avaliacao_fornecedor WHERE id = $1", avaliacao),
    ] {
        let e = como_app(&pool, &b, sql, id).await.unwrap_err();
        assert_eq!(codigo(&e), "42501", "{sql}: {e}");
    }

    let e = sqlx::query(
        "INSERT INTO avaliacao_fornecedor (empresa_id, parceiro_id, preco, atendimento, \
                                           documentacao, nota, avaliado_por) \
         VALUES ($1, $2, 6, 4, 3, 75, $3)",
    )
    .bind(b.empresa)
    .bind(b.fornecedor)
    .bind(b.usuario)
    .execute(&pool)
    .await
    .unwrap_err();
    assert_eq!(codigo(&e), "23514", "{e}");
}

#[sqlx::test(migrations = "./migrations")]
async fn documento_so_marca_remocao(pool: PgPool) {
    let b = base(&pool, CNPJ_A).await;
    let mut tx = tx_app(&pool, &b).await;
    let doc: Uuid = sqlx::query_scalar(
        "INSERT INTO documento (empresa_id, entidade, entidade_id, tipo, nome_arquivo, \
                                content_type, tamanho, sha256, chave_objeto, enviado_por) \
         VALUES ($1, 'parceiro', $2, 'certidao', 'c.pdf', 'application/pdf', 10, \
                 repeat('a', 64), 'x/y', $3) RETURNING id",
    )
    .bind(b.empresa)
    .bind(b.fornecedor)
    .bind(b.usuario)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let e = como_app(
        &pool,
        &b,
        "UPDATE documento SET tipo = 'contrato' WHERE id = $1",
        doc,
    )
    .await
    .unwrap_err();
    assert_eq!(codigo(&e), "42501", "{e}");
    let e = como_app(&pool, &b, "DELETE FROM documento WHERE id = $1", doc)
        .await
        .unwrap_err();
    assert_eq!(codigo(&e), "42501", "{e}");

    let mut tx = tx_app(&pool, &b).await;
    let n =
        sqlx::query("UPDATE documento SET removido_em = now(), removido_por = $2 WHERE id = $1")
            .bind(doc)
            .bind(b.usuario)
            .execute(&mut *tx)
            .await
            .unwrap()
            .rows_affected();
    tx.commit().await.unwrap();
    assert_eq!(n, 1);

    for sql in [
        "UPDATE documento SET removido_em = NULL, removido_por = NULL WHERE id = $1",
        "UPDATE documento SET removido_em = now() WHERE id = $1",
    ] {
        let e = como_app(&pool, &b, sql, doc).await.unwrap_err();
        assert_eq!(codigo(&e), "23514", "{sql}: {e}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn outra_empresa_invisivel(pool: PgPool) {
    let a = base(&pool, CNPJ_A).await;
    let b = base(&pool, CNPJ_B).await;
    sqlx::query(
        "INSERT INTO avaliacao_fornecedor (empresa_id, parceiro_id, preco, atendimento, \
                                           documentacao, nota, avaliado_por) \
         VALUES ($1, $2, 5, 5, 5, 100, $3)",
    )
    .bind(b.empresa)
    .bind(b.fornecedor)
    .bind(b.usuario)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO config_qualidade (empresa_id, peso_automatico, janela_meses, limite_a, \
                                       limite_b, limite_alerta) VALUES ($1, 60, 12, 80, 60, 50)",
    )
    .bind(b.empresa)
    .execute(&pool)
    .await
    .unwrap();
    let mut tx = tx_app(&pool, &a).await;
    for tabela in ["avaliacao_fornecedor", "config_qualidade"] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {tabela}"))
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(n, 0, "{tabela}");
    }
}
