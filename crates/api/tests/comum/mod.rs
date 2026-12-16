#![allow(dead_code)] // cada binario de teste usa um subconjunto

use sqlx::PgPool;
use uuid::Uuid;

/// Linhas de auditoria com a acao dada (e a entidade, se informada).
pub async fn auditados(pool: &PgPool, acao: &str, entidade: Option<&str>) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM auditoria WHERE acao = $1 AND ($2::text IS NULL OR entidade = $2)",
    )
    .bind(acao)
    .bind(entidade)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Insere empresa e filial matriz como superusuario (fora do RLS).
pub async fn criar_empresa_teste(pool: &PgPool, cnpj: &str) -> (Uuid, Uuid) {
    let empresa: Uuid = sqlx::query_scalar(
        "INSERT INTO empresa (razao_social, nome_fantasia, cnpj, regime_tributario) \
         VALUES ('Razao', 'Fantasia', $1, 'simples') RETURNING id",
    )
    .bind(cnpj)
    .fetch_one(pool)
    .await
    .unwrap();
    let filial: Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj, matriz) VALUES ($1, 'Matriz', $2, true) RETURNING id",
    )
    .bind(empresa)
    .bind(cnpj)
    .fetch_one(pool)
    .await
    .unwrap();
    (empresa, filial)
}

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

/// Chama a API em memoria; corpo vazio vira `Value::Null`.
pub async fn chamar(
    app: &Router,
    metodo: Method,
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
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, json)
}

/// CPF valido e unico no processo (DVs calculados).
pub fn cpf_unico() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let base = 100_000_000 + SEQ.fetch_add(1, Ordering::Relaxed);
    let mut d: Vec<u32> = base
        .to_string()
        .chars()
        .map(|c| c.to_digit(10).unwrap())
        .collect();
    for _ in 0..2 {
        let soma: u32 = d.iter().rev().zip(2..).map(|(x, peso)| x * peso).sum();
        let resto = soma * 10 % 11;
        d.push(if resto == 10 { 0 } else { resto });
    }
    d.iter().map(ToString::to_string).collect()
}

/// Cria colaborador, usuario, perfil com as permissoes e atribuicao (como superusuario).
pub async fn criar_usuario_teste(
    pool: &PgPool,
    empresa_id: Uuid,
    email: &str,
    senha: &str,
    permissoes: &[&str],
    filial: Option<Uuid>,
) -> Uuid {
    let cpf = cpf_unico();
    dominio::documentos::Cpf::parse(&cpf).unwrap();
    let colaborador: Uuid = sqlx::query_scalar(
        "INSERT INTO colaborador (empresa_id, nome, cpf) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(empresa_id)
    .bind(format!("Colaborador {email}"))
    .bind(&cpf)
    .fetch_one(pool)
    .await
    .unwrap();
    let usuario: Uuid = sqlx::query_scalar(
        "INSERT INTO usuario (empresa_id, colaborador_id, email, senha_hash) \
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(empresa_id)
    .bind(colaborador)
    .bind(email)
    .bind(api::auth::senha::gerar_hash(senha))
    .fetch_one(pool)
    .await
    .unwrap();
    adicionar_atribuicao(pool, empresa_id, usuario, permissoes, filial).await;
    usuario
}

/// Cria perfil com as permissoes e atribui ao usuario (filial None = global).
pub async fn adicionar_atribuicao(
    pool: &PgPool,
    empresa_id: Uuid,
    usuario_id: Uuid,
    permissoes: &[&str],
    filial: Option<Uuid>,
) {
    let perfil: Uuid =
        sqlx::query_scalar("INSERT INTO perfil (empresa_id, nome) VALUES ($1, 'Perfil ' || gen_random_uuid()) RETURNING id")
            .bind(empresa_id)
            .fetch_one(pool)
            .await
            .unwrap();
    for p in permissoes {
        sqlx::query(
            "INSERT INTO perfil_permissao (perfil_id, empresa_id, permissao) VALUES ($1, $2, $3)",
        )
        .bind(perfil)
        .bind(empresa_id)
        .bind(p)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO atribuicao (empresa_id, usuario_id, filial_id, perfil_id) VALUES ($1, $2, $3, $4)",
    )
    .bind(empresa_id)
    .bind(usuario_id)
    .bind(filial)
    .bind(perfil)
    .execute(pool)
    .await
    .unwrap();
}

/// CNPJ da empresa principal dos testes (`criar_empresa_teste`).
pub const CNPJ_TESTE: &str = "11222333000181";

/// Faz login na empresa `CNPJ_TESTE` e devolve o token (falha o teste se nao for 200).
pub async fn login(app: &Router, email: &str, senha: &str) -> String {
    login_em(app, CNPJ_TESTE, email, senha).await
}

/// Como `login`, na empresa do CNPJ dado.
pub async fn login_em(app: &Router, cnpj: &str, email: &str, senha: &str) -> String {
    let (s, v) = chamar(
        app,
        Method::POST,
        "/auth/login",
        None,
        None,
        Some(serde_json::json!({ "cnpj": cnpj, "email": email, "senha": senha })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["token"].as_str().unwrap().to_string()
}

/// Cria fornecedor (nasce `em_homologacao`) e homologa; o token precisa de
/// `fornecedor.editar` global.
pub async fn fornecedor_ativo(app: &Router, token: &str, nome: &str, documento: &str) -> Uuid {
    let (s, v) = chamar(
        app,
        Method::POST,
        "/parceiros",
        Some(token),
        None,
        Some(
            serde_json::json!({"documento": documento, "nome": nome, "fornecedor": true,
            "cliente": false, "endereco": {}, "contatos": {}, "ativo": true}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let id: Uuid = v["id"].as_str().unwrap().parse().unwrap();
    let (s, v) = chamar(
        app,
        Method::POST,
        &format!("/parceiros/{id}/situacao"),
        Some(token),
        None,
        Some(serde_json::json!({"situacao": "ativo"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    id
}

/// Conferencia padrao das notas de entrada dos testes (emissao 2026-12-01): recebida na
/// emissao, conforme e sem avaria; `null` para os demais tipos.
pub fn conferencia(tipo: &str) -> Value {
    if tipo == "entrada" {
        serde_json::json!({"data_recebida": "2026-12-01", "quantidade_conforme": true,
                           "sem_avaria": true})
    } else {
        Value::Null
    }
}
