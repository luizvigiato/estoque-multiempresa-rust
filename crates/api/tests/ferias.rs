//! Ferias: registro, cancelamento com motivo, sobreposicao barrada pelo banco (inclusive em
//! requisicoes simultaneas) e visibilidade por lotacao.
mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use comum::{auditados, chamar, cpf_unico, criar_empresa_teste, criar_usuario_teste, login};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-forte-123";

struct Amb {
    pool: PgPool,
    app: Router,
    f1: Uuid,
    f2: Uuid,
    /// Global com `rh.ver` e `rh.editar`.
    admin: String,
    /// `rh.ver` + `rh.editar` so na F1.
    rh1: String,
    /// `rh.ver` global.
    leitor: String,
}

async fn ambiente(pool: &PgPool) -> Amb {
    let (empresa, f1) = criar_empresa_teste(pool, "11222333000181").await;
    let f2: Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, 'Loja 2', '11444777000161') RETURNING id",
    )
    .bind(empresa)
    .fetch_one(pool)
    .await
    .unwrap();
    let rh = &["rh.ver", "rh.editar"];
    criar_usuario_teste(pool, empresa, "admin@x.com", SENHA, rh, None).await;
    criar_usuario_teste(pool, empresa, "rh1@x.com", SENHA, rh, Some(f1)).await;
    criar_usuario_teste(pool, empresa, "leitor@x.com", SENHA, &["rh.ver"], None).await;
    let app = app(Estado::novo(pool.clone()));
    Amb {
        admin: login(&app, "admin@x.com", SENHA).await,
        rh1: login(&app, "rh1@x.com", SENHA).await,
        leitor: login(&app, "leitor@x.com", SENHA).await,
        pool: pool.clone(),
        app,
        f1,
        f2,
    }
}

fn periodo(tipo: &str, inicio: &str, fim: &str) -> Value {
    json!({"tipo": tipo, "inicio": inicio, "fim": fim, "observacao": " 1o periodo "})
}

impl Amb {
    async fn chamar(
        &self,
        m: Method,
        uri: &str,
        t: &str,
        corpo: Option<Value>,
    ) -> (StatusCode, Value) {
        chamar(&self.app, m, uri, Some(t), None, corpo).await
    }

    async fn colaborador(&self, filial: Uuid) -> Uuid {
        let (s, v) = self
            .chamar(
                Method::POST,
                "/colaboradores",
                &self.admin,
                Some(
                    json!({"nome": "Ana", "cpf": cpf_unico(), "cargo": "Estoquista",
                            "tipo_contrato": "clt", "admissao": "2026-01-10",
                            "filial_id": filial}),
                ),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        v["id"].as_str().unwrap().parse().unwrap()
    }

    async fn registrar(&self, c: Uuid, corpo: Value) -> (StatusCode, Value) {
        self.chamar(
            Method::POST,
            &format!("/colaboradores/{c}/ferias"),
            &self.admin,
            Some(corpo),
        )
        .await
    }

    async fn cancelar(&self, f: &str, motivo: &str) -> (StatusCode, Value) {
        self.chamar(
            Method::POST,
            &format!("/ferias/{f}/cancelar"),
            &self.admin,
            Some(json!({"motivo": motivo})),
        )
        .await
    }

    async fn ultima(&self, acao: &str) -> (Option<Value>, Option<Value>) {
        sqlx::query_as(
            "SELECT antes, depois FROM auditoria WHERE acao = $1 AND entidade = 'ferias' \
             ORDER BY id DESC LIMIT 1",
        )
        .bind(acao)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

#[sqlx::test]
async fn registra_e_cancela_ferias(pool: PgPool) {
    let a = ambiente(&pool).await;
    let c = a.colaborador(a.f1).await;
    let (s, v) = a
        .registrar(c, periodo("integral", "2027-01-04", "2027-01-23"))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["dias"], 20);
    assert_eq!(v["tipo"], "integral");
    assert_eq!(v["observacao"], "1o periodo");
    assert_eq!(v["registrado_por_email"], "admin@x.com");
    assert!(v["cancelada_em"].is_null(), "{v}");
    let id = v["id"].as_str().unwrap().to_owned();
    assert_eq!(auditados(&pool, "criar", Some("ferias")).await, 1);
    let (antes, depois) = a.ultima("criar").await;
    assert!(antes.is_none());
    let depois = depois.unwrap();
    assert_eq!(depois["id"], id.as_str());
    assert_eq!(depois["dias"], 20);
    assert_eq!(depois["colaborador_id"], c.to_string());

    // `rh.ver` sozinho le; a lista traz o periodo.
    let (s, l) = a
        .chamar(
            Method::GET,
            &format!("/colaboradores/{c}/ferias"),
            &a.leitor,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{l}");
    assert_eq!(l.as_array().unwrap().len(), 1);
    assert_eq!(l[0]["id"], id.as_str());
    // ... mas nao cancela.
    let (s, _) = a
        .chamar(
            Method::POST,
            &format!("/ferias/{id}/cancelar"),
            &a.leitor,
            Some(json!({"motivo": "x"})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    for motivo in ["   ".to_owned(), "x".repeat(501)] {
        let (s, v) = a.cancelar(&id, &motivo).await;
        assert_eq!(
            (s, v["campo"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("motivo"))
        );
    }
    let (s, v) = a.cancelar(&id, "  lancado errado ").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["cancelada_em"].is_string(), "{v}");
    assert_eq!(v["motivo_cancelamento"], "lancado errado");
    assert_eq!(auditados(&pool, "cancelar", Some("ferias")).await, 1);
    let (antes, depois) = a.ultima("cancelar").await;
    assert!(antes.unwrap()["cancelada_em"].is_null());
    assert_eq!(depois.unwrap()["motivo_cancelamento"], "lancado errado");

    // Cancelamento e definitivo: de novo -> 409, sem nova auditoria.
    let (s, v) = a.cancelar(&id, "outra vez").await;
    assert_eq!(
        (s, v["codigo"].as_str()),
        (StatusCode::CONFLICT, Some("CONFLITO"))
    );
    assert_eq!(auditados(&pool, "cancelar", Some("ferias")).await, 1);
    let (s, _) = a.cancelar(&Uuid::nil().to_string(), "x").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn ferias_sobrepostas_conflito(pool: PgPool) {
    let a = ambiente(&pool).await;
    let c = a.colaborador(a.f1).await;
    let (s, v) = a
        .registrar(c, periodo("fracionada", "2027-01-04", "2027-01-13"))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (s, v) = a
        .registrar(c, periodo("abono_pecuniario", "2027-01-13", "2027-01-15"))
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("inicio"))
    );
    assert_eq!(auditados(&pool, "criar", Some("ferias")).await, 1);
    // Validacao do dominio: fim antes do inicio, abono acima de 10 dias.
    for p in [
        periodo("integral", "2027-02-10", "2027-02-01"),
        periodo("abono_pecuniario", "2027-02-01", "2027-02-11"),
    ] {
        let (s, v) = a.registrar(c, p).await;
        assert_eq!(
            (s, v["campo"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("fim"))
        );
    }
    // Colado (sem sobrepor) passa.
    let (s, v) = a
        .registrar(c, periodo("fracionada", "2027-01-14", "2027-01-20"))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}

#[sqlx::test]
async fn ferias_simultaneas(pool: PgPool) {
    let a = ambiente(&pool).await;
    let c = a.colaborador(a.f1).await;
    let (r1, r2) = tokio::join!(
        a.registrar(c, periodo("integral", "2027-03-01", "2027-03-20")),
        a.registrar(c, periodo("integral", "2027-03-10", "2027-03-29")),
    );
    let mut status = [r1.0, r2.0];
    status.sort();
    assert_eq!(
        status,
        [StatusCode::CREATED, StatusCode::CONFLICT],
        "{r1:?} {r2:?}"
    );
    let conflito = if r1.0 == StatusCode::CONFLICT {
        r1.1
    } else {
        r2.1
    };
    assert_eq!(conflito["campo"], "inicio");
    assert_eq!(auditados(&pool, "criar", Some("ferias")).await, 1);
}

#[sqlx::test]
async fn cancelada_libera_periodo(pool: PgPool) {
    let a = ambiente(&pool).await;
    let c = a.colaborador(a.f1).await;
    let (_, v) = a
        .registrar(c, periodo("integral", "2027-01-04", "2027-01-23"))
        .await;
    let (s, _) = a.cancelar(v["id"].as_str().unwrap(), "errado").await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = a
        .registrar(c, periodo("integral", "2027-01-04", "2027-01-23"))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (_, l) = a
        .chamar(
            Method::GET,
            &format!("/colaboradores/{c}/ferias"),
            &a.admin,
            None,
        )
        .await;
    assert_eq!(l.as_array().unwrap().len(), 2, "{l}");
}

#[sqlx::test]
async fn desligado_nao_recebe_ferias(pool: PgPool) {
    let a = ambiente(&pool).await;
    let c = a.colaborador(a.f1).await;
    let (s, v) = a
        .chamar(
            Method::POST,
            &format!("/colaboradores/{c}/situacao"),
            &a.admin,
            Some(json!({"situacao": "desligado", "data_desligamento": "2026-12-01"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = a
        .registrar(c, periodo("integral", "2027-01-04", "2027-01-23"))
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("colaborador_id"))
    );
    assert_eq!(auditados(&pool, "criar", Some("ferias")).await, 0);
}

#[sqlx::test]
async fn ferias_de_outra_filial_404(pool: PgPool) {
    let a = ambiente(&pool).await;
    let c2 = a.colaborador(a.f2).await;
    let (_, v) = a
        .registrar(c2, periodo("integral", "2027-01-04", "2027-01-23"))
        .await;
    let f = v["id"].as_str().unwrap().to_owned();
    let tentativas = [
        (Method::GET, format!("/colaboradores/{c2}/ferias"), None),
        (
            Method::POST,
            format!("/colaboradores/{c2}/ferias"),
            Some(periodo("integral", "2027-05-04", "2027-05-23")),
        ),
        (
            Method::POST,
            format!("/ferias/{f}/cancelar"),
            Some(json!({"motivo": "x"})),
        ),
    ];
    for (m, uri, corpo) in tentativas {
        let (s, v) = a.chamar(m, &uri, &a.rh1, corpo).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{uri} {v}");
    }
    // Na propria filial, rh1 registra.
    let c1 = a.colaborador(a.f1).await;
    let (s, v) = a
        .chamar(
            Method::POST,
            &format!("/colaboradores/{c1}/ferias"),
            &a.rh1,
            Some(periodo("integral", "2027-01-04", "2027-01-23")),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}

#[sqlx::test]
async fn data_fora_do_alcance_do_banco_422(pool: PgPool) {
    let a = ambiente(&pool).await;
    let c = a.colaborador(a.f1).await;
    // chrono aceita o ano -5000 (passa do JSON e do dominio); o `date` do Postgres comeca
    // em 4713 a.C. e recusa com 22008.
    let p = periodo("integral", "-5000-01-01", "-5000-01-05");
    let e: dominio::rh::FeriasEntrada = serde_json::from_value(p.clone()).unwrap();
    assert_eq!(e.validar(), Ok(5));
    let (s, v) = a.registrar(c, p).await;
    assert_eq!(
        (s, v["codigo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("DADOS_INVALIDOS")),
        "{v}"
    );
}
