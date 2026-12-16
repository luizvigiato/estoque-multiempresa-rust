//! `estoque-cli seed-demo`: dados coerentes, cadeia valida, API le tudo, roda uma vez so.
use api::estado::Estado;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use cli::demo::seed_demo;
use cli::{NovaEmpresa, criar_empresa};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

/// So destes testes; a senha real da demonstracao vem de `SEED_SENHA`.
const SENHA: &str = "senha-de-teste-do-seed";

async fn contar(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

async fn chamar(
    app: &Router,
    metodo: &str,
    uri: &str,
    token: Option<&str>,
    filial: Option<Uuid>,
    corpo: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(metodo).uri(uri);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    if let Some(f) = filial {
        req = req.header("x-filial-id", f.to_string());
    }
    let corpo = match corpo {
        Some(v) => {
            req = req.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = app.clone().oneshot(req.body(corpo).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

#[sqlx::test(migrations = "../api/migrations")]
async fn seed_cria_duas_empresas(pool: PgPool) {
    let inicio = std::time::Instant::now();
    let usuarios = seed_demo(&pool, SENHA).await.unwrap();
    eprintln!("seed-demo levou {:?}", inicio.elapsed());
    assert_eq!(usuarios.len(), 10);

    for (sql, min, max) in [
        ("SELECT count(*) FROM empresa", 2, 2),
        ("SELECT count(*) FROM filial", 5, 5),
        (
            "SELECT count(*) FROM usuario WHERE NOT trocar_senha AND totp_ativado_em IS NULL",
            10,
            10,
        ),
        ("SELECT count(*) FROM colaborador", 20, 20),
        ("SELECT count(*) FROM produto", 76, 76),
        (
            "SELECT count(*) FROM produto WHERE rastreio = 'lote'",
            12,
            12,
        ),
        (
            "SELECT count(*) FROM produto WHERE rastreio = 'serie'",
            8,
            8,
        ),
        ("SELECT count(*) FROM parceiro WHERE fornecedor", 16, 16),
        (
            "SELECT count(*) FROM parceiro WHERE situacao_fornecedor = 'bloqueado'",
            2,
            2,
        ),
        (
            "SELECT count(*) FROM parceiro WHERE situacao_fornecedor = 'em_homologacao'",
            2,
            2,
        ),
        (
            "SELECT count(*) FROM nota WHERE tipo = 'entrada'",
            120,
            2000,
        ),
        ("SELECT count(*) FROM nota WHERE tipo = 'saida'", 400, 4000),
        ("SELECT count(*) FROM conferencia", 120, 2000),
        ("SELECT count(*) FROM avaliacao_fornecedor", 28, 28),
        (
            "SELECT count(*) FROM transferencia WHERE situacao = 'recebida'",
            10,
            100,
        ),
        (
            "SELECT count(*) FROM transferencia WHERE situacao = 'pendente'",
            2,
            2,
        ),
        (
            "SELECT count(*) FROM movimentacao WHERE tipo = 'ajuste'",
            6,
            100,
        ),
        ("SELECT count(*) FROM movimentacao", 1500, 20000),
        ("SELECT count(*) FROM serie", 20, 2000),
        ("SELECT count(*) FROM ferias", 6, 6),
        ("SELECT count(*) FROM produto_minimo", 20, 20),
    ] {
        let n = contar(&pool, sql).await;
        assert!(
            (min..=max).contains(&n),
            "{sql}: {n} fora de [{min}, {max}]"
        );
    }
    // Saldos do livro-razao batem com a soma das movimentacoes.
    assert_eq!(
        contar(
            &pool,
            "SELECT count(*) FROM saldo s WHERE s.quantidade <> (SELECT sum(m.quantidade) \
             FROM movimentacao m WHERE m.filial_id = s.filial_id AND m.produto_id = s.produto_id)"
        )
        .await,
        0
    );
    // Seis meses, em dias uteis e horario comercial de Sao Paulo, sem nada no futuro.
    for tabela in ["movimentacao", "auditoria", "nota"] {
        let fora: i64 = contar(
            &pool,
            &format!(
                "SELECT count(*) FROM {tabela} WHERE criado_em > now() \
                 OR criado_em < now() - interval '6 months 5 days' \
                 OR extract(isodow FROM criado_em AT TIME ZONE 'America/Sao_Paulo') > 5 \
                 OR extract(hour FROM criado_em AT TIME ZONE 'America/Sao_Paulo') NOT BETWEEN 8 AND 17"
            ),
        )
        .await;
        assert_eq!(fora, 0, "{tabela} fora do periodo");
    }
    assert!(
        contar(
            &pool,
            "SELECT count(*) FROM movimentacao WHERE criado_em < now() - interval '5 months'"
        )
        .await
            > 0
    );
    // A ordem da cadeia (id) e a do tempo.
    assert_eq!(
        contar(
            &pool,
            "SELECT count(*) FROM (SELECT criado_em < lag(criado_em) OVER \
             (PARTITION BY empresa_id ORDER BY id) AS volta FROM auditoria) a WHERE volta"
        )
        .await,
        0
    );
    // Uma ferias em curso por empresa (hoje em Sao Paulo).
    assert_eq!(
        contar(
            &pool,
            "SELECT count(*) FROM ferias \
             WHERE (now() AT TIME ZONE 'America/Sao_Paulo')::date BETWEEN inicio AND fim"
        )
        .await,
        2
    );
    let empresas: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM empresa")
        .fetch_all(&pool)
        .await
        .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    for e in empresas {
        assert_eq!(api::auditoria::verificar(&mut conn, e).await.unwrap(), None);
    }
}

/// Cada perfil entra pelo login de verdade; painel, ranking, relatorios e verificacao da
/// cadeia pela API trazem dados.
#[sqlx::test(migrations = "../api/migrations")]
async fn login_painel_e_relatorios(pool: PgPool) {
    let usuarios = seed_demo(&pool, SENHA).await.unwrap();
    let hoje = chrono::Utc::now().date_naive();
    for cnpj in ["99.999.999/0001", "87.654.321/0001"] {
        // Um estado por empresa: o limite de login e de 10 por minuto por IP.
        let app = api::app(Estado::novo(pool.clone()));
        let mut admin = None;
        for u in usuarios.iter().filter(|u| u.cnpj.starts_with(cnpj)) {
            let (s, v) = chamar(
                &app,
                "POST",
                "/auth/login",
                None,
                None,
                Some(json!({"cnpj": u.cnpj, "email": u.email, "senha": SENHA})),
            )
            .await;
            assert_eq!(s, StatusCode::OK, "{} {v}", u.email);
            let token = v["token"].as_str().unwrap().to_owned();
            let (s, eu) = chamar(&app, "GET", "/auth/eu", Some(&token), None, None).await;
            assert_eq!(s, StatusCode::OK, "{eu}");
            if u.perfil == "Administrador" {
                admin = Some(token);
            }
        }
        let token = admin.unwrap();
        let t = Some(token.as_str());
        let matriz: Uuid = sqlx::query_scalar(
            "SELECT f.id FROM filial f JOIN empresa e ON e.id = f.empresa_id \
             WHERE f.matriz AND e.cnpj LIKE $1",
        )
        .bind(format!("{}%", cnpj.replace(['.', '/'], "")))
        .fetch_one(&pool)
        .await
        .unwrap();

        let (s, p) = chamar(&app, "GET", "/painel", t, Some(matriz), None).await;
        assert_eq!(s, StatusCode::OK);
        for cartao in [
            "abaixo_minimo",
            "vencendo_30_dias",
            "transferencias_pendentes",
            "fornecedores_classe_c",
        ] {
            assert!(p[cartao].as_i64().unwrap() >= 1, "{cartao}: {p}");
        }

        let (s, r) = chamar(&app, "GET", "/fornecedores/qualidade", t, None, None).await;
        assert_eq!(s, StatusCode::OK);
        let classes: Vec<&str> = r
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|q| q["classe"].as_str())
            .collect();
        for c in ["A", "B", "C"] {
            assert!(classes.contains(&c), "sem classe {c}: {r}");
        }
        assert!(
            r.as_array()
                .unwrap()
                .iter()
                .any(|q| q["situacao"] == "bloqueado" && q["classe"] == "C")
        );

        let de = hoje - chrono::Months::new(6);
        for uri in [
            "/relatorios/posicao_estoque".to_owned(),
            format!("/relatorios/movimentacoes?de={de}&ate={hoje}"),
            "/relatorios/ranking_fornecedores".to_owned(),
            format!("/relatorios/auditoria?de={de}&ate={hoje}"),
        ] {
            let (s, v) = chamar(&app, "GET", &uri, t, Some(matriz), None).await;
            assert_eq!(s, StatusCode::OK, "{uri}: {v}");
            assert!(!v["linhas"].as_array().unwrap().is_empty(), "{uri} vazio");
        }

        let (s, v) = chamar(&app, "GET", "/auditoria/verificar", t, None, None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["valida"], true);
    }
}

#[sqlx::test(migrations = "../api/migrations")]
async fn segunda_execucao_recusada(pool: PgPool) {
    assert!(seed_demo(&pool, "curta").await.is_err());
    assert_eq!(contar(&pool, "SELECT count(*) FROM empresa").await, 0);
    seed_demo(&pool, SENHA).await.unwrap();
    let auditoria = contar(&pool, "SELECT count(*) FROM auditoria").await;
    let erro = seed_demo(&pool, SENHA).await.err().unwrap().to_string();
    assert!(erro.contains("ja tem empresas"), "{erro}");
    assert_eq!(contar(&pool, "SELECT count(*) FROM empresa").await, 2);
    assert_eq!(
        contar(&pool, "SELECT count(*) FROM auditoria").await,
        auditoria
    );
}

#[sqlx::test(migrations = "../api/migrations")]
async fn recusa_banco_com_outra_empresa(pool: PgPool) {
    criar_empresa(
        &pool,
        NovaEmpresa {
            razao_social: "Acme Ltda".into(),
            nome_fantasia: "Acme".into(),
            cnpj: "11222333000181".into(),
            regime: "simples".into(),
            admin_nome: "Admin".into(),
            admin_cpf: "11144477735".into(),
            admin_email: "admin@acme.com".into(),
            admin_senha: "senha-bem-longa".into(),
        },
    )
    .await
    .unwrap();
    assert!(seed_demo(&pool, SENHA).await.is_err());
    assert_eq!(contar(&pool, "SELECT count(*) FROM empresa").await, 1);
}

#[sqlx::test(migrations = "../api/migrations")]
async fn falha_no_meio_nao_deixa_residuos(pool: PgPool) {
    // Avaliacoes so acontecem depois de semanas de notas da primeira empresa.
    sqlx::raw_sql(
        "CREATE FUNCTION falhar() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'falha de teste'; END $$; \
         CREATE TRIGGER falhar BEFORE INSERT ON avaliacao_fornecedor \
         FOR EACH ROW EXECUTE FUNCTION falhar()",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(seed_demo(&pool, SENHA).await.is_err());
    for tabela in [
        "empresa",
        "usuario",
        "nota",
        "movimentacao",
        "auditoria",
        "saldo",
    ] {
        assert_eq!(
            contar(&pool, &format!("SELECT count(*) FROM {tabela}")).await,
            0,
            "{tabela}"
        );
    }
}
