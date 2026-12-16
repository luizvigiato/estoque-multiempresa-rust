//! `GET /painel`: contagens dos cartoes e `null` sem permissao.
mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use chrono::{Days, NaiveDate};
use comum::{chamar, criar_empresa_teste, criar_usuario_teste, login};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-forte-123";

struct Amb {
    pool: PgPool,
    app: Router,
    token: String,
    empresa: Uuid,
    filial: Uuid,
    filial_b: Uuid,
    usuario: Uuid,
    hoje: NaiveDate,
}

async fn ambiente(pool: &PgPool) -> Amb {
    let (empresa, filial) = criar_empresa_teste(pool, "11222333000181").await;
    let filial_b: Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, 'Filial B', '11222333000262') RETURNING id",
    )
    .bind(empresa)
    .fetch_one(pool)
    .await
    .unwrap();
    let usuario = criar_usuario_teste(
        pool,
        empresa,
        "a@x.com",
        SENHA,
        &[
            "produto.ver",
            "estoque.ajustar",
            "fornecedor.ver",
            "fornecedor.editar",
        ],
        None,
    )
    .await;
    let app = app(Estado::novo(pool.clone()));
    let token = login(&app, "a@x.com", SENHA).await;
    // Hoje no fuso dos relatorios (o UTC vira o dia as 21h).
    let hoje = sqlx::query_scalar("SELECT (now() AT TIME ZONE 'America/Sao_Paulo')::date")
        .fetch_one(pool)
        .await
        .unwrap();
    Amb {
        pool: pool.clone(),
        app,
        token,
        empresa,
        filial,
        filial_b,
        usuario,
        hoje,
    }
}

impl Amb {
    async fn produto(&self, codigo: &str, rastreio: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
             VALUES ($1, $2, 'Produto ' || $2, 'UN', $3) RETURNING id",
        )
        .bind(self.empresa)
        .bind(codigo)
        .bind(rastreio)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn post(&self, uri: &str, corpo: Value) {
        let (s, v) = chamar(
            &self.app,
            Method::POST,
            uri,
            Some(&self.token),
            Some(self.filial),
            Some(corpo),
        )
        .await;
        assert!(s.is_success(), "{uri}: {s} {v}");
    }

    async fn transferencia(&self, origem: Uuid, destino: Uuid) {
        sqlx::query(
            "INSERT INTO transferencia (empresa_id, origem_id, destino_id, criado_por) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(self.empresa)
        .bind(origem)
        .bind(destino)
        .bind(self.usuario)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn documento(&self, parceiro: Uuid, validade: NaiveDate) {
        sqlx::query(
            "INSERT INTO documento (empresa_id, entidade, entidade_id, tipo, nome_arquivo, \
                                    content_type, tamanho, sha256, chave_objeto, enviado_por, validade) \
             VALUES ($1, 'parceiro', $2, 'certidao', 'c.pdf', 'application/pdf', 10, \
                     repeat('a', 64), gen_random_uuid()::text, $3, $4)",
        )
        .bind(self.empresa)
        .bind(parceiro)
        .bind(self.usuario)
        .bind(validade)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn painel(&self, token: &str, filial: Option<Uuid>) -> Value {
        let (s, v) = chamar(&self.app, Method::GET, "/painel", Some(token), filial, None).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn painel_contagens(pool: PgPool) {
    let a = ambiente(&pool).await;
    // Abaixo do minimo: P2 (3 de 10); P1 sem minimo nao conta.
    let p1 = a.produto("P1", "nenhum").await;
    let p2 = a.produto("P2", "nenhum").await;
    for p in [p1, p2] {
        a.post(
            "/estoque/ajustes",
            json!({"produto_id": p, "quantidade": "3", "custo_unitario": "1",
                   "justificativa": "inventario"}),
        )
        .await;
    }
    sqlx::query(
        "INSERT INTO produto_minimo (empresa_id, filial_id, produto_id, quantidade) \
         VALUES ($1, $2, $3, 10)",
    )
    .bind(a.empresa)
    .bind(a.filial)
    .bind(p2)
    .execute(&pool)
    .await
    .unwrap();
    // Vencendo em 30 dias: so o lote de daqui a 10 dias.
    let p3 = a.produto("P3", "lote").await;
    for (cod, dias) in [("L1", 10), ("L2", 100)] {
        a.post(
            "/estoque/ajustes",
            json!({"produto_id": p3, "quantidade": "5", "custo_unitario": "1",
                   "lote": {"codigo": cod, "validade": a.hoje + Days::new(dias)},
                   "justificativa": "inventario"}),
        )
        .await;
    }
    // Pendente chegando na Matriz conta; saindo dela, nao.
    a.transferencia(a.filial_b, a.filial).await;
    a.transferencia(a.filial, a.filial_b).await;
    // Fornecedores: classe C (nota 0), A (nota 100) e sem nota (nao e C).
    let mut fornecedores = vec![];
    for (doc, nome, n) in [
        ("45723174000110", "Ruim", Some(1)),
        ("11444777000161", "Bom", Some(5)),
        ("11222333000181", "Novo", None),
    ] {
        let f = comum::fornecedor_ativo(&a.app, &a.token, nome, doc).await;
        if let Some(n) = n {
            a.post(
                &format!("/parceiros/{f}/avaliacoes"),
                json!({"preco": n, "atendimento": n, "documentacao": n}),
            )
            .await;
        }
        fornecedores.push(f);
    }
    // Documentos: vencido e vencendo contam; o de 60 dias, nao.
    a.documento(fornecedores[0], a.hoje - Days::new(1)).await;
    a.documento(fornecedores[1], a.hoje + Days::new(5)).await;
    a.documento(fornecedores[2], a.hoje + Days::new(60)).await;

    let v = a.painel(&a.token, Some(a.filial)).await;
    assert_eq!(
        v,
        json!({
            "abaixo_minimo": 1,
            "vencendo_30_dias": 1,
            "transferencias_pendentes": 1,
            "documentos_vencendo": 2,
            "fornecedores_classe_c": 1,
        })
    );
    // Na Filial B: as contagens de estoque sao dela.
    let v = a.painel(&a.token, Some(a.filial_b)).await;
    assert_eq!(v["abaixo_minimo"], 0);
    assert_eq!(v["vencendo_30_dias"], 0);
    assert_eq!(v["transferencias_pendentes"], 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn painel_sem_permissao_null(pool: PgPool) {
    let a = ambiente(&pool).await;
    let estoque = [
        "abaixo_minimo",
        "vencendo_30_dias",
        "transferencias_pendentes",
    ];
    let fornecedor = ["documentos_vencendo", "fornecedores_classe_c"];

    // produto.ver so na Matriz; na Filial B so outra permissao.
    let u = criar_usuario_teste(
        &pool,
        a.empresa,
        "p@x.com",
        SENHA,
        &["produto.ver"],
        Some(a.filial),
    )
    .await;
    comum::adicionar_atribuicao(&pool, a.empresa, u, &["relatorio.ver"], Some(a.filial_b)).await;
    let t = login(&a.app, "p@x.com", SENHA).await;
    let v = a.painel(&t, Some(a.filial)).await;
    for c in estoque {
        assert_eq!(v[c], 0, "{c}: {v}");
    }
    for c in fornecedor {
        assert_eq!(v[c], Value::Null, "{c}: {v}");
    }
    let v = a.painel(&t, Some(a.filial_b)).await;
    for c in estoque.iter().chain(&fornecedor) {
        assert_eq!(v[c], Value::Null, "{c}: {v}");
    }

    // So fornecedor.ver (global): estoque nulo, fornecedores contados. Sem filial ativa, idem.
    criar_usuario_teste(
        &pool,
        a.empresa,
        "f@x.com",
        SENHA,
        &["fornecedor.ver"],
        None,
    )
    .await;
    let t = login(&a.app, "f@x.com", SENHA).await;
    for filial in [Some(a.filial), None] {
        let v = a.painel(&t, filial).await;
        for c in estoque {
            assert_eq!(v[c], Value::Null, "{c}: {v}");
        }
        for c in fornecedor {
            assert_eq!(v[c], 0, "{c}: {v}");
        }
    }
    // produto.ver global sem filial ativa: os cartoes de estoque precisam de uma filial.
    let v = a.painel(&a.token, None).await;
    for c in estoque {
        assert_eq!(v[c], Value::Null, "{c}: {v}");
    }
    assert_eq!(v["fornecedores_classe_c"], 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn pendentes_so_recebimento_na_filial_ativa(pool: PgPool) {
    let a = ambiente(&pool).await;
    // So enviada pela Matriz: nao conta nela; conta no destino.
    a.transferencia(a.filial, a.filial_b).await;
    let v = a.painel(&a.token, Some(a.filial)).await;
    assert_eq!(v["transferencias_pendentes"], 0);
    let v = a.painel(&a.token, Some(a.filial_b)).await;
    assert_eq!(v["transferencias_pendentes"], 1);
    // Recebida ou cancelada nao conta.
    sqlx::query("UPDATE transferencia SET situacao = 'cancelada'")
        .execute(&pool)
        .await
        .unwrap();
    let v = a.painel(&a.token, Some(a.filial_b)).await;
    assert_eq!(v["transferencias_pendentes"], 0);
}
