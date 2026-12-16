//! `GET /relatorios/{tipo}?formato=csv|pdf`: arquivo para download, auditado (`exportar`).
mod comum;

use std::time::Instant;

use api::{app, estado::Estado};
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use chrono::NaiveDate;
use comum::{auditados, chamar, criar_empresa_teste, criar_usuario_teste, login};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const SENHA: &str = "senha-forte-123";

struct Amb {
    pool: PgPool,
    app: Router,
    token: String,
    empresa: Uuid,
    filial: Uuid,
    usuario: Uuid,
    hoje: NaiveDate,
}

async fn ambiente(pool: &PgPool) -> Amb {
    let (empresa, filial) = criar_empresa_teste(pool, "11222333000181").await;
    let usuario = criar_usuario_teste(
        pool,
        empresa,
        "a@x.com",
        SENHA,
        &["produto.ver", "estoque.ajustar", "relatorio.ver"],
        None,
    )
    .await;
    let app = app(Estado::novo(pool.clone()));
    let token = login(&app, "a@x.com", SENHA).await;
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
        usuario,
        hoje,
    }
}

impl Amb {
    async fn produto(&self, codigo: &str, descricao: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
             VALUES ($1, $2, $3, 'UN', 'nenhum') RETURNING id",
        )
        .bind(self.empresa)
        .bind(codigo)
        .bind(descricao)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn ajuste(&self, p: Uuid, q: &str) {
        let (s, v) = chamar(
            &self.app,
            Method::POST,
            "/estoque/ajustes",
            Some(&self.token),
            Some(self.filial),
            Some(
                json!({"produto_id": p, "quantidade": q, "custo_unitario": "2",
                        "justificativa": "inventario"}),
            ),
        )
        .await;
        assert!(s.is_success(), "{s} {v}");
    }

    /// `n` movimentacoes de ajuste hoje, por SQL direto.
    async fn movimentacoes(&self, p: Uuid, n: i32) {
        let mut tx = self.pool.begin().await.unwrap();
        sqlx::query(
            "SELECT set_config('app.empresa_id', $1, true), set_config('app.usuario_id', $2, true)",
        )
        .bind(self.empresa.to_string())
        .bind(self.usuario.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO movimentacao (empresa_id, filial_id, produto_id, tipo, quantidade, \
                                       custo_unitario, valor, usuario_id) \
             SELECT $1, $2, $3, 'ajuste', 1, 1, 1, $4 FROM generate_series(1, $5)",
        )
        .bind(self.empresa)
        .bind(self.filial)
        .bind(p)
        .bind(self.usuario)
        .bind(n)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn baixar(&self, token: &str, uri: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        let req = Request::builder()
            .uri(uri)
            .header("authorization", format!("Bearer {token}"))
            .header("x-filial-id", self.filial.to_string())
            .body(Body::empty())
            .unwrap();
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, headers, bytes.to_vec())
    }

    async fn ok(&self, uri: &str) -> (HeaderMap, Vec<u8>) {
        let (s, h, b) = self.baixar(&self.token, uri).await;
        assert_eq!(s, StatusCode::OK, "{uri}: {}", String::from_utf8_lossy(&b));
        (h, b)
    }

    async fn exportacoes(&self) -> Vec<(String, Value)> {
        sqlx::query_as(
            "SELECT entidade_id, depois FROM auditoria \
             WHERE acao = 'exportar' AND entidade = 'relatorio' ORDER BY criado_em",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
}

fn contem(b: &[u8], agulha: &[u8]) -> bool {
    b.windows(agulha.len()).any(|w| w == agulha)
}

/// Estrutura minima de PDF: cabecalho, `%%EOF` e cada entrada do xref aponta para `N 0 obj`.
fn pdf_valido(b: &[u8]) {
    assert!(b.starts_with(b"%PDF-"));
    assert!(b.trim_ascii_end().ends_with(b"%%EOF"));
    let texto = String::from_utf8_lossy(b);
    let inicio: usize = texto
        .rsplit("startxref")
        .next()
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(b[inicio..].starts_with(b"xref\n"));
    let linhas: Vec<&[u8]> = b[inicio..].split(|&c| c == b'\n').collect();
    let total: usize = String::from_utf8_lossy(linhas[1])
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    for (n, l) in linhas[3..2 + total].iter().enumerate() {
        let pos: usize = String::from_utf8_lossy(&l[..10]).parse().unwrap();
        let obj = format!("{} 0 obj", n + 1);
        assert!(b[pos..].starts_with(obj.as_bytes()), "objeto {}", n + 1);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn exporta_csv_auditado(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "=HYPERLINK(\"x\")").await;
    a.ajuste(p, "3").await;
    let (h, b) = a.ok("/relatorios/posicao_estoque?formato=csv").await;
    assert_eq!(h[header::CONTENT_TYPE], "text/csv; charset=utf-8");
    assert!(b.starts_with(b"\xEF\xBB\xBF"));
    assert!(contem(&b, b"'=HYPERLINK"));
    let e = a.exportacoes().await;
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].0, "posicao_estoque");
    assert_eq!(
        e[0].1,
        json!({"formato": "csv", "filtros": [{"rotulo": "Filial", "valor": "Matriz"}], "linhas": 1})
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn exporta_pdf_auditado(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "Parafuso").await;
    a.ajuste(p, "3").await;
    let (h, b) = a.ok("/relatorios/posicao_estoque?formato=pdf").await;
    assert_eq!(h[header::CONTENT_TYPE], "application/pdf");
    pdf_valido(&b);
    assert!(contem(&b, b"(Fantasia)"));
    assert!(contem(&b, b"(Parafuso)"));
    assert!(contem(&b, b" por a@x.com)"));
    // "Gerado em" vem do banco no fuso de Sao Paulo.
    let gerado = format!("(Gerado em {} ", a.hoje.format("%d/%m/%Y"));
    assert!(contem(&b, gerado.as_bytes()));
    assert!(contem(&b, b"(P\xE1gina 1 de 1)"));
    let e = a.exportacoes().await;
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].1["formato"], "pdf");
    assert_eq!(e[0].1["linhas"], 1);
    // A previa JSON nao e auditada.
    a.ok("/relatorios/posicao_estoque").await;
    assert_eq!(auditados(&pool, "exportar", Some("relatorio")).await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn pdf_varias_paginas(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "Parafuso").await;
    a.movimentacoes(p, 300).await;
    let (_, b) = a
        .ok(&format!(
            "/relatorios/movimentacoes?de={0}&ate={0}&formato=pdf",
            a.hoje
        ))
        .await;
    pdf_valido(&b);
    let texto = String::from_utf8_lossy(&b);
    let n: usize = texto
        .split("gina 1 de ")
        .nth(1)
        .unwrap()
        .split(')')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(n > 1, "{n} paginas");
    assert!(texto.contains(&format!("gina {n} de {n})")));
    assert!(texto.contains(&format!("/Count {n}")));
}

#[sqlx::test(migrations = "./migrations")]
async fn pdf_caracteres_fora_latin1(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "Maçã (€ 5) \\ 😀").await;
    a.ajuste(p, "1").await;
    let (_, b) = a.ok("/relatorios/posicao_estoque?formato=pdf").await;
    pdf_valido(&b);
    // WinAnsi: c-cedilha E7, a-til E3, euro 80; emoji sem glifo vira `?`; `( ) \` escapados.
    assert!(contem(&b, b"(Ma\xE7\xE3 \\(\x80 5\\) \\\\ ?)"));
}

#[sqlx::test(migrations = "./migrations")]
async fn exportar_sem_permissao_sem_auditoria(pool: PgPool) {
    let a = ambiente(&pool).await;
    criar_usuario_teste(&pool, a.empresa, "b@x.com", SENHA, &["relatorio.ver"], None).await;
    let t = login(&a.app, "b@x.com", SENHA).await;
    for formato in ["csv", "pdf"] {
        let uri = format!("/relatorios/posicao_estoque?formato={formato}");
        let (s, _, _) = a.baixar(&t, &uri).await;
        assert_eq!(s, StatusCode::FORBIDDEN);
    }
    // Periodo invalido tambem nao audita.
    let (s, _, _) = a
        .baixar(&a.token, "/relatorios/movimentacoes?formato=csv")
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(auditados(&pool, "exportar", None).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn cabecalhos_download(pool: PgPool) {
    let a = ambiente(&pool).await;
    for (formato, tipo) in [
        ("csv", "text/csv; charset=utf-8"),
        ("pdf", "application/pdf"),
    ] {
        let (h, _) = a
            .ok(&format!("/relatorios/abaixo_minimo?formato={formato}"))
            .await;
        assert_eq!(h[header::CONTENT_TYPE], tipo);
        let nome = format!("abaixo_minimo-{}.{formato}", a.hoje.format("%Y-%m-%d"));
        assert_eq!(
            h[header::CONTENT_DISPOSITION],
            format!("attachment; filename=\"{nome}\"; filename*=UTF-8''{nome}").as_str()
        );
        assert_eq!(h[header::CACHE_CONTROL], "no-store");
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    }
}

/// 10 000 linhas (o teto) em PDF bem dentro do prazo global de 30 s.
#[sqlx::test(migrations = "./migrations")]
async fn pdf_dez_mil_linhas(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.produto("P1", "Parafuso").await;
    a.movimentacoes(p, 10_000).await;
    let inicio = Instant::now();
    let (_, b) = a
        .ok(&format!(
            "/relatorios/movimentacoes?de={0}&ate={0}&formato=pdf",
            a.hoje
        ))
        .await;
    let gasto = inicio.elapsed();
    println!("PDF de 10 000 linhas: {gasto:?}, {} bytes", b.len());
    pdf_valido(&b);
    assert!(gasto.as_secs() < 10, "{gasto:?}");
}
