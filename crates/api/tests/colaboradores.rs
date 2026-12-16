//! Colaboradores: cadastro, visibilidade por lotacao, situacao (desligar revoga o acesso) e
//! dados sensiveis (LGPD: leitura auditada, auditoria sem valores).
mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use comum::{
    adicionar_atribuicao, auditados, chamar, cpf_unico, criar_empresa_teste, criar_usuario_teste,
    login,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const SENHA: &str = "senha-forte-123";
const RH: &[&str] = &["rh.ver", "rh.editar"];
const RH_TUDO: &[&str] = &["rh.ver", "rh.editar", "rh.dados_sensiveis"];

struct Amb {
    pool: PgPool,
    app: Router,
    empresa: Uuid,
    /// Matriz.
    f1: Uuid,
    f2: Uuid,
    /// Global com `rh.ver`, `rh.editar` e `rh.dados_sensiveis`.
    admin: String,
    /// `rh.ver` + `rh.editar` so na F1.
    rh1: String,
    /// `rh.ver` global, sem sensiveis.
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
    criar_usuario_teste(pool, empresa, "admin@x.com", SENHA, RH_TUDO, None).await;
    criar_usuario_teste(pool, empresa, "rh1@x.com", SENHA, RH, Some(f1)).await;
    criar_usuario_teste(pool, empresa, "leitor@x.com", SENHA, &["rh.ver"], None).await;
    let app = app(Estado::novo(pool.clone()));
    Amb {
        admin: login(&app, "admin@x.com", SENHA).await,
        rh1: login(&app, "rh1@x.com", SENHA).await,
        leitor: login(&app, "leitor@x.com", SENHA).await,
        pool: pool.clone(),
        app,
        empresa,
        f1,
        f2,
    }
}

fn entrada(cpf: &str, filial: Option<Uuid>) -> Value {
    json!({"nome": "Ana Souza", "cpf": cpf, "cargo": "Estoquista", "tipo_contrato": "clt",
           "admissao": "2026-01-10", "nascimento": "1990-05-01", "filial_id": filial,
           "email": "ana@x.com", "setor": "Logistica",
           "endereco": {"logradouro": "Rua A", "numero": "10", "bairro": "Centro",
                        "cidade": "Campinas", "uf": "SP", "cep": "13010000"}})
}

/// Entrada de `PUT` sem `cpf` (mantem o atual; nao exige sensiveis).
fn sem_cpf(filial: Option<Uuid>) -> Value {
    let mut v = entrada("", filial);
    v.as_object_mut().unwrap().remove("cpf");
    v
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

    /// Cria colaborador com o admin e devolve (id, cpf).
    async fn criar(&self, filial: Option<Uuid>) -> (Uuid, String) {
        let cpf = cpf_unico();
        let (s, v) = self
            .chamar(
                Method::POST,
                "/colaboradores",
                &self.admin,
                Some(entrada(&cpf, filial)),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        (v["id"].as_str().unwrap().parse().unwrap(), cpf)
    }

    async fn ultima(&self, acao: &str, entidade: &str) -> (Option<Value>, Option<Value>) {
        sqlx::query_as(
            "SELECT antes, depois FROM auditoria WHERE acao = $1 AND entidade = $2 \
             ORDER BY id DESC LIMIT 1",
        )
        .bind(acao)
        .bind(entidade)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

fn mascara(cpf: &str) -> String {
    format!("***.{}.{}-**", &cpf[3..6], &cpf[6..9])
}

#[sqlx::test]
async fn crud_com_auditoria(pool: PgPool) {
    let a = ambiente(&pool).await;
    let cpf = cpf_unico();
    let (s, v) = a
        .chamar(
            Method::POST,
            "/colaboradores",
            &a.admin,
            Some(entrada(&cpf, Some(a.f1))),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let id = v["id"].as_str().unwrap().to_owned();
    assert_eq!(v["cpf_mascarado"], mascara(&cpf));
    assert_eq!(v["filial_nome"], "Matriz");
    assert_eq!(v["situacao"], "ativo");
    assert_eq!(v["endereco"]["cidade"], "Campinas");
    assert!(v.get("cpf").is_none() && v.get("salario").is_none(), "{v}");
    assert_eq!(auditados(&pool, "criar", Some("colaborador")).await, 1);
    let (antes, depois) = a.ultima("criar", "colaborador").await;
    assert!(antes.is_none());
    let depois = depois.unwrap();
    assert_eq!(
        (depois["id"].as_str(), &depois["cargo"]),
        (Some(id.as_str()), &json!("Estoquista"))
    );
    assert_eq!(depois["cpf_mascarado"], mascara(&cpf));

    let (s, v) = a
        .chamar(Method::GET, &format!("/colaboradores/{id}"), &a.admin, None)
        .await;
    assert_eq!((s, &v["nome"]), (StatusCode::OK, &json!("Ana Souza")));

    let mut e = entrada(&cpf, Some(a.f1));
    e["cargo"] = json!("Supervisora");
    let (s, v) = a
        .chamar(
            Method::PUT,
            &format!("/colaboradores/{id}"),
            &a.admin,
            Some(e),
        )
        .await;
    assert_eq!(
        (s, &v["cargo"]),
        (StatusCode::OK, &json!("Supervisora")),
        "{v}"
    );
    let (antes, depois) = a.ultima("atualizar", "colaborador").await;
    assert_eq!(antes.unwrap()["cargo"], "Estoquista");
    assert_eq!(depois.unwrap()["cargo"], "Supervisora");

    // Lista inclui os colaboradores minimos (dos usuarios), sem cargo.
    let (s, v) = a
        .chamar(Method::GET, "/colaboradores", &a.admin, None)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v.as_array().unwrap().len(), 4);
    assert!(v.as_array().unwrap().iter().any(|c| c["cargo"].is_null()));
    let (_, v) = a
        .chamar(
            Method::GET,
            &format!("/colaboradores?busca={cpf}"),
            &a.admin,
            None,
        )
        .await;
    assert_eq!(v.as_array().unwrap().len(), 1, "{v}");
    let (_, v) = a
        .chamar(Method::GET, "/colaboradores?busca=souz", &a.admin, None)
        .await;
    assert_eq!(v.as_array().unwrap().len(), 1, "{v}");
    let (_, v) = a
        .chamar(
            Method::GET,
            &format!("/colaboradores?filial_id={}", a.f2),
            &a.admin,
            None,
        )
        .await;
    assert_eq!(v.as_array().unwrap().len(), 0, "{v}");

    // CPF repetido.
    let (s, v) = a
        .chamar(
            Method::POST,
            "/colaboradores",
            &a.admin,
            Some(entrada(&cpf, None)),
        )
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("cpf"))
    );
    // Validacao do dominio.
    let mut e = entrada(&cpf_unico(), None);
    e["endereco"]["cep"] = json!("123");
    let (s, v) = a
        .chamar(Method::POST, "/colaboradores", &a.admin, Some(e))
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("endereco.cep"))
    );
    // Filial inexistente.
    let (s, v) = a
        .chamar(
            Method::POST,
            "/colaboradores",
            &a.admin,
            Some(entrada(&cpf_unico(), Some(Uuid::nil()))),
        )
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("filial_id"))
    );
    assert_eq!(auditados(&pool, "criar", Some("colaborador")).await, 1);
}

#[sqlx::test]
async fn cpf_mascarado_sem_permissao(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (id, cpf) = a.criar(Some(a.f1)).await;
    let (s, _) = a
        .chamar(
            Method::PUT,
            &format!("/colaboradores/{id}/sensiveis"),
            &a.admin,
            Some(json!({"rg": "MG123", "salario": "4321.00", "conta": "5566-7"})),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    for uri in ["/colaboradores".to_owned(), format!("/colaboradores/{id}")] {
        let (s, v) = a.chamar(Method::GET, &uri, &a.leitor, None).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let texto = v.to_string();
        assert!(texto.contains(&mascara(&cpf)), "{texto}");
        for proibido in [
            cpf.as_str(),
            "MG123",
            "4321",
            "5566-7",
            "\"salario\"",
            "\"rg\"",
        ] {
            assert!(!texto.contains(proibido), "{proibido} em {texto}");
        }
    }
    // Trocar o CPF e alterar dado sensivel: sem rh.dados_sensiveis nao.
    let editor = {
        criar_usuario_teste(&pool, a.empresa, "ed@x.com", SENHA, RH, None).await;
        login(&a.app, "ed@x.com", SENHA).await
    };
    let (s, _) = a
        .chamar(
            Method::PUT,
            &format!("/colaboradores/{id}"),
            &editor,
            Some(entrada(&cpf_unico(), Some(a.f1))),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Mesmo o CPF atual: o 200/403 confirmaria um CPF adivinhado.
    let (s, _) = a
        .chamar(
            Method::PUT,
            &format!("/colaboradores/{id}"),
            &editor,
            Some(entrada(&cpf, Some(a.f1))),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "mesmo CPF sem sensiveis");
    // Sem `cpf`: edicao comum, CPF mantido.
    let mut sem_cpf = sem_cpf(Some(a.f1));
    sem_cpf["nome"] = json!("Ana Lima");
    let (s, v) = a
        .chamar(
            Method::PUT,
            &format!("/colaboradores/{id}"),
            &editor,
            Some(sem_cpf.clone()),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (&v["nome"], &v["cpf_mascarado"]),
        (&json!("Ana Lima"), &json!(mascara(&cpf)))
    );
    // Criar exige CPF.
    let (s, v) = a
        .chamar(Method::POST, "/colaboradores", &a.admin, Some(sem_cpf))
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("cpf"))
    );
}

#[sqlx::test]
async fn busca_por_cpf_so_com_sensiveis(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (na_f1, cpf1) = a.criar(Some(a.f1)).await;
    let (_, cpf2) = a.criar(Some(a.f2)).await;
    let ids = |v: Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let buscar = |t: String, cpf: String| {
        let a = &a;
        async move {
            let (s, v) = a
                .chamar(
                    Method::GET,
                    &format!("/colaboradores?busca={cpf}"),
                    &t,
                    None,
                )
                .await;
            assert_eq!(s, StatusCode::OK, "{v}");
            ids(v)
        }
    };
    // Sem sensiveis: busca so por nome; CPF exato nao acha nada.
    assert_eq!(
        buscar(a.leitor.clone(), cpf1.clone()).await,
        Vec::<String>::new()
    );
    assert_eq!(
        buscar(a.admin.clone(), cpf1.clone()).await,
        [na_f1.to_string()]
    );
    // Sensiveis global nao amplia a visibilidade de rh.ver (so F1).
    let u = criar_usuario_teste(
        &pool,
        a.empresa,
        "sf1@x.com",
        SENHA,
        &["rh.dados_sensiveis"],
        None,
    )
    .await;
    adicionar_atribuicao(&pool, a.empresa, u, &["rh.ver"], Some(a.f1)).await;
    let sf1 = login(&a.app, "sf1@x.com", SENHA).await;
    assert_eq!(buscar(sf1.clone(), cpf1).await, [na_f1.to_string()]);
    assert_eq!(buscar(sf1, cpf2).await, Vec::<String>::new());
}

#[sqlx::test]
async fn sensiveis_exigem_permissao_global(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (id, _) = a.criar(Some(a.f1)).await;
    // rh.dados_sensiveis atribuida so na F1 nao vale: e permissao de empresa.
    let u = criar_usuario_teste(&pool, a.empresa, "f@x.com", SENHA, RH, None).await;
    adicionar_atribuicao(&pool, a.empresa, u, &["rh.dados_sensiveis"], Some(a.f1)).await;
    let por_filial = login(&a.app, "f@x.com", SENHA).await;
    let uri = format!("/colaboradores/{id}/sensiveis");
    for t in [&a.leitor, &por_filial, &a.rh1] {
        for f in [None, Some(a.f1)] {
            let (s, v) = chamar(&a.app, Method::GET, &uri, Some(t), f, None).await;
            assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
            let (s, _) = chamar(
                &a.app,
                Method::PUT,
                &uri,
                Some(t),
                f,
                Some(json!({"salario": "10.00"})),
            )
            .await;
            assert_eq!(s, StatusCode::FORBIDDEN);
        }
    }
    assert_eq!(auditados(&pool, "ver_sensivel", None).await, 0);
    assert_eq!(
        auditados(&pool, "atualizar", Some("colaborador_sensivel")).await,
        0
    );
}

#[sqlx::test]
async fn ver_sensivel_auditado(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (id, cpf) = a.criar(Some(a.f1)).await;
    let uri = format!("/colaboradores/{id}/sensiveis");
    for (corpo, campo) in [
        (json!({"salario": "0"}), "salario"),
        (json!({"salario": "-1.00"}), "salario"),
        (json!({"salario": "10.001"}), "salario"),
        (json!({"salario": "10000000000.00"}), "salario"),
        (json!({"conta": "9".repeat(101)}), "conta"),
        (json!({"pix": "x".repeat(101)}), "pix"),
    ] {
        let (s, v) = a.chamar(Method::PUT, &uri, &a.admin, Some(corpo)).await;
        assert_eq!(
            (s, v["campo"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(campo))
        );
    }
    let (s, v) = a
        .chamar(
            Method::PUT,
            &uri,
            &a.admin,
            Some(json!({"salario": "3500.00", "conta": " 12345-6 ", "banco": ""})),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let (antes, depois) = a.ultima("atualizar", "colaborador_sensivel").await;
    assert_eq!(antes, Some(json!({"campos": ["salario", "conta"]})));
    assert_eq!(depois, Some(json!({"campos": ["salario", "conta"]})));

    let (s, v) = a.chamar(Method::GET, &uri, &a.admin, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v,
        json!({"cpf": cpf, "rg": null, "salario": "3500.00", "banco": null, "agencia": null,
               "conta": "12345-6", "pix": null})
    );
    assert_eq!(
        auditados(&pool, "ver_sensivel", Some("colaborador")).await,
        1
    );
    let (antes, depois) = a.ultima("ver_sensivel", "colaborador").await;
    assert!(antes.is_none());
    assert_eq!(depois, Some(json!({"campos": ["cpf", "salario", "conta"]})));
    // Inexistente: 404 e nenhuma linha.
    let (s, _) = a
        .chamar(
            Method::GET,
            &format!("/colaboradores/{}/sensiveis", Uuid::nil()),
            &a.admin,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(auditados(&pool, "ver_sensivel", None).await, 1);
}

/// Review Focus 2: nenhuma linha de auditoria guarda salario, conta, RG ou CPF completo.
#[sqlx::test]
async fn auditoria_sem_valores_sensiveis(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (id, cpf) = a.criar(Some(a.f1)).await;
    let sens = json!({"rg": "MG7654321", "salario": "98765.43", "banco": "341",
                      "agencia": "0457", "conta": "778899-0", "pix": "chave-pix-ana"});
    let uri = format!("/colaboradores/{id}/sensiveis");
    let (s, _) = a.chamar(Method::PUT, &uri, &a.admin, Some(sens)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = a
        .chamar(
            Method::PUT,
            &uri,
            &a.admin,
            Some(json!({"rg": "MG7654321", "salario": "98765.44"})),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = a.chamar(Method::GET, &uri, &a.admin, None).await;
    assert_eq!(s, StatusCode::OK);
    let mut e = entrada(&cpf, Some(a.f2));
    e["cargo"] = json!("Gerente");
    let (s, _) = a
        .chamar(
            Method::PUT,
            &format!("/colaboradores/{id}"),
            &a.admin,
            Some(e),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = a
        .chamar(
            Method::POST,
            &format!("/colaboradores/{id}/situacao"),
            &a.admin,
            Some(json!({"situacao": "desligado", "data_desligamento": "2026-12-01"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let linhas: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auditoria WHERE empresa_id = $1 AND entidade_id = $2",
    )
    .bind(a.empresa)
    .bind(id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(linhas, 6, "a busca abaixo precisa de linhas para valer");
    for valor in [
        &cpf,
        "98765.4",
        "9876543",
        "778899",
        "MG7654321",
        "chave-pix-ana",
    ] {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM auditoria WHERE empresa_id = $1 \
             AND auditoria::text LIKE '%' || $2 || '%'",
        )
        .bind(a.empresa)
        .bind(valor)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0, "{valor} vazou na auditoria");
    }
}

/// CPF com digitos verificadores a partir dos 9 primeiros digitos.
fn com_dv(base: &str) -> String {
    let mut d: Vec<u32> = base.chars().map(|c| c.to_digit(10).unwrap()).collect();
    for _ in 0..2 {
        let soma: u32 = d.iter().rev().zip(2..).map(|(x, peso)| x * peso).sum();
        let resto = soma * 10 % 11;
        d.push(if resto == 10 { 0 } else { resto });
    }
    d.iter().map(ToString::to_string).collect()
}

/// Trocar o CPF pelo PUT deixa rastro proprio (as mascaras podem coincidir), sem os valores.
#[sqlx::test]
async fn troca_de_cpf_auditada(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (id, cpf) = a.criar(Some(a.f1)).await;
    let novo = com_dv(&format!("9{}", &cpf[1..9]));
    assert_eq!(mascara(&novo), mascara(&cpf), "mascaras precisam coincidir");
    let (s, v) = a
        .chamar(
            Method::PUT,
            &format!("/colaboradores/{id}"),
            &a.admin,
            Some(entrada(&novo, Some(a.f1))),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (antes, depois) = a.ultima("atualizar", "colaborador_sensivel").await;
    let campos = Some(json!({"campos": ["cpf"]}));
    assert_eq!((antes, depois), (campos.clone(), campos));
    let id_da_linha: String = sqlx::query_scalar(
        "SELECT entidade_id FROM auditoria WHERE entidade = 'colaborador_sensivel'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(id_da_linha, id.to_string());
    for valor in [&cpf, &novo] {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM auditoria WHERE auditoria::text LIKE '%' || $1 || '%'",
        )
        .bind(valor)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0, "{valor} vazou na auditoria");
    }
}

/// Review Focus 5: fora das filiais do usuario (ou sem lotacao) = inexistente.
#[sqlx::test]
async fn lotacao_fora_das_filiais_404(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (na_f1, _) = a.criar(Some(a.f1)).await;
    let (na_f2, cpf2) = a.criar(Some(a.f2)).await;
    let (sem, cpf3) = a.criar(None).await;
    let (s, v) = a.chamar(Method::GET, "/colaboradores", &a.rh1, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let ids: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [na_f1.to_string()]);
    let (_, v) = a
        .chamar(
            Method::GET,
            &format!("/colaboradores?filial_id={}", a.f2),
            &a.rh1,
            None,
        )
        .await;
    assert_eq!(v, json!([]));
    let (s, _) = a
        .chamar(
            Method::GET,
            &format!("/colaboradores/{na_f1}"),
            &a.rh1,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    for (id, cpf) in [(na_f2, &cpf2), (sem, &cpf3)] {
        let (s, _) = a
            .chamar(Method::GET, &format!("/colaboradores/{id}"), &a.rh1, None)
            .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, _) = a
            .chamar(
                Method::PUT,
                &format!("/colaboradores/{id}"),
                &a.rh1,
                Some(entrada(cpf, Some(a.f1))),
            )
            .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, _) = a
            .chamar(
                Method::POST,
                &format!("/colaboradores/{id}/situacao"),
                &a.rh1,
                Some(json!({"situacao": "afastado"})),
            )
            .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
    // Admin com sensiveis, mas a visibilidade vale igual: rh.ver global o deixa ver todos.
    let (s, _) = a
        .chamar(
            Method::GET,
            &format!("/colaboradores/{sem}/sensiveis"),
            &a.admin,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    // Criar: so na F1; sem lotacao exige rh.editar global.
    for f in [Some(a.f2), None] {
        let (s, _) = a
            .chamar(
                Method::POST,
                "/colaboradores",
                &a.rh1,
                Some(entrada(&cpf_unico(), f)),
            )
            .await;
        assert_eq!(s, StatusCode::FORBIDDEN);
    }
    let (s, _) = a
        .chamar(
            Method::POST,
            "/colaboradores",
            &a.rh1,
            Some(entrada(&cpf_unico(), Some(a.f1))),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    // Sem rh.ver nenhum: 403.
    criar_usuario_teste(
        &pool,
        a.empresa,
        "nada@x.com",
        SENHA,
        &["produto.ver"],
        None,
    )
    .await;
    let nada = login(&a.app, "nada@x.com", SENHA).await;
    let (s, _) = a.chamar(Method::GET, "/colaboradores", &nada, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = a
        .chamar(Method::GET, &format!("/colaboradores/{na_f1}"), &nada, None)
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn trocar_lotacao_exige_as_duas_filiais(pool: PgPool) {
    let a = ambiente(&pool).await;
    // Edita na F1, so ve na F2.
    let u = criar_usuario_teste(&pool, a.empresa, "t@x.com", SENHA, RH, Some(a.f1)).await;
    adicionar_atribuicao(&pool, a.empresa, u, &["rh.ver"], Some(a.f2)).await;
    let t = login(&a.app, "t@x.com", SENHA).await;
    let (na_f1, _) = a.criar(Some(a.f1)).await;
    let (na_f2, _) = a.criar(Some(a.f2)).await;
    for (id, destino) in [(na_f1, Some(a.f2)), (na_f1, None), (na_f2, Some(a.f1))] {
        let (s, _) = a
            .chamar(
                Method::PUT,
                &format!("/colaboradores/{id}"),
                &t,
                Some(sem_cpf(destino)),
            )
            .await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{id} -> {destino:?}");
    }
    let (s, _) = a
        .chamar(
            Method::POST,
            &format!("/colaboradores/{na_f2}/situacao"),
            &t,
            Some(json!({"situacao": "afastado"})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "ve mas nao edita na F2");
    assert_eq!(auditados(&pool, "atualizar", Some("colaborador")).await, 0);
    adicionar_atribuicao(&pool, a.empresa, u, &["rh.editar"], Some(a.f2)).await;
    let (s, v) = a
        .chamar(
            Method::PUT,
            &format!("/colaboradores/{na_f1}"),
            &t,
            Some(sem_cpf(Some(a.f2))),
        )
        .await;
    assert_eq!(
        (s, &v["filial_nome"]),
        (StatusCode::OK, &json!("Loja 2")),
        "{v}"
    );
    let (antes, depois) = a.ultima("atualizar", "colaborador").await;
    assert_eq!(antes.unwrap()["filial_id"], json!(a.f1));
    assert_eq!(depois.unwrap()["filial_id"], json!(a.f2));
}

/// Review Focus 4: desligar quem tem usuario logado derruba o token na hora.
#[sqlx::test]
async fn desligar_revoga_sessao(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (id, _) = a.criar(Some(a.f1)).await;
    let usuario: Uuid = sqlx::query_scalar(
        "INSERT INTO usuario (empresa_id, colaborador_id, email, senha_hash) \
         VALUES ($1, $2, 'ana@x.com', $3) RETURNING id",
    )
    .bind(a.empresa)
    .bind(id)
    .bind(api::auth::senha::gerar_hash(SENHA))
    .fetch_one(&pool)
    .await
    .unwrap();
    adicionar_atribuicao(&pool, a.empresa, usuario, &["produto.ver"], None).await;
    let token = login(&a.app, "ana@x.com", SENHA).await;
    let (s, _) = a.chamar(Method::GET, "/auth/eu", &token, None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = a
        .chamar(Method::GET, &format!("/colaboradores/{id}"), &a.admin, None)
        .await;
    assert_eq!((s, &v["usuario_id"]), (StatusCode::OK, &json!(usuario)));

    let uri = format!("/colaboradores/{id}/situacao");
    let (s, v) = a
        .chamar(
            Method::POST,
            &uri,
            &a.admin,
            Some(json!({"situacao": "desligado", "data_desligamento": "2025-12-31"})),
        )
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("data_desligamento")),
        "antes da admissao"
    );
    let (s, v) = a
        .chamar(
            Method::POST,
            &uri,
            &a.admin,
            Some(json!({"situacao": "desligado", "data_desligamento": "2026-12-10"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (&v["situacao"], &v["desligamento"]),
        (&json!("desligado"), &json!("2026-12-10"))
    );
    let (s, _) = a.chamar(Method::GET, "/auth/eu", &token, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let ativo: bool = sqlx::query_scalar("SELECT ativo FROM usuario WHERE id = $1")
        .bind(usuario)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!ativo);
    assert_eq!(auditados(&pool, "desativar", Some("usuario")).await, 1);
    let (_, depois) = a.ultima("desativar", "usuario").await;
    assert_eq!(depois.unwrap()["ativo"], false);
    let (antes, depois) = a.ultima("situacao", "colaborador").await;
    assert_eq!(
        antes,
        Some(json!({"situacao": "ativo", "desligamento": null}))
    );
    assert_eq!(
        depois,
        Some(json!({"situacao": "desligado", "desligamento": "2026-12-10"}))
    );

    // Desligar o proprio colaborador: recusado (ficaria sem acesso no meio da acao).
    let eu: Uuid =
        sqlx::query_scalar("SELECT colaborador_id FROM usuario WHERE email = 'admin@x.com'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let (s, _) = a
        .chamar(
            Method::POST,
            &format!("/colaboradores/{eu}/situacao"),
            &a.admin,
            Some(json!({"situacao": "desligado", "data_desligamento": "2026-12-10"})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(auditados(&pool, "desativar", Some("usuario")).await, 1);
}

#[sqlx::test]
async fn desligar_administrador_exige_usuario_gerenciar(pool: PgPool) {
    let a = ambiente(&pool).await;
    let chefe = criar_usuario_teste(
        &pool,
        a.empresa,
        "chefe@x.com",
        SENHA,
        &["usuario.gerenciar"],
        None,
    )
    .await;
    let token = login(&a.app, "chefe@x.com", SENHA).await;
    let id: Uuid = sqlx::query_scalar("SELECT colaborador_id FROM usuario WHERE id = $1")
        .bind(chefe)
        .fetch_one(&pool)
        .await
        .unwrap();
    let desligar = Some(json!({"situacao": "desligado", "data_desligamento": "2026-12-10"}));
    let uri = format!("/colaboradores/{id}/situacao");
    // Admin de RH sem usuario.gerenciar: 403, nada muda.
    let (s, _) = a
        .chamar(Method::POST, &uri, &a.admin, desligar.clone())
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = a.chamar(Method::GET, "/auth/eu", &token, None).await;
    assert_eq!(s, StatusCode::OK);
    let situacao: String = sqlx::query_scalar("SELECT situacao FROM colaborador WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(situacao, "ativo");
    assert_eq!(auditados(&pool, "situacao", Some("colaborador")).await, 0);
    assert_eq!(auditados(&pool, "desativar", Some("usuario")).await, 0);
    // Com usuario.gerenciar global tambem: desliga.
    criar_usuario_teste(
        &pool,
        a.empresa,
        "super@x.com",
        SENHA,
        &["rh.ver", "rh.editar", "usuario.gerenciar"],
        None,
    )
    .await;
    let super_ = login(&a.app, "super@x.com", SENHA).await;
    let (s, v) = a.chamar(Method::POST, &uri, &super_, desligar).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = a.chamar(Method::GET, "/auth/eu", &token, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(auditados(&pool, "desativar", Some("usuario")).await, 1);
}

#[sqlx::test]
async fn ferias_nao_e_situacao_de_entrada(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (id, _) = a.criar(Some(a.f1)).await;
    let uri = format!("/colaboradores/{id}/situacao");
    for (corpo, campo) in [
        (json!({"situacao": "ferias"}), "situacao"),
        (
            json!({"situacao": "afastado", "data_desligamento": "2026-12-10"}),
            "data_desligamento",
        ),
        (json!({"situacao": "desligado"}), "data_desligamento"),
    ] {
        let (s, v) = a.chamar(Method::POST, &uri, &a.admin, Some(corpo)).await;
        assert_eq!(
            (s, v["codigo"].as_str(), v["campo"].as_str()),
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Some("DADOS_INVALIDOS"),
                Some(campo)
            )
        );
    }
    let (s, v) = a
        .chamar(
            Method::POST,
            &uri,
            &a.admin,
            Some(json!({"situacao": "ativo"})),
        )
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("situacao")),
        "ja esta ativo"
    );
    assert_eq!(auditados(&pool, "situacao", Some("colaborador")).await, 0);

    // `ferias` e derivada na leitura.
    sqlx::query(
        "INSERT INTO ferias (empresa_id, colaborador_id, tipo, inicio, fim, registrado_por) \
         SELECT $1, $2, 'integral', current_date - 1, current_date + 1, id FROM usuario LIMIT 1",
    )
    .bind(a.empresa)
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let (_, v) = a
        .chamar(Method::GET, &format!("/colaboradores/{id}"), &a.admin, None)
        .await;
    assert_eq!(v["situacao"], "ferias");
    let (_, v) = a
        .chamar(
            Method::GET,
            "/colaboradores?situacao=ferias",
            &a.admin,
            None,
        )
        .await;
    assert_eq!(v.as_array().unwrap().len(), 1, "{v}");
    let (_, v) = a
        .chamar(Method::GET, "/colaboradores?situacao=ativo", &a.admin, None)
        .await;
    assert!(
        v.as_array().unwrap().iter().all(|c| c["id"] != json!(id)),
        "{v}"
    );
}

#[sqlx::test]
async fn readmissao(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (id, _) = a.criar(Some(a.f1)).await;
    let uri = format!("/colaboradores/{id}/situacao");
    let (s, _) = a
        .chamar(
            Method::POST,
            &uri,
            &a.admin,
            Some(json!({"situacao": "desligado", "data_desligamento": "2026-12-10"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = a
        .chamar(
            Method::POST,
            &uri,
            &a.admin,
            Some(json!({"situacao": "afastado"})),
        )
        .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::CONFLICT, Some("situacao")),
        "desligado so volta a ativo"
    );
    let (s, v) = a
        .chamar(
            Method::POST,
            &uri,
            &a.rh1,
            Some(json!({"situacao": "ativo"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (&v["situacao"], &v["desligamento"]),
        (&json!("ativo"), &Value::Null)
    );
    assert_eq!(auditados(&pool, "situacao", Some("colaborador")).await, 2);
    let (antes, depois) = a.ultima("situacao", "colaborador").await;
    assert_eq!(
        antes,
        Some(json!({"situacao": "desligado", "desligamento": "2026-12-10"}))
    );
    assert_eq!(
        depois,
        Some(json!({"situacao": "ativo", "desligamento": null}))
    );
}

#[sqlx::test]
async fn isolamento_empresas(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (id, cpf) = a.criar(None).await;
    let (b, _) = criar_empresa_teste(&pool, "45723174000110").await;
    criar_usuario_teste(&pool, b, "b@y.com", SENHA, RH_TUDO, None).await;
    let tb = comum::login_em(&a.app, "45723174000110", "b@y.com", SENHA).await;
    let (s, v) = a.chamar(Method::GET, "/colaboradores", &tb, None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v.as_array().unwrap().iter().all(|c| c["id"] != json!(id)));
    let base = format!("/colaboradores/{id}");
    for (m, uri, corpo) in [
        (Method::GET, base.clone(), None),
        (Method::PUT, base.clone(), Some(entrada(&cpf, None))),
        (
            Method::POST,
            format!("{base}/situacao"),
            Some(json!({"situacao": "afastado"})),
        ),
        (Method::GET, format!("{base}/sensiveis"), None),
        (
            Method::PUT,
            format!("{base}/sensiveis"),
            Some(json!({"salario": "10.00"})),
        ),
    ] {
        let (s, _) = a.chamar(m, &uri, &tb, corpo).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{uri}");
    }
    // O mesmo CPF pode existir em outra empresa.
    let (s, _) = a
        .chamar(
            Method::POST,
            "/colaboradores",
            &tb,
            Some(entrada(&cpf, None)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(auditados(&pool, "ver_sensivel", None).await, 0);
}
