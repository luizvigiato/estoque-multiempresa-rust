//! `GET /relatorios/{tipo}`: previa JSON dos relatorios, permissoes e limites.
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
const INVALIDO: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;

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
            "relatorio.ver",
            "fornecedor.ver",
            "fornecedor.editar",
            "auditoria.ver",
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

fn br(d: NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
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

    async fn req_em(&self, filial: Uuid, m: Method, uri: &str, corpo: Option<Value>) -> Value {
        let (s, v) = chamar(&self.app, m, uri, Some(&self.token), Some(filial), corpo).await;
        assert!(s.is_success(), "{uri}: {s} {v}");
        v
    }

    async fn ajuste_em(&self, filial: Uuid, corpo: Value) {
        self.req_em(filial, Method::POST, "/estoque/ajustes", Some(corpo))
            .await;
    }

    async fn ajuste(&self, p: Uuid, q: &str, custo: &str) {
        self.ajuste_em(
            self.filial,
            json!({"produto_id": p, "quantidade": q, "custo_unitario": custo,
                   "justificativa": "inventario"}),
        )
        .await;
    }

    async fn relatorio(&self, uri: &str) -> (StatusCode, Value) {
        chamar(
            &self.app,
            Method::GET,
            uri,
            Some(&self.token),
            Some(self.filial),
            None,
        )
        .await
    }

    async fn ok(&self, uri: &str) -> Value {
        let (s, v) = self.relatorio(uri).await;
        assert_eq!(s, StatusCode::OK, "{uri}: {v}");
        v
    }

    /// Usuario com as permissoes na filial dada (ou global) e o token dele.
    async fn outro(&self, email: &str, permissoes: &[&str], filial: Option<Uuid>) -> String {
        criar_usuario_teste(&self.pool, self.empresa, email, SENHA, permissoes, filial).await;
        login(&self.app, email, SENHA).await
    }
}

fn linhas(v: &Value) -> Vec<Vec<String>> {
    v["linhas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            l.as_array()
                .unwrap()
                .iter()
                .map(|c| c.as_str().unwrap().to_owned())
                .collect()
        })
        .collect()
}

fn codigos(v: &Value) -> Vec<String> {
    v["colunas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["codigo"].as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn posicao_estoque(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    a.ajuste(p, "1000", "1.2345").await;
    let v = a.ok("/relatorios/posicao_estoque").await;
    assert_eq!(v["tipo"], "posicao_estoque");
    assert_eq!(
        codigos(&v),
        [
            "filial",
            "codigo",
            "descricao",
            "unidade",
            "quantidade",
            "custo_medio",
            "valor"
        ]
    );
    assert_eq!(v["colunas"][4]["alinhamento"], "direita");
    assert_eq!(
        linhas(&v),
        [[
            "Matriz",
            "P1",
            "Produto P1",
            "UN",
            "1.000",
            "1,23",
            "1.234,50"
        ]]
    );
    assert_eq!(v["total_linhas"], 1);
    assert_eq!(v["totais"][0]["valor"], "1.234,50");
    assert_eq!(v["filtros"][0]["valor"], "Matriz");
}

#[sqlx::test(migrations = "./migrations")]
async fn posicao_todas_respeita_filiais(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    a.ajuste(p, "2", "10").await;
    a.ajuste_em(
        a.filial_b,
        json!({"produto_id": p, "quantidade": "3", "custo_unitario": "10",
               "justificativa": "inventario"}),
    )
    .await;
    // Admin global: as duas filiais.
    let v = a.ok("/relatorios/posicao_estoque?todas=true").await;
    let filiais: Vec<String> = linhas(&v).into_iter().map(|l| l[0].clone()).collect();
    assert_eq!(filiais, ["Filial B", "Matriz"]);
    assert_eq!(v["totais"][0]["valor"], "50,00");

    // produto.ver so na Matriz; na Filial B so relatorio.ver.
    let t = a
        .outro("r@x.com", &["produto.ver", "relatorio.ver"], Some(a.filial))
        .await;
    comum::adicionar_atribuicao(
        &pool,
        a.empresa,
        sqlx::query_scalar("SELECT id FROM usuario WHERE email = 'r@x.com'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        &["relatorio.ver"],
        Some(a.filial_b),
    )
    .await;
    for filial in [a.filial, a.filial_b] {
        let (s, v) = chamar(
            &a.app,
            Method::GET,
            "/relatorios/posicao_estoque?todas=true",
            Some(&t),
            Some(filial),
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let filiais: Vec<String> = linhas(&v).into_iter().map(|l| l[0].clone()).collect();
        assert_eq!(filiais, ["Matriz"]);
    }
    // So a filial ativa, sem produto.ver nela: 403.
    let (s, v) = chamar(
        &a.app,
        Method::GET,
        "/relatorios/posicao_estoque",
        Some(&t),
        Some(a.filial_b),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
}

#[sqlx::test(migrations = "./migrations")]
async fn movimentacoes(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    a.ajuste(p, "1000", "1.2345").await;
    let hoje = br(a.hoje);
    let uri = format!("/relatorios/movimentacoes?de={0}&ate={0}", a.hoje);
    let v = a.ok(&uri).await;
    assert_eq!(
        codigos(&v),
        [
            "data_hora",
            "tipo",
            "codigo",
            "descricao",
            "lote",
            "series",
            "quantidade",
            "custo_unitario",
            "valor",
            "usuario"
        ]
    );
    let l = &linhas(&v)[0];
    assert!(l[0].starts_with(&hoje), "{l:?}");
    assert_eq!(
        l[1..],
        [
            "Ajuste",
            "P1",
            "Produto P1",
            "",
            "",
            "1.000",
            "1,23",
            "1.234,50",
            "a@x.com"
        ]
    );
    assert!(
        v["filtros"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["valor"] == format!("{hoje} a {hoje}"))
    );
    // Filtro de tipo.
    let v = a.ok(&format!("{uri}&tipo=entrada")).await;
    assert_eq!(v["total_linhas"], 0);
    let v = a.ok(&format!("{uri}&tipo=ajuste")).await;
    assert_eq!(v["total_linhas"], 1);
    let (s, v) = a.relatorio(&format!("{uri}&tipo=xyz")).await;
    assert_eq!((s, v["campo"].as_str()), (INVALIDO, Some("tipo")));
    // Fora do periodo.
    let ontem = a.hoje - Days::new(1);
    let v = a
        .ok(&format!("/relatorios/movimentacoes?de={ontem}&ate={ontem}"))
        .await;
    assert_eq!(v["total_linhas"], 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn abaixo_minimo(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P2", "nenhum").await;
    a.produto("P3", "nenhum").await;
    a.ajuste(p, "3", "1").await;
    sqlx::query(
        "INSERT INTO produto_minimo (empresa_id, filial_id, produto_id, quantidade) \
         VALUES ($1, $2, $3, 10)",
    )
    .bind(a.empresa)
    .bind(a.filial)
    .bind(p)
    .execute(&pool)
    .await
    .unwrap();
    let v = a.ok("/relatorios/abaixo_minimo").await;
    assert_eq!(
        codigos(&v),
        [
            "codigo",
            "descricao",
            "unidade",
            "quantidade",
            "minimo",
            "falta"
        ]
    );
    assert_eq!(linhas(&v), [["P2", "Produto P2", "UN", "3", "10", "7"]]);
}

#[sqlx::test(migrations = "./migrations")]
async fn vencendo(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P3", "lote").await;
    let perto = a.hoje + Days::new(10);
    let longe = a.hoje + Days::new(100);
    for (cod, val) in [("L1", perto), ("L2", longe)] {
        a.ajuste_em(
            a.filial,
            json!({"produto_id": p, "quantidade": "5", "custo_unitario": "1",
                   "lote": {"codigo": cod, "validade": val}, "justificativa": "inventario"}),
        )
        .await;
    }
    let v = a.ok("/relatorios/vencendo").await;
    assert_eq!(
        codigos(&v),
        ["codigo", "descricao", "lote", "validade", "quantidade"]
    );
    assert_eq!(
        linhas(&v),
        [["P3", "Produto P3", "L1", br(perto).as_str(), "5"]]
    );
    let v = a.ok("/relatorios/vencendo?dias=365").await;
    assert_eq!(v["total_linhas"], 2);
    for dias in ["0", "366"] {
        let (s, v) = a
            .relatorio(&format!("/relatorios/vencendo?dias={dias}"))
            .await;
        assert_eq!((s, v["campo"].as_str()), (INVALIDO, Some("dias")));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn historico_produto(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    a.ajuste(p, "2", "1234.5").await;
    let v = a
        .ok(&format!("/relatorios/historico_produto?produto_id={p}"))
        .await;
    assert_eq!(
        codigos(&v),
        [
            "data_hora",
            "filial",
            "tipo",
            "lote",
            "series",
            "quantidade",
            "custo_unitario",
            "valor",
            "usuario"
        ]
    );
    let l = &linhas(&v)[0];
    assert_eq!(
        l[1..],
        [
            "Matriz", "Ajuste", "", "", "2", "1.234,50", "2.469,00", "a@x.com"
        ]
    );
    assert_eq!(v["filtros"][0]["valor"], "P1 — Produto P1");
    let (s, v) = a.relatorio("/relatorios/historico_produto").await;
    assert_eq!((s, v["campo"].as_str()), (INVALIDO, Some("produto_id")));
    let (s, _) = a
        .relatorio(&format!(
            "/relatorios/historico_produto?produto_id={}",
            Uuid::nil()
        ))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn ranking_fornecedores(pool: PgPool) {
    let a = ambiente(&pool).await;
    for (doc, nome, n) in [("45723174000110", "Ruim", 1), ("11444777000161", "Bom", 5)] {
        let f = comum::fornecedor_ativo(&a.app, &a.token, nome, doc).await;
        a.req_em(
            a.filial,
            Method::POST,
            &format!("/parceiros/{f}/avaliacoes"),
            Some(json!({"preco": n, "atendimento": n, "documentacao": n})),
        )
        .await;
    }
    let v = a.ok("/relatorios/ranking_fornecedores").await;
    assert_eq!(
        codigos(&v),
        [
            "posicao",
            "fornecedor",
            "situacao",
            "nota_automatica",
            "nota_manual",
            "nota",
            "classe",
            "conferencias",
            "avaliacoes"
        ]
    );
    assert_eq!(
        linhas(&v),
        [
            ["1", "Bom", "Ativo", "", "100,00", "100,00", "A", "0", "1"],
            ["2", "Ruim", "Ativo", "", "0,00", "0,00", "C", "0", "1"]
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn auditoria(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    a.ajuste(p, "1", "1").await;
    let uri = format!(
        "/relatorios/auditoria?de={0}&ate={0}&entidade=movimentacao&usuario_id={1}",
        a.hoje, a.usuario
    );
    let v = a.ok(&uri).await;
    assert_eq!(
        codigos(&v),
        [
            "data_hora",
            "usuario",
            "acao",
            "entidade",
            "entidade_id",
            "ip"
        ]
    );
    let l = linhas(&v);
    assert_eq!(l.len(), 1);
    assert!(l[0][0].starts_with(&br(a.hoje)), "{l:?}");
    assert_eq!(l[0][1..4], ["a@x.com", "ajustar", "movimentacao"]);
    assert!(
        v["filtros"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["valor"] == "a@x.com")
    );
    // A previa nao e auditada.
    assert_eq!(comum::auditados(&pool, "exportar", None).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn auditoria_exige_global(pool: PgPool) {
    let a = ambiente(&pool).await;
    let t = a
        .outro(
            "f@x.com",
            &["auditoria.ver", "relatorio.ver"],
            Some(a.filial),
        )
        .await;
    let uri = format!("/relatorios/auditoria?de={0}&ate={0}", a.hoje);
    let (s, v) = chamar(&a.app, Method::GET, &uri, Some(&t), Some(a.filial), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["codigo"], "PERMISSAO_NEGADA");
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_relatorio_ver_403(pool: PgPool) {
    let a = ambiente(&pool).await;
    let t = a
        .outro("p@x.com", &["produto.ver", "fornecedor.ver"], None)
        .await;
    for uri in [
        "/relatorios/posicao_estoque",
        "/relatorios/abaixo_minimo",
        "/relatorios/ranking_fornecedores",
    ] {
        let (s, v) = chamar(&a.app, Method::GET, uri, Some(&t), Some(a.filial), None).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{uri}: {v}");
    }
    // So relatorio.ver: falta a permissao do dado.
    let t = a.outro("q@x.com", &["relatorio.ver"], None).await;
    let (s, _) = chamar(
        &a.app,
        Method::GET,
        "/relatorios/ranking_fornecedores",
        Some(&t),
        Some(a.filial),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Tipo desconhecido.
    let (s, _) = a.relatorio("/relatorios/nada").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn periodo_obrigatorio_e_maximo(pool: PgPool) {
    let a = ambiente(&pool).await;
    for tipo in ["movimentacoes", "auditoria"] {
        for (q, campo) in [
            (String::new(), "de"),
            ("?de=2026-01-01".to_owned(), "ate"),
            ("?de=2026-02-01&ate=2026-01-31".to_owned(), "ate"),
            ("?de=2025-01-01&ate=2026-01-02".to_owned(), "de"),
        ] {
            let (s, v) = a.relatorio(&format!("/relatorios/{tipo}{q}")).await;
            assert_eq!(
                (s, v["campo"].as_str()),
                (INVALIDO, Some(campo)),
                "{tipo}{q}"
            );
            assert_eq!(v["codigo"], "DADOS_INVALIDOS");
        }
        // 366 dias cabem.
        a.ok(&format!("/relatorios/{tipo}?de=2025-01-01&ate=2026-01-01"))
            .await;
    }
}

/// Insere `n` ajustes de +1 do produto na Matriz, direto no banco.
async fn ajustes_em_massa(a: &Amb, p: Uuid, n: i32) {
    let mut tx = a.pool.begin().await.unwrap();
    sqlx::query(
        "SELECT set_config('app.empresa_id', $1, true), set_config('app.usuario_id', $2, true)",
    )
    .bind(a.empresa.to_string())
    .bind(a.usuario.to_string())
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO movimentacao (empresa_id, filial_id, produto_id, tipo, quantidade, \
                                   custo_unitario, valor, usuario_id) \
         SELECT $1, $2, $3, 'ajuste', 1, 1, 1, $4 FROM generate_series(1, $5)",
    )
    .bind(a.empresa)
    .bind(a.filial)
    .bind(p)
    .bind(a.usuario)
    .bind(n)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn grande_demais(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    let uri = format!("/relatorios/movimentacoes?de={0}&ate={0}", a.hoje);
    // No teto: previa com 200 linhas e o total real.
    ajustes_em_massa(&a, p, 10_000).await;
    let v = a.ok(&uri).await;
    assert_eq!(v["total_linhas"], 10_000);
    assert_eq!(v["linhas"].as_array().unwrap().len(), 200);
    // Uma a mais: recusa.
    ajustes_em_massa(&a, p, 1).await;
    let (s, v) = a.relatorio(&uri).await;
    assert_eq!(s, INVALIDO, "{v}");
    assert_eq!(v["codigo"], "RELATORIO_GRANDE_DEMAIS");
    assert_eq!(v["campo"], "de");
    // Sem periodo: campo nulo.
    let (s, v) = a
        .relatorio(&format!("/relatorios/historico_produto?produto_id={p}"))
        .await;
    assert_eq!(s, INVALIDO, "{v}");
    assert_eq!(v["codigo"], "RELATORIO_GRANDE_DEMAIS");
    assert_eq!(v["campo"], Value::Null);
}

#[sqlx::test(migrations = "./migrations")]
async fn isolamento_empresas(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    a.ajuste(p, "1", "1").await;
    // Outra empresa com estoque, fornecedor e trilha propria.
    let (e2, f2) = criar_empresa_teste(&pool, "45723174000110").await;
    criar_usuario_teste(
        &pool,
        e2,
        "b@y.com",
        SENHA,
        &[
            "produto.ver",
            "estoque.ajustar",
            "relatorio.ver",
            "fornecedor.editar",
        ],
        None,
    )
    .await;
    let t2 = comum::login_em(&a.app, "45723174000110", "b@y.com", SENHA).await;
    let p2: Uuid = sqlx::query_scalar(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, 'X9', 'Alheio', 'UN', 'nenhum') RETURNING id",
    )
    .bind(e2)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (s, v) = chamar(
        &a.app,
        Method::POST,
        "/estoque/ajustes",
        Some(&t2),
        Some(f2),
        Some(
            json!({"produto_id": p2, "quantidade": "5", "custo_unitario": "1",
                    "justificativa": "x"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    comum::fornecedor_ativo(&a.app, &t2, "Alheio", "11444777000161").await;

    let tudo = |v: &Value| v["linhas"].to_string();
    let v = a.ok("/relatorios/posicao_estoque?todas=true").await;
    assert_eq!(linhas(&v).len(), 1);
    assert!(!tudo(&v).contains("X9"));
    let d = a.hoje;
    let v = a
        .ok(&format!("/relatorios/movimentacoes?de={d}&ate={d}"))
        .await;
    assert_eq!(v["total_linhas"], 1);
    let v = a.ok(&format!("/relatorios/auditoria?de={d}&ate={d}")).await;
    assert!(!tudo(&v).contains("b@y.com"), "{v}");
    let v = a.ok("/relatorios/ranking_fornecedores").await;
    assert_eq!(v["total_linhas"], 0);
    // Produto de outra empresa parece inexistente.
    let (s, _) = a
        .relatorio(&format!("/relatorios/historico_produto?produto_id={p2}"))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn horario_do_brasil(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "SELECT set_config('app.empresa_id', $1, true), set_config('app.usuario_id', $2, true)",
    )
    .bind(a.empresa.to_string())
    .bind(a.usuario.to_string())
    .execute(&mut *tx)
    .await
    .unwrap();
    // 01:00 UTC do dia 2 = 22:00 do dia 1 em Brasilia.
    sqlx::query(
        "INSERT INTO movimentacao (empresa_id, filial_id, produto_id, tipo, quantidade, \
                                   custo_unitario, valor, usuario_id, criado_em) \
         VALUES ($1, $2, $3, 'ajuste', 1, 1, 1, $4, '2026-01-02 01:00Z')",
    )
    .bind(a.empresa)
    .bind(a.filial)
    .bind(p)
    .bind(a.usuario)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let v = a
        .ok("/relatorios/movimentacoes?de=2026-01-01&ate=2026-01-01")
        .await;
    assert_eq!(v["total_linhas"], 1, "{v}");
    assert_eq!(linhas(&v)[0][0], "01/01/2026 22:00:00");
    let v = a
        .ok("/relatorios/movimentacoes?de=2026-01-02&ate=2026-01-02")
        .await;
    assert_eq!(v["total_linhas"], 0, "{v}");
}

#[sqlx::test(migrations = "./migrations")]
async fn historico_so_filiais_permitidas(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "nenhum").await;
    a.ajuste(p, "2", "1").await;
    a.ajuste_em(
        a.filial_b,
        json!({"produto_id": p, "quantidade": "3", "custo_unitario": "1",
               "justificativa": "inventario"}),
    )
    .await;
    let v = a
        .ok(&format!("/relatorios/historico_produto?produto_id={p}"))
        .await;
    assert_eq!(v["total_linhas"], 2);
    let t = a
        .outro("h@x.com", &["produto.ver", "relatorio.ver"], Some(a.filial))
        .await;
    let (s, v) = chamar(
        &a.app,
        Method::GET,
        &format!("/relatorios/historico_produto?produto_id={p}"),
        Some(&t),
        Some(a.filial),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let filiais: Vec<String> = linhas(&v).into_iter().map(|l| l[1].clone()).collect();
    assert_eq!(filiais, ["Matriz"]);
}
