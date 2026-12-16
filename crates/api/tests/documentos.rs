//! Documentos de parceiro, de nota, de colaborador e foto do produto: envio multipart,
//! listagem, download auditado e remocao.
mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode},
};
use comum::{
    adicionar_atribuicao, auditados, chamar, cpf_unico, criar_empresa_teste, criar_usuario_teste,
    login,
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const SENHA: &str = "senha-forte-123";
const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n";
const LIMITE: usize = 10 * 1024 * 1024;

struct Amb {
    app: Router,
    pool: PgPool,
    /// Global, com tudo.
    admin: String,
    /// So na matriz: produto.ver, estoque.entrada/saida, fornecedor.ver.
    estoquista: String,
    empresa: Uuid,
    matriz: Uuid,
    filial2: Uuid,
    parceiro: Uuid,
    /// Nota de entrada da filial 2.
    nota: Uuid,
}

async fn ambiente(pool: &PgPool) -> Amb {
    let (empresa, matriz) = criar_empresa_teste(pool, "11222333000181").await;
    let filial2: Uuid = sqlx::query_scalar(
        "INSERT INTO filial (empresa_id, nome, cnpj, matriz) VALUES ($1, 'F2', '11222333000262', false) RETURNING id",
    )
    .bind(empresa)
    .fetch_one(pool)
    .await
    .unwrap();
    let admin_id = criar_usuario_teste(
        pool,
        empresa,
        "a@x.com",
        SENHA,
        &[
            "fornecedor.ver",
            "fornecedor.editar",
            "produto.ver",
            "produto.editar",
            "estoque.entrada",
            "estoque.saida",
        ],
        None,
    )
    .await;
    criar_usuario_teste(
        pool,
        empresa,
        "e@x.com",
        SENHA,
        &[
            "produto.ver",
            "estoque.entrada",
            "estoque.saida",
            "fornecedor.ver",
        ],
        Some(matriz),
    )
    .await;
    let parceiro: Uuid = sqlx::query_scalar(
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, cliente, \
                               situacao_fornecedor) \
         VALUES ($1, '45723174000110', 'cnpj', 'F', true, false, 'ativo') RETURNING id",
    )
    .bind(empresa)
    .fetch_one(pool)
    .await
    .unwrap();
    let nota: Uuid = sqlx::query_scalar(
        "INSERT INTO nota (empresa_id, filial_id, tipo, numero, serie, emissao, parceiro_id, \
                           total, criado_por) \
         VALUES ($1, $2, 'entrada', '1', '1', current_date, $3, 0, $4) RETURNING id",
    )
    .bind(empresa)
    .bind(filial2)
    .bind(parceiro)
    .bind(admin_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let app = app(Estado::novo(pool.clone()));
    let admin = login(&app, "a@x.com", SENHA).await;
    let estoquista = login(&app, "e@x.com", SENHA).await;
    Amb {
        app,
        pool: pool.clone(),
        admin,
        estoquista,
        empresa,
        matriz,
        filial2,
        parceiro,
        nota,
    }
}

const FRONTEIRA: &str = "XfronteiraX";

/// Corpo multipart com os campos de texto e, por ultimo, o arquivo (nome, content-type, bytes).
fn multipart(campos: &[(&str, &str)], arquivo: Option<(&str, &str, &[u8])>) -> Vec<u8> {
    let mut b = Vec::new();
    for (nome, valor) in campos {
        b.extend_from_slice(
            format!(
                "--{FRONTEIRA}\r\nContent-Disposition: form-data; name=\"{nome}\"\r\n\r\n{valor}\r\n"
            )
            .as_bytes(),
        );
    }
    if let Some((nome, ct, bytes)) = arquivo {
        b.extend_from_slice(
            format!(
                "--{FRONTEIRA}\r\nContent-Disposition: form-data; name=\"arquivo\"; \
                 filename=\"{nome}\"\r\nContent-Type: {ct}\r\n\r\n"
            )
            .as_bytes(),
        );
        b.extend_from_slice(bytes);
        b.extend_from_slice(b"\r\n");
    }
    b.extend_from_slice(format!("--{FRONTEIRA}--\r\n").as_bytes());
    b
}

async fn bruto(
    app: &Router,
    metodo: Method,
    uri: &str,
    token: &str,
    filial: Option<Uuid>,
    corpo: Option<Vec<u8>>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut req = Request::builder()
        .method(metodo)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    if let Some(f) = filial {
        req = req.header("x-filial-id", f.to_string());
    }
    let corpo = match corpo {
        Some(c) => {
            req = req.header(
                "content-type",
                format!("multipart/form-data; boundary={FRONTEIRA}"),
            );
            Body::from(c)
        }
        None => Body::empty(),
    };
    let resp = app.clone().oneshot(req.body(corpo).unwrap()).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

async fn enviar(
    a: &Amb,
    token: &str,
    filial: Option<Uuid>,
    campos: &[(&str, &str)],
    arquivo: Option<(&str, &str, &[u8])>,
) -> (StatusCode, Value) {
    let (s, _, b) = bruto(
        &a.app,
        Method::POST,
        "/documentos",
        token,
        filial,
        Some(multipart(campos, arquivo)),
    )
    .await;
    let v = if b.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&b).unwrap()
    };
    (s, v)
}

/// Envia um PDF para o parceiro e devolve o id.
async fn enviar_pdf_parceiro(a: &Amb, validade: Option<&str>) -> Uuid {
    let p = a.parceiro.to_string();
    let mut campos = vec![
        ("entidade", "parceiro"),
        ("entidade_id", p.as_str()),
        ("tipo", "certidao"),
    ];
    if let Some(v) = validade {
        campos.push(("validade", v));
    }
    let (s, v) = enviar(
        a,
        &a.admin,
        None,
        &campos,
        Some(("certidao.pdf", "application/pdf", PDF)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v["id"].as_str().unwrap().parse().unwrap()
}

#[sqlx::test]
async fn envia_lista_e_baixa_pdf(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.parceiro.to_string();
    let (s, v) = enviar(
        &a,
        &a.admin,
        None,
        &[
            ("entidade", "parceiro"),
            ("entidade_id", &p),
            ("tipo", "certidao"),
            ("validade", "2027-01-31"),
        ],
        Some(("Certidão negativa.pdf", "application/pdf", PDF)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["content_type"], "application/pdf");
    assert_eq!(v["tamanho"], PDF.len());
    assert_eq!(v["sha256"], hex::encode(Sha256::digest(PDF)));
    assert_eq!(v["nome_arquivo"], "Certidão negativa.pdf");
    assert_eq!(v["validade"], "2027-01-31");
    assert_eq!(v["enviado_por_email"], "a@x.com");
    assert_eq!(auditados(&pool, "criar", Some("documento")).await, 1);
    let auditoria: String = sqlx::query_scalar(
        "SELECT depois::text FROM auditoria WHERE acao = 'criar' AND entidade = 'documento'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!auditoria.contains("%PDF"), "{auditoria}");
    let id = v["id"].as_str().unwrap();

    let (s, l) = chamar(
        &a.app,
        Method::GET,
        &format!("/documentos?entidade=parceiro&entidade_id={p}"),
        Some(&a.estoquista),
        Some(a.matriz),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{l}");
    assert_eq!(l.as_array().unwrap().len(), 1);
    assert_eq!(l[0]["id"], id);

    let (s, h, corpo) = bruto(
        &a.app,
        Method::GET,
        &format!("/documentos/{id}/conteudo"),
        &a.estoquista,
        Some(a.matriz),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(corpo, PDF);
    assert_eq!(h["content-type"], "application/pdf");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["cache-control"], "no-store");
    assert_eq!(h["content-security-policy"], "sandbox");
    let disp = h["content-disposition"].to_str().unwrap();
    assert!(
        disp.starts_with("attachment; filename=\"Certid_o negativa.pdf\""),
        "{disp}"
    );
    assert!(
        disp.contains("filename*=UTF-8''Certid%C3%A3o%20negativa.pdf"),
        "{disp}"
    );
    assert_eq!(auditados(&pool, "baixar", Some("documento")).await, 1);
    let depois: Value = sqlx::query_scalar(
        "SELECT depois FROM auditoria WHERE acao = 'baixar' AND entidade = 'documento'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        depois,
        serde_json::json!({
            "entidade": "parceiro",
            "entidade_id": p,
            "nome_arquivo": "Certidão negativa.pdf",
            "sha256": hex::encode(Sha256::digest(PDF)),
        })
    );
}

#[sqlx::test]
async fn nome_malicioso_nao_vira_chave(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.parceiro.to_string();
    let (s, v) = enviar(
        &a,
        &a.admin,
        None,
        &[
            ("entidade", "parceiro"),
            ("entidade_id", &p),
            ("tipo", "contrato"),
        ],
        Some(("../../etc/passwd.pdf", "application/pdf", PDF)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let id: Uuid = v["id"].as_str().unwrap().parse().unwrap();
    let nome = v["nome_arquivo"].as_str().unwrap();
    assert!(!nome.contains('/') && !nome.contains('\\'), "{nome}");
    let chave: String = sqlx::query_scalar("SELECT chave_objeto FROM documento WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(chave, format!("{}/{id}", a.empresa));
}

#[sqlx::test]
async fn conteudo_falso_rejeitado(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.parceiro.to_string();
    let (s, v) = enviar(
        &a,
        &a.admin,
        None,
        &[
            ("entidade", "parceiro"),
            ("entidade_id", &p),
            ("tipo", "certidao"),
        ],
        Some(("x.pdf", "application/pdf", b"MZ\x90\x00\x03\x00\x00\x00")),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "arquivo");
    assert_eq!(auditados(&pool, "criar", Some("documento")).await, 0);
}

#[sqlx::test]
async fn vazio_rejeitado(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.parceiro.to_string();
    let campos = [
        ("entidade", "parceiro"),
        ("entidade_id", p.as_str()),
        ("tipo", "certidao"),
    ];
    let (s, v) = enviar(
        &a,
        &a.admin,
        None,
        &campos,
        Some(("x.pdf", "application/pdf", b"")),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "arquivo");
    // Sem o campo arquivo.
    let (s, v) = enviar(&a, &a.admin, None, &campos, None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["campo"], "arquivo");
}

#[sqlx::test]
async fn campos_invalidos_rejeitados(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.parceiro.to_string();
    let base = [("entidade", "parceiro"), ("entidade_id", p.as_str())];
    let arq = Some(("x.pdf", "application/pdf", PDF));
    for (extra, campo) in [
        (vec![("tipo", "Certidao")], "tipo"),
        (vec![("tipo", "a-b")], "tipo"),
        (vec![("tipo", "")], "tipo"),
        (vec![("tipo", &"a".repeat(51) as &str)], "tipo"),
        (vec![("tipo", "x"), ("validade", "31/01/2027")], "validade"),
        (vec![("tipo", "x"), ("tipo", "y")], "tipo"),
        (vec![("tipo", "x"), ("outro", "1")], "outro"),
    ] {
        let campos: Vec<_> = base.iter().copied().chain(extra).collect();
        let (s, v) = enviar(&a, &a.admin, None, &campos, arq).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{campos:?}");
        assert_eq!(v["campo"], campo, "{campos:?}");
    }
    let (s, v) = enviar(
        &a,
        &a.admin,
        None,
        &[("entidade", "usuario"), ("entidade_id", &p), ("tipo", "x")],
        arq,
    )
    .await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("entidade"))
    );
    assert_eq!(auditados(&pool, "criar", Some("documento")).await, 0);
}

#[sqlx::test]
async fn grande_demais_413(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.parceiro.to_string();
    let campos = [
        ("entidade", "parceiro"),
        ("entidade_id", p.as_str()),
        ("tipo", "certidao"),
    ];
    let mut grande = PDF.to_vec();
    grande.resize(LIMITE + 1, b' ');
    let (s, v) = enviar(
        &a,
        &a.admin,
        None,
        &campos,
        Some(("g.pdf", "application/pdf", &grande)),
    )
    .await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE, "{v}");
    assert_eq!(v["codigo"], "ARQUIVO_GRANDE_DEMAIS");
    // Exatamente no limite passa.
    grande.truncate(LIMITE);
    let (s, v) = enviar(
        &a,
        &a.admin,
        None,
        &campos,
        Some(("g.pdf", "application/pdf", &grande)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["tamanho"], LIMITE);
}

#[sqlx::test]
async fn nota_de_outra_filial_404(pool: PgPool) {
    let a = ambiente(&pool).await;
    let n = a.nota.to_string();
    let campos = [
        ("entidade", "nota"),
        ("entidade_id", n.as_str()),
        ("tipo", "xml_nfe"),
    ];
    let xml = b"\xEF\xBB\xBF  <?xml version=\"1.0\"?><nfeProc/>";
    // Filial ativa errada: a nota nao existe para quem esta na matriz.
    let (s, _) = enviar(
        &a,
        &a.admin,
        Some(a.matriz),
        &campos,
        Some(("n.xml", "text/xml", xml)),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, v) = enviar(
        &a,
        &a.admin,
        Some(a.filial2),
        &campos,
        Some(("n.xml", "text/xml", xml)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["content_type"], "application/xml");
    let id: Uuid = v["id"].as_str().unwrap().parse().unwrap();
    let filial: Option<Uuid> = sqlx::query_scalar("SELECT filial_id FROM documento WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(filial, Some(a.filial2));

    let lista = format!("/documentos?entidade=nota&entidade_id={n}");
    let conteudo = format!("/documentos/{id}/conteudo");
    for (token, f) in [(&a.estoquista, a.matriz), (&a.admin, a.matriz)] {
        let (s, _) = chamar(&a.app, Method::GET, &lista, Some(token), Some(f), None).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, _, _) = bruto(&a.app, Method::GET, &conteudo, token, Some(f), None).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, _) = chamar(
            &a.app,
            Method::DELETE,
            &format!("/documentos/{id}"),
            Some(token),
            Some(f),
            None,
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
    assert_eq!(auditados(&pool, "baixar", None).await, 0);
    assert_eq!(auditados(&pool, "excluir", Some("documento")).await, 0);
    let (s, l) = chamar(
        &a.app,
        Method::GET,
        &lista,
        Some(&a.admin),
        Some(a.filial2),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(l.as_array().unwrap().len(), 1);
    let (s, _, corpo) = bruto(
        &a.app,
        Method::GET,
        &conteudo,
        &a.admin,
        Some(a.filial2),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(corpo, xml);
    assert_eq!(auditados(&pool, "baixar", Some("documento")).await, 1);
}

#[sqlx::test]
async fn outra_empresa_404(pool: PgPool) {
    let a = ambiente(&pool).await;
    let id = enviar_pdf_parceiro(&a, None).await;
    let (outra, _) = criar_empresa_teste(&pool, "45723174000110").await;
    criar_usuario_teste(
        &pool,
        outra,
        "o@y.com",
        SENHA,
        &["fornecedor.ver", "fornecedor.editar"],
        None,
    )
    .await;
    let t = comum::login_em(&a.app, "45723174000110", "o@y.com", SENHA).await;
    let (s, _, _) = bruto(
        &a.app,
        Method::GET,
        &format!("/documentos/{id}/conteudo"),
        &t,
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = chamar(
        &a.app,
        Method::DELETE,
        &format!("/documentos/{id}"),
        Some(&t),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = chamar(
        &a.app,
        Method::GET,
        &format!("/documentos?entidade=parceiro&entidade_id={}", a.parceiro),
        Some(&t),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let p = a.parceiro.to_string();
    let (s, _) = enviar(
        &a,
        &t,
        None,
        &[("entidade", "parceiro"), ("entidade_id", &p), ("tipo", "x")],
        Some(("x.pdf", "application/pdf", PDF)),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(auditados(&pool, "baixar", None).await, 0);
}

#[sqlx::test]
async fn remover_esconde_e_audita(pool: PgPool) {
    let a = ambiente(&pool).await;
    let id = enviar_pdf_parceiro(&a, None).await;
    let uri = format!("/documentos/{id}");
    // Leitor de fornecedor nao remove.
    let (s, _) = chamar(
        &a.app,
        Method::DELETE,
        &uri,
        Some(&a.estoquista),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v) = chamar(&a.app, Method::DELETE, &uri, Some(&a.admin), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(auditados(&pool, "excluir", Some("documento")).await, 1);
    let (removido_por,): (Option<Uuid>,) =
        sqlx::query_as("SELECT removido_por FROM documento WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(removido_por.is_some());
    let (antes, depois): (Value, Value) = sqlx::query_as(
        "SELECT antes, depois FROM auditoria WHERE acao = 'excluir' AND entidade = 'documento'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(antes["sha256"], hex::encode(Sha256::digest(PDF)));
    assert_eq!(depois["removido_por"], removido_por.unwrap().to_string());
    let (s, l) = chamar(
        &a.app,
        Method::GET,
        &format!("/documentos?entidade=parceiro&entidade_id={}", a.parceiro),
        Some(&a.admin),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(l, serde_json::json!([]));
    let (s, _, _) = bruto(
        &a.app,
        Method::GET,
        &format!("{uri}/conteudo"),
        &a.admin,
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = chamar(&a.app, Method::DELETE, &uri, Some(&a.admin), None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(auditados(&pool, "excluir", Some("documento")).await, 1);
    assert_eq!(auditados(&pool, "baixar", None).await, 0);
}

#[sqlx::test]
async fn vencendo_lista_so_no_prazo(pool: PgPool) {
    let a = ambiente(&pool).await;
    let hoje: chrono::NaiveDate = sqlx::query_scalar("SELECT current_date")
        .fetch_one(&pool)
        .await
        .unwrap();
    let dia = |d: i64| (hoje + chrono::Duration::days(d)).to_string();
    let vencido = enviar_pdf_parceiro(&a, Some(&dia(-1))).await;
    let no_prazo = enviar_pdf_parceiro(&a, Some(&dia(30))).await;
    let _fora = enviar_pdf_parceiro(&a, Some(&dia(31))).await;
    let _sem = enviar_pdf_parceiro(&a, None).await;
    let removido = enviar_pdf_parceiro(&a, Some(&dia(1))).await;
    let (s, _) = chamar(
        &a.app,
        Method::DELETE,
        &format!("/documentos/{removido}"),
        Some(&a.admin),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, l) = chamar(
        &a.app,
        Method::GET,
        "/documentos/vencendo?dias=30",
        Some(&a.estoquista),
        Some(a.matriz),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{l}");
    let ids: Vec<&str> = l
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [vencido.to_string(), no_prazo.to_string()]);
    for dias in ["0", "366", "x"] {
        let (s, _) = chamar(
            &a.app,
            Method::GET,
            &format!("/documentos/vencendo?dias={dias}"),
            Some(&a.admin),
            None,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{dias}");
    }
}

#[sqlx::test]
async fn estoquista_nao_envia_documento_de_parceiro(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = a.parceiro.to_string();
    let (s, v) = enviar(
        &a,
        &a.estoquista,
        Some(a.matriz),
        &[
            ("entidade", "parceiro"),
            ("entidade_id", &p),
            ("tipo", "certidao"),
        ],
        Some(("x.pdf", "application/pdf", PDF)),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["codigo"], "PERMISSAO_NEGADA");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM documento")
        .fetch_one(&a.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

/// Colaborador inserido direto (superusuario) na filial dada.
async fn colaborador(a: &Amb, filial: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO colaborador (empresa_id, nome, cpf, filial_id) VALUES ($1, 'Ana', $2, $3) \
         RETURNING id",
    )
    .bind(a.empresa)
    .bind(cpf_unico())
    .bind(filial)
    .fetch_one(&a.pool)
    .await
    .unwrap()
}

/// Envia um PDF para o colaborador; devolve (status, corpo).
async fn enviar_pdf_colaborador(a: &Amb, token: &str, c: Uuid) -> (StatusCode, Value) {
    let c = c.to_string();
    enviar(
        a,
        token,
        None,
        &[
            ("entidade", "colaborador"),
            ("entidade_id", &c),
            ("tipo", "contrato"),
        ],
        Some(("contrato.pdf", "application/pdf", PDF)),
    )
    .await
}

#[sqlx::test]
async fn documento_colaborador_exige_sensiveis(pool: PgPool) {
    let a = ambiente(&pool).await;
    let rh = ["rh.ver", "rh.editar"];
    let tudo = ["rh.ver", "rh.editar", "rh.dados_sensiveis"];
    criar_usuario_teste(&pool, a.empresa, "rh@x.com", SENHA, &rh, None).await;
    criar_usuario_teste(&pool, a.empresa, "rhs@x.com", SENHA, &tudo, None).await;
    let sem = login(&a.app, "rh@x.com", SENHA).await;
    let com = login(&a.app, "rhs@x.com", SENHA).await;
    let c = colaborador(&a, a.matriz).await;

    let (s, v) = enviar_pdf_colaborador(&a, &sem, c).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    let (s, v) = enviar_pdf_colaborador(&a, &com, c).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["entidade"], "colaborador");
    let id = v["id"].as_str().unwrap().to_owned();
    let filial: Option<Uuid> = sqlx::query_scalar("SELECT filial_id FROM documento WHERE id = $1")
        .bind(id.parse::<Uuid>().unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(filial, None);
    assert_eq!(auditados(&pool, "criar", Some("documento")).await, 1);

    let lista = format!("/documentos?entidade=colaborador&entidade_id={c}");
    let conteudo = format!("/documentos/{id}/conteudo");
    let (s, _) = chamar(&a.app, Method::GET, &lista, Some(&sem), None, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = bruto(&a.app, Method::GET, &conteudo, &sem, None, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = chamar(
        &a.app,
        Method::DELETE,
        &format!("/documentos/{id}"),
        Some(&sem),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(auditados(&pool, "baixar", None).await, 0);

    assert_eq!(auditados(&pool, "ver_sensivel", None).await, 0);
    let (s, l) = chamar(&a.app, Method::GET, &lista, Some(&com), None, None).await;
    assert_eq!(s, StatusCode::OK, "{l}");
    assert_eq!(l.as_array().unwrap().len(), 1);
    // Listar documentos de colaborador e ver dado sensivel: auditado, sem nome de arquivo.
    let (id_aud, depois): (String, Value) = sqlx::query_as(
        "SELECT entidade_id, depois FROM auditoria \
         WHERE acao = 'ver_sensivel' AND entidade = 'colaborador'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (id_aud, depois.clone()),
        (c.to_string(), json!({"documentos": 1}))
    );
    assert!(!depois.to_string().contains("contrato"), "{depois}");
    let (s, _, corpo) = bruto(&a.app, Method::GET, &conteudo, &com, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(corpo, PDF);
    assert_eq!(auditados(&pool, "baixar", Some("documento")).await, 1);
    let depois: Value = sqlx::query_scalar(
        "SELECT depois FROM auditoria WHERE acao = 'baixar' AND entidade = 'documento'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(depois["entidade"], "colaborador");
    assert_eq!(depois["entidade_id"], c.to_string());
    assert_eq!(depois["sha256"], hex::encode(Sha256::digest(PDF)));

    let (s, _) = chamar(
        &a.app,
        Method::DELETE,
        &format!("/documentos/{id}"),
        Some(&com),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(auditados(&pool, "excluir", Some("documento")).await, 1);
    // LGPD: nome do arquivo e tipo do documento de colaborador ficam fora da auditoria
    // (tipo "contrato", arquivo "contrato.pdf").
    let trilha: String = sqlx::query_scalar(
        "SELECT string_agg(coalesce(antes::text, '') || coalesce(depois::text, ''), ' ') \
         FROM auditoria WHERE entidade = 'documento'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(trilha.contains(&c.to_string()), "{trilha}");
    assert!(!trilha.contains("contrato"), "{trilha}");
}

#[sqlx::test]
async fn documento_colaborador_outra_filial_404(pool: PgPool) {
    let a = ambiente(&pool).await;
    let tudo = ["rh.ver", "rh.editar", "rh.dados_sensiveis"];
    criar_usuario_teste(&pool, a.empresa, "rhs@x.com", SENHA, &tudo, None).await;
    // RH so da matriz, com sensiveis (sempre global).
    let rh1 = criar_usuario_teste(
        &pool,
        a.empresa,
        "rh1@x.com",
        SENHA,
        &["rh.ver", "rh.editar"],
        Some(a.matriz),
    )
    .await;
    adicionar_atribuicao(&pool, a.empresa, rh1, &["rh.dados_sensiveis"], None).await;
    let com = login(&a.app, "rhs@x.com", SENHA).await;
    let t1 = login(&a.app, "rh1@x.com", SENHA).await;
    let c2 = colaborador(&a, a.filial2).await;
    let (s, v) = enviar_pdf_colaborador(&a, &com, c2).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let id = v["id"].as_str().unwrap().to_owned();

    let (s, _) = enviar_pdf_colaborador(&a, &t1, c2).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let lista = format!("/documentos?entidade=colaborador&entidade_id={c2}");
    let (s, _) = chamar(&a.app, Method::GET, &lista, Some(&t1), None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = bruto(
        &a.app,
        Method::GET,
        &format!("/documentos/{id}/conteudo"),
        &t1,
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = chamar(
        &a.app,
        Method::DELETE,
        &format!("/documentos/{id}"),
        Some(&t1),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(auditados(&pool, "baixar", None).await, 0);
    assert_eq!(auditados(&pool, "excluir", None).await, 0);

    // Na propria filial, rh1 envia e lista.
    let c1 = colaborador(&a, a.matriz).await;
    let (s, v) = enviar_pdf_colaborador(&a, &t1, c1).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (s, l) = chamar(
        &a.app,
        Method::GET,
        &format!("/documentos?entidade=colaborador&entidade_id={c1}"),
        Some(&t1),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(l.as_array().unwrap().len(), 1);
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const FOTO: usize = 2 * 1024 * 1024;

async fn produto(pool: &PgPool, empresa: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, 'P1', 'Produto', 'UN', 'nenhum') RETURNING id",
    )
    .bind(empresa)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn enviar_foto(a: &Amb, token: &str, p: Uuid, bytes: &[u8]) -> (StatusCode, Value) {
    let p = p.to_string();
    enviar(
        a,
        token,
        None,
        &[
            ("entidade", "produto"),
            ("entidade_id", &p),
            ("tipo", "foto"),
        ],
        Some(("foto.png", "image/png", bytes)),
    )
    .await
}

#[sqlx::test]
async fn foto_so_imagem(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = produto(&pool, a.empresa).await;
    // O content-type e o nome do cliente nao valem: PDF chamado de PNG e recusado.
    let (s, v) = enviar_foto(&a, &a.admin, p, PDF).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "arquivo");
    let xml = b"<?xml version=\"1.0\"?><svg/>";
    let (s, v) = enviar_foto(&a, &a.admin, p, xml).await;
    assert_eq!(
        (s, v["campo"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("arquivo"))
    );
    let ps = p.to_string();
    for (extra, campo) in [
        (vec![("tipo", "certidao")], "tipo"),
        (
            vec![("tipo", "foto"), ("validade", "2027-01-31")],
            "validade",
        ),
    ] {
        let campos: Vec<_> = [("entidade", "produto"), ("entidade_id", ps.as_str())]
            .into_iter()
            .chain(extra)
            .collect();
        let (s, v) = enviar(
            &a,
            &a.admin,
            None,
            &campos,
            Some(("f.png", "image/png", PNG)),
        )
        .await;
        assert_eq!(
            (s, v["campo"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(campo))
        );
    }
    // JPEG passa.
    let (s, v) = enviar_foto(&a, &a.admin, p, b"\xFF\xD8\xFF\xE0\0\x10JFIF").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["content_type"], "image/jpeg");
    assert_eq!(v["entidade"], "produto");
    assert_eq!(auditados(&pool, "criar", Some("documento")).await, 1);
}

#[sqlx::test]
async fn foto_2mb(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = produto(&pool, a.empresa).await;
    let mut grande = PNG.to_vec();
    grande.resize(FOTO + 1, 0);
    let (s, v) = enviar_foto(&a, &a.admin, p, &grande).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE, "{v}");
    assert_eq!(v["codigo"], "ARQUIVO_GRANDE_DEMAIS");
    grande.truncate(FOTO);
    let (s, v) = enviar_foto(&a, &a.admin, p, &grande).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["tamanho"], FOTO);
    // O banco tambem recusa foto fora da regra.
    let r = sqlx::query("UPDATE documento SET tamanho = $1 WHERE entidade = 'produto'")
        .bind(i64::try_from(FOTO + 1).unwrap())
        .execute(&pool)
        .await;
    assert!(r.is_err());
}

#[sqlx::test]
async fn nova_foto_substitui(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = produto(&pool, a.empresa).await;
    let (s, v) = enviar_foto(&a, &a.admin, p, PNG).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let primeira: Uuid = v["id"].as_str().unwrap().parse().unwrap();
    let mut outra = PNG.to_vec();
    outra.push(1);
    let (s, v) = enviar_foto(&a, &a.admin, p, &outra).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let segunda = v["id"].as_str().unwrap();
    let (removido_em, removido_por): (Option<chrono::DateTime<chrono::Utc>>, Option<Uuid>) =
        sqlx::query_as("SELECT removido_em, removido_por FROM documento WHERE id = $1")
            .bind(primeira)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(removido_em.is_some() && removido_por.is_some());
    assert_eq!(auditados(&pool, "criar", Some("documento")).await, 2);
    assert_eq!(auditados(&pool, "excluir", Some("documento")).await, 1);
    let (entidade_id, antes, depois): (String, Value, Value) = sqlx::query_as(
        "SELECT entidade_id, antes, depois FROM auditoria \
         WHERE acao = 'excluir' AND entidade = 'documento'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(entidade_id, primeira.to_string());
    assert_eq!(antes["entidade"], "produto");
    assert_eq!(antes["sha256"], hex::encode(Sha256::digest(PNG)));
    assert_eq!(depois["removido_por"], removido_por.unwrap().to_string());
    let uri = format!("/documentos?entidade=produto&entidade_id={p}");
    let (s, l) = chamar(&a.app, Method::GET, &uri, Some(&a.admin), None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(l.as_array().unwrap().len(), 1);
    assert_eq!(l[0]["id"], segunda);
    // Uma ativa por produto tambem no banco.
    let r =
        sqlx::query("UPDATE documento SET removido_em = NULL, removido_por = NULL WHERE id = $1")
            .bind(primeira)
            .execute(&pool)
            .await;
    assert!(r.is_err());
}

#[sqlx::test]
async fn foto_permissoes(pool: PgPool) {
    let a = ambiente(&pool).await;
    let p = produto(&pool, a.empresa).await;
    // produto.ver sem produto.editar: ve, nao envia nem remove.
    let (s, _) = enviar_foto(&a, &a.estoquista, p, PNG).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v) = enviar_foto(&a, &a.admin, p, PNG).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let id = v["id"].as_str().unwrap().to_owned();
    let lista = format!("/documentos?entidade=produto&entidade_id={p}");
    let (s, l) = chamar(
        &a.app,
        Method::GET,
        &lista,
        Some(&a.estoquista),
        Some(a.matriz),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{l}");
    assert_eq!(l[0]["id"], id.as_str());
    let (s, _, corpo) = bruto(
        &a.app,
        Method::GET,
        &format!("/documentos/{id}/conteudo"),
        &a.estoquista,
        Some(a.matriz),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(corpo, PNG);
    let uri = format!("/documentos/{id}");
    let (s, _) = chamar(
        &a.app,
        Method::DELETE,
        &uri,
        Some(&a.estoquista),
        Some(a.matriz),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Sem filial nem atribuicao global, o estoquista nao tem produto.ver.
    let (s, _) = chamar(&a.app, Method::GET, &lista, Some(&a.estoquista), None, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Produto de outra empresa nao existe.
    let (outra, _) = criar_empresa_teste(&pool, "45723174000110").await;
    criar_usuario_teste(
        &pool,
        outra,
        "o@y.com",
        SENHA,
        &["produto.ver", "produto.editar"],
        None,
    )
    .await;
    let t = comum::login_em(&a.app, "45723174000110", "o@y.com", SENHA).await;
    let (s, _) = enviar_foto(&a, &t, p, PNG).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = chamar(&a.app, Method::GET, &lista, Some(&t), None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = chamar(&a.app, Method::DELETE, &uri, Some(&t), None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Quem edita remove; auditado.
    let (s, _) = chamar(&a.app, Method::DELETE, &uri, Some(&a.admin), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(auditados(&pool, "excluir", Some("documento")).await, 1);
    let (s, l) = chamar(&a.app, Method::GET, &lista, Some(&a.admin), None, None).await;
    assert_eq!((s, l), (StatusCode::OK, json!([])));
}
