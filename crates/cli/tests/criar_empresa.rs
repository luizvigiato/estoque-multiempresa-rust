use cli::{NovaEmpresa, criar_empresa};
use sqlx::PgPool;

fn dados(cnpj: &str) -> NovaEmpresa {
    NovaEmpresa {
        razao_social: "Acme Ltda".into(),
        nome_fantasia: "Acme".into(),
        cnpj: cnpj.into(),
        regime: "simples".into(),
        admin_nome: "Admin".into(),
        admin_cpf: "11144477735".into(),
        admin_email: "admin@acme.com".into(),
        admin_senha: "senha-bem-longa".into(),
    }
}

async fn contar(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn cria_empresa_completa(pool: PgPool) {
    let id = criar_empresa(&pool, dados("11222333000181")).await.unwrap();
    assert_eq!(
        contar(&pool, "SELECT count(*) FROM filial WHERE matriz").await,
        1
    );
    assert_eq!(contar(&pool, "SELECT count(*) FROM perfil").await, 5);
    assert_eq!(contar(&pool, "SELECT count(*) FROM usuario").await, 1);
    assert_eq!(
        contar(&pool, "SELECT count(*) FROM auditoria WHERE acao='criar' AND entidade='empresa' AND usuario_id IS NULL").await,
        1
    );
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(
        api::auditoria::verificar(&mut conn, id).await.unwrap(),
        None
    );
}

#[sqlx::test(migrations = "../api/migrations")]
async fn cnpj_invalido_erro(pool: PgPool) {
    assert!(criar_empresa(&pool, dados("11222333000182")).await.is_err());
    assert_eq!(contar(&pool, "SELECT count(*) FROM empresa").await, 0);
}
