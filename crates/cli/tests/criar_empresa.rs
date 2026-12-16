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
    assert_eq!(
        contar(&pool, "SELECT count(*) FROM atribuicao a JOIN perfil p ON p.id = a.perfil_id WHERE a.filial_id IS NULL AND p.nome = 'Administrador'").await,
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

#[sqlx::test(migrations = "../api/migrations")]
async fn mesmo_email_em_outra_empresa(pool: PgPool) {
    criar_empresa(&pool, dados("11222333000181")).await.unwrap();
    // O e-mail e unico so dentro da empresa.
    criar_empresa(&pool, dados("45723174000110")).await.unwrap();
    assert_eq!(
        contar(
            &pool,
            "SELECT count(*) FROM usuario WHERE email = 'admin@acme.com'"
        )
        .await,
        2
    );
}

#[sqlx::test(migrations = "../api/migrations")]
async fn falha_tardia_nao_deixa_residuos(pool: PgPool) {
    criar_empresa(&pool, dados("11222333000181")).await.unwrap();
    // Falha so no insert do usuario, depois de empresa/perfis.
    sqlx::raw_sql(
        "CREATE FUNCTION falhar() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'falha de teste'; END $$; \
         CREATE TRIGGER falhar BEFORE INSERT ON usuario FOR EACH ROW EXECUTE FUNCTION falhar()",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(criar_empresa(&pool, dados("45723174000110")).await.is_err());
    assert_eq!(
        contar(
            &pool,
            "SELECT count(*) FROM empresa WHERE cnpj = '45723174000110'"
        )
        .await,
        0
    );
    assert_eq!(contar(&pool, "SELECT count(*) FROM perfil").await, 5);
    assert_eq!(contar(&pool, "SELECT count(*) FROM filial").await, 1);
}

#[sqlx::test(migrations = "../api/migrations")]
async fn valida_email_e_nomes(pool: PgPool) {
    let casos: [fn(&mut NovaEmpresa); 4] = [
        |d| d.admin_email = "sem-arroba".into(),
        |d| d.razao_social = "  ".into(),
        |d| d.nome_fantasia = String::new(),
        |d| d.admin_nome = " ".into(),
    ];
    for alterar in casos {
        let mut d = dados("11222333000181");
        alterar(&mut d);
        assert!(criar_empresa(&pool, d).await.is_err());
    }
    assert_eq!(contar(&pool, "SELECT count(*) FROM empresa").await, 0);
    let mut d = dados("11222333000181");
    d.admin_email = "  admin@acme.com ".into();
    criar_empresa(&pool, d).await.unwrap();
    assert_eq!(
        contar(
            &pool,
            "SELECT count(*) FROM usuario WHERE email = 'admin@acme.com'"
        )
        .await,
        1
    );
}
