mod comum;

use std::sync::Arc;

use api::{
    app,
    auth::{cifra::Chave2fa, totp},
    estado::Estado,
};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use comum::{CNPJ_TESTE, auditados, chamar, criar_empresa_teste, criar_usuario_teste, login};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const ADMIN: &str = "admin@exemplo.com";
const ANA: &str = "ana@exemplo.com";
const SENHA: &str = "senha-forte-123";

fn com_chave(pool: &PgPool) -> Router {
    app(Estado {
        chave_2fa: Some(Arc::new(Chave2fa::de_hex(&"7a".repeat(32)).unwrap())),
        ..Estado::novo(pool.clone())
    })
}

/// Admin com `usuario.gerenciar` global e Ana com `produto.ver` global.
async fn preparar(pool: &PgPool) -> (Router, Uuid) {
    let (empresa, _) = criar_empresa_teste(pool, CNPJ_TESTE).await;
    criar_usuario_teste(pool, empresa, ADMIN, SENHA, &["usuario.gerenciar"], None).await;
    let ana = criar_usuario_teste(pool, empresa, ANA, SENHA, &["produto.ver"], None).await;
    (com_chave(pool), ana)
}

/// Decodifica base32 (RFC 4648, sem `=`) por conta propria, sem usar a API.
fn de_base32(s: &str) -> Vec<u8> {
    let (mut acc, mut bits, mut saida) = (0u32, 0u32, Vec::new());
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'2'..=b'7' => c - b'2' + 26,
            _ => panic!("base32 invalido: {s}"),
        };
        acc = (acc << 5) | u32::from(v);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            saida.push(u8::try_from((acc >> bits) & 0xff).unwrap());
        }
    }
    saida
}

async fn post(a: &Router, uri: &str, token: Option<&str>, corpo: Value) -> (StatusCode, Value) {
    chamar(a, Method::POST, uri, token, None, Some(corpo)).await
}

async fn entrar(a: &Router, email: &str, senha: &str) -> (StatusCode, Value) {
    post(
        a,
        "/auth/login",
        None,
        json!({"cnpj": CNPJ_TESTE, "email": email, "senha": senha}),
    )
    .await
}

/// Login de quem tem 2FA: 202 com o desafio (e nada de token).
async fn desafio(a: &Router) -> String {
    let (s, v) = entrar(a, ANA, SENHA).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    assert!(v.get("token").is_none(), "{v}");
    v["desafio"].as_str().unwrap().to_owned()
}

async fn segundo_fator(a: &Router, desafio: &str, codigo: &str) -> (StatusCode, Value) {
    post(
        a,
        "/auth/2fa",
        None,
        json!({"desafio": desafio, "codigo": codigo}),
    )
    .await
}

/// Codigo de 6 digitos que nao e o de nenhum passo perto de agora.
fn codigo_errado(segredo: &[u8]) -> &'static str {
    let p = totp::passo_atual();
    let janela: Vec<String> = (p - 2..=p + 2).map(|x| totp::codigo(segredo, x)).collect();
    ["000000", "111111", "222222"]
        .into_iter()
        .find(|c| !janela.iter().any(|j| j == c))
        .unwrap()
}

struct Ativado {
    segredo: Vec<u8>,
    segredo_base32: String,
    recuperacao: Vec<String>,
}

/// Ana ativa o 2FA: iniciar -> confirmar com o codigo calculado aqui.
async fn ativar(a: &Router, token: &str) -> Ativado {
    let (s, v) = post(a, "/auth/2fa/iniciar", Some(token), json!({"senha": SENHA})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let segredo_base32 = v["segredo"].as_str().unwrap().to_owned();
    let uri = v["uri"].as_str().unwrap();
    assert!(uri.starts_with("otpauth://totp/"), "{uri}");
    assert!(uri.contains(&format!("secret={segredo_base32}")), "{uri}");
    let segredo = de_base32(&segredo_base32);
    assert_eq!(segredo.len(), 20);
    let codigo = totp::codigo(&segredo, totp::passo_atual());
    let (s, v) = post(
        a,
        "/auth/2fa/confirmar",
        Some(token),
        json!({"codigo": codigo}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let recuperacao: Vec<String> = v["codigos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(recuperacao.len(), 8);
    Ativado {
        segredo,
        segredo_base32,
        recuperacao,
    }
}

/// Esquece o ultimo passo aceito: o teste pode usar o codigo do passo atual de novo.
async fn esquecer_passo(pool: &PgPool, usuario: Uuid) {
    sqlx::query("UPDATE usuario SET totp_ultimo_passo = NULL WHERE id = $1")
        .bind(usuario)
        .execute(pool)
        .await
        .unwrap();
}

fn codigo_agora(at: &Ativado) -> String {
    totp::codigo(&at.segredo, totp::passo_atual())
}

/// Linhas de auditoria cujo texto contem `trecho`.
async fn auditoria_contem(pool: &PgPool, trecho: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM auditoria a WHERE strpos(a::text, $1) > 0")
        .bind(trecho)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn eu(a: &Router, token: &str) -> (StatusCode, Value) {
    chamar(a, Method::GET, "/auth/eu", Some(token), None, None).await
}

#[sqlx::test(migrations = "./migrations")]
async fn ativar_e_entrar(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    assert_eq!(eu(&a, &t).await.1["dois_fatores"], false);
    let at = ativar(&a, &t).await;
    assert_eq!(eu(&a, &t).await.1["dois_fatores"], true);
    // Ja ativo: iniciar de novo nao troca o segredo.
    let (s, v) = post(&a, "/auth/2fa/iniciar", Some(&t), json!({"senha": SENHA})).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");

    esquecer_passo(&pool, ana).await;
    let d = desafio(&a).await;
    // O desafio nao e um token de sessao.
    assert_eq!(eu(&a, &d).await.0, StatusCode::UNAUTHORIZED);
    let (s, v) = segundo_fator(&a, &d, &codigo_agora(&at)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let sessao = v["token"].as_str().unwrap();
    assert_eq!(eu(&a, sessao).await.0, StatusCode::OK);

    assert_eq!(auditados(&pool, "iniciar_2fa", Some("usuario")).await, 1);
    assert_eq!(auditados(&pool, "ativar_2fa", Some("usuario")).await, 1);
    assert_eq!(auditados(&pool, "login_desafio", Some("usuario")).await, 1);
    let metodo: Value = sqlx::query_scalar(
        "SELECT depois FROM auditoria WHERE acao = 'login' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(metodo["dois_fatores"], "totp", "{metodo}");
    // Nunca o segredo, os codigos nem o desafio na trilha.
    let mut trechos = vec![
        at.segredo_base32.clone(),
        d.clone(),
        hex::encode(&at.segredo),
    ];
    for c in &at.recuperacao {
        trechos.push(c.clone());
        trechos.push(c.replace('-', ""));
    }
    for trecho in &trechos {
        assert_eq!(auditoria_contem(&pool, trecho).await, 0, "{trecho}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn codigo_reusado_recusado(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    let at = ativar(&a, &t).await;
    // O codigo da confirmacao ja foi usado: nao vale para entrar.
    let confirmado = codigo_agora(&at);
    let d = desafio(&a).await;
    let (s, v) = segundo_fator(&a, &d, &confirmado).await;
    // Se o passo virou no meio, o codigo agora e de um passo anterior ao usado: recusa igual.
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    assert_eq!(v["codigo"], "CREDENCIAIS_INVALIDAS");
    assert_eq!(v["campo"], "codigo");

    esquecer_passo(&pool, ana).await;
    let codigo = codigo_agora(&at);
    let (s, v) = segundo_fator(&a, &d, &codigo).await;
    assert_eq!(
        s,
        StatusCode::OK,
        "o desafio sobrevive a um codigo errado: {v}"
    );
    let d2 = desafio(&a).await;
    let (s, v) = segundo_fator(&a, &d2, &codigo).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "mesmo codigo na janela: {v}");
    assert_eq!(v["campo"], "codigo");
    assert_eq!(
        auditados(&pool, "login_2fa_falha", Some("usuario")).await,
        2
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn recuperacao_uso_unico(pool: PgPool) {
    let (a, _) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    let at = ativar(&a, &t).await;
    let d = desafio(&a).await;
    // Minusculas e sem hifens valem.
    let digitado = at.recuperacao[0].replace('-', "").to_lowercase();
    let (s, v) = segundo_fator(&a, &d, &digitado).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let d = desafio(&a).await;
    let (s, v) = segundo_fator(&a, &d, &at.recuperacao[0]).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "usado uma vez some: {v}");
    let (s, v) = segundo_fator(&a, &d, &at.recuperacao[1]).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        auditados(&pool, "recuperacao_usada", Some("usuario")).await,
        2
    );
    let restantes: Value = sqlx::query_scalar(
        "SELECT depois FROM auditoria WHERE acao = 'recuperacao_usada' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(restantes["restantes"], 6, "{restantes}");
    for c in &at.recuperacao {
        assert_eq!(auditoria_contem(&pool, c).await, 0);
        assert_eq!(auditoria_contem(&pool, &c.replace('-', "")).await, 0);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn desafio_expirado_ou_reusado(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    let at = ativar(&a, &t).await;
    esquecer_passo(&pool, ana).await;

    // Reusado: o mesmo desafio nao abre duas sessoes, nem com outro codigo valido.
    let d = desafio(&a).await;
    let (s, _) = segundo_fator(&a, &d, &codigo_agora(&at)).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = segundo_fator(&a, &d, &at.recuperacao[0]).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    assert_eq!(v["codigo"], "NAO_AUTENTICADO");

    // Expirado.
    esquecer_passo(&pool, ana).await;
    let d = desafio(&a).await;
    sqlx::query("UPDATE desafio_2fa SET expira_em = now() - interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = segundo_fator(&a, &d, &codigo_agora(&at)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    assert_eq!(v["codigo"], "NAO_AUTENTICADO");

    // Inventado.
    let (s, v) = segundo_fator(&a, "nao-existe", &codigo_agora(&at)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    assert_eq!(v["codigo"], "NAO_AUTENTICADO");

    // Um desafio novo descarta os anteriores do usuario: nao se acumulam.
    let d1 = desafio(&a).await;
    let d2 = desafio(&a).await;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM desafio_2fa WHERE usuario_id = $1")
        .bind(ana)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
    let (s, _) = segundo_fator(&a, &d1, &codigo_agora(&at)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "o anterior caiu");
    let (s, v) = segundo_fator(&a, &d2, &codigo_agora(&at)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // A recuperacao tentada no desafio ja usado nao foi gasta.
    let usados: i64 =
        sqlx::query_scalar("SELECT count(*) FROM recuperacao_2fa WHERE usado_em IS NOT NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(usados, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn codigo_errado_conta_no_bloqueio(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    let at = ativar(&a, &t).await;
    esquecer_passo(&pool, ana).await;
    // 3 erros num desafio e 2 noutro: a senha certa no meio NAO zera o contador.
    let d = desafio(&a).await;
    for _ in 0..3 {
        let (s, _) = segundo_fator(&a, &d, "AAAA-BBBB-CCCC-DDDD").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
    let d = desafio(&a).await;
    for _ in 0..2 {
        let (s, _) = segundo_fator(&a, &d, "AAAA-BBBB-CCCC-DDDD").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
    // Bloqueado: nem o codigo certo termina o login, nem a senha abre outro desafio.
    let (s, v) = segundo_fator(&a, &d, &codigo_agora(&at)).await;
    assert_eq!(s, StatusCode::LOCKED, "{v}");
    let (s, v) = entrar(&a, ANA, SENHA).await;
    assert_eq!(s, StatusCode::LOCKED, "{v}");
    let bloqueou: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auditoria WHERE acao = 'login_2fa_falha' \
         AND (depois->>'bloqueou')::bool",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(bloqueou, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_chave_indisponivel(pool: PgPool) {
    let (a, _) = preparar(&pool).await;
    let sem_chave = app(Estado::novo(pool.clone()));
    let t = login(&sem_chave, ANA, SENHA).await;
    let (s, v) = post(
        &sem_chave,
        "/auth/2fa/iniciar",
        Some(&t),
        json!({"senha": SENHA}),
    )
    .await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    assert_eq!(v["codigo"], "INDISPONIVEL");
    // 2FA ativado com a chave; o servidor sem chave nao deixa entrar so com a senha.
    ativar(&a, &t).await;
    let (s, v) = entrar(&sem_chave, ANA, SENHA).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    assert_eq!(v["codigo"], "INDISPONIVEL");
    assert!(v.get("token").is_none() && v.get("desafio").is_none());
    // Chave trocada: o segredo nao decifra, e o login nao passa.
    let outra = app(Estado {
        chave_2fa: Some(Arc::new(Chave2fa::de_hex(&"11".repeat(32)).unwrap())),
        ..Estado::novo(pool.clone())
    });
    let (s, v) = entrar(&outra, ANA, SENHA).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    let d = v["desafio"].as_str().unwrap();
    let (s, v) = segundo_fator(&outra, d, "123456").await;
    // Configuracao, nao erro do usuario: 503 visivel ao administrador, sem contar falha.
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    assert_eq!(v["codigo"], "INDISPONIVEL");
    let falhas: i32 = sqlx::query_scalar("SELECT tentativas_falhas FROM usuario WHERE email = $1")
        .bind(ANA)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(falhas, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn iniciar_exige_senha(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    let (s, v) = post(&a, "/auth/2fa/iniciar", Some(&t), json!({})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "sem senha: {v}");
    let (s, v) = post(
        &a,
        "/auth/2fa/iniciar",
        Some(&t),
        json!({"senha": "errada-errada"}),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "senha");
    let (falhas, pendente): (i32, bool) = sqlx::query_as(
        "SELECT tentativas_falhas, totp_segredo IS NOT NULL FROM usuario WHERE id = $1",
    )
    .bind(ana)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (falhas, pendente),
        (1, false),
        "conta no bloqueio e nada gravado"
    );
    assert_eq!(
        auditados(&pool, "iniciar_2fa_falha", Some("usuario")).await,
        1
    );
    assert_eq!(auditados(&pool, "iniciar_2fa", Some("usuario")).await, 0);
    assert_eq!(auditoria_contem(&pool, "errada-errada").await, 0);
    // Mais 4 erros bloqueiam: nem a senha certa inicia agora.
    for _ in 0..4 {
        post(
            &a,
            "/auth/2fa/iniciar",
            Some(&t),
            json!({"senha": "errada-errada"}),
        )
        .await;
    }
    let (s, v) = post(&a, "/auth/2fa/iniciar", Some(&t), json!({"senha": SENHA})).await;
    assert_eq!(s, StatusCode::LOCKED, "{v}");
}

#[sqlx::test(migrations = "./migrations")]
async fn admin_remove_2fa(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let admin = login(&a, ADMIN, SENHA).await;
    let t = login(&a, ANA, SENHA).await;
    let remover = |id: Uuid| format!("/usuarios/{id}/2fa/remover");
    let (s, v) = post(&a, &remover(ana), Some(&admin), json!({})).await;
    assert_eq!(s, StatusCode::CONFLICT, "sem 2FA: {v}");
    ativar(&a, &t).await;
    let (s, v) = chamar(&a, Method::GET, "/usuarios", Some(&admin), None, None).await;
    assert_eq!(s, StatusCode::OK);
    let linha = v
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["email"] == ANA)
        .unwrap();
    assert_eq!(linha["dois_fatores"], true);

    // Redefinir a senha NAO tira o 2FA.
    let (s, v) = post(
        &a,
        &format!("/usuarios/{ana}/senha"),
        Some(&admin),
        json!({"senha": "temporaria-789"}),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let (s, v) = entrar(&a, ANA, "temporaria-789").await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");

    // Sem permissao e a propria: recusadas.
    let (s, _) = post(&a, &remover(ana), Some(&t), json!({})).await;
    assert_eq!(
        s,
        StatusCode::UNAUTHORIZED,
        "a redefinicao revogou a sessao de Ana"
    );
    let admin_id: Uuid = sqlx::query_scalar("SELECT id FROM usuario WHERE email = $1")
        .bind(ADMIN)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (s, v) = post(&a, &remover(admin_id), Some(&admin), json!({})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "id");

    let (s, v) = post(&a, &remover(ana), Some(&admin), json!({})).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(auditados(&pool, "remover_2fa", Some("usuario")).await, 1);
    let (s, v) = entrar(&a, ANA, "temporaria-789").await;
    assert_eq!(s, StatusCode::OK, "sem 2FA, a senha basta: {v}");
    let codigos: i64 = sqlx::query_scalar("SELECT count(*) FROM recuperacao_2fa")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(codigos, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn remover_exige_permissao(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    ativar(&a, &t).await;
    let admin_id: Uuid = sqlx::query_scalar("SELECT id FROM usuario WHERE email = $1")
        .bind(ADMIN)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (s, v) = post(
        &a,
        &format!("/usuarios/{admin_id}/2fa/remover"),
        Some(&t),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    let ativo: bool =
        sqlx::query_scalar("SELECT totp_ativado_em IS NOT NULL FROM usuario WHERE id = $1")
            .bind(ana)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(ativo);
}

#[sqlx::test(migrations = "./migrations")]
async fn desativar_exige_senha(pool: PgPool) {
    let (a, _) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    let (s, _) = post(&a, "/auth/2fa/desativar", Some(&t), json!({"senha": SENHA})).await;
    assert_eq!(s, StatusCode::CONFLICT, "sem 2FA ativo");
    ativar(&a, &t).await;
    let (s, v) = post(
        &a,
        "/auth/2fa/desativar",
        Some(&t),
        json!({"senha": "errada-errada"}),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "senha");
    let falhas: i32 = sqlx::query_scalar("SELECT tentativas_falhas FROM usuario WHERE email = $1")
        .bind(ANA)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(falhas, 1, "senha errada conta no bloqueio");
    let (s, v) = post(&a, "/auth/2fa/desativar", Some(&t), json!({"senha": SENHA})).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(auditados(&pool, "desativar_2fa", Some("usuario")).await, 1);
    assert_eq!(
        auditados(&pool, "desativar_2fa_falha", Some("usuario")).await,
        1
    );
    assert_eq!(entrar(&a, ANA, SENHA).await.0, StatusCode::OK);
    assert_eq!(auditoria_contem(&pool, SENHA).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn troca_obrigatoria_depois_do_2fa(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    let at = ativar(&a, &t).await;
    esquecer_passo(&pool, ana).await;
    sqlx::query("UPDATE usuario SET trocar_senha = true WHERE id = $1")
        .bind(ana)
        .execute(&pool)
        .await
        .unwrap();
    let d = desafio(&a).await;
    let (s, v) = segundo_fator(&a, &d, &codigo_agora(&at)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let sessao = v["token"].as_str().unwrap();
    let (s, v) = chamar(&a, Method::GET, "/produtos", Some(sessao), None, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["codigo"], "SENHA_EXPIRADA");
    assert_eq!(eu(&a, sessao).await.1["trocar_senha"], true);
}

#[sqlx::test(migrations = "./migrations")]
async fn confirmar_errado_conta_no_bloqueio(pool: PgPool) {
    let (a, _) = preparar(&pool).await;
    let t = login(&a, ANA, SENHA).await;
    let (s, v) = post(&a, "/auth/2fa/iniciar", Some(&t), json!({"senha": SENHA})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let segredo = de_base32(v["segredo"].as_str().unwrap());
    let errado = codigo_errado(&segredo);
    for _ in 0..5 {
        let (s, v) = post(
            &a,
            "/auth/2fa/confirmar",
            Some(&t),
            json!({"codigo": errado}),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert_eq!(v["campo"], "codigo");
    }
    let certo = totp::codigo(&segredo, totp::passo_atual());
    let (s, v) = post(
        &a,
        "/auth/2fa/confirmar",
        Some(&t),
        json!({"codigo": certo}),
    )
    .await;
    assert_eq!(s, StatusCode::LOCKED, "{v}");
    assert_eq!(entrar(&a, ANA, SENHA).await.0, StatusCode::LOCKED);
    assert_eq!(
        auditados(&pool, "confirmar_2fa_falha", Some("usuario")).await,
        5
    );
    let ativo: bool =
        sqlx::query_scalar("SELECT totp_ativado_em IS NOT NULL FROM usuario WHERE email = $1")
            .bind(ANA)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!ativo);
}

#[sqlx::test(migrations = "./migrations")]
async fn senha_trocada_derruba_desafio(pool: PgPool) {
    let (a, ana) = preparar(&pool).await;
    let admin = login(&a, ADMIN, SENHA).await;
    let t = login(&a, ANA, SENHA).await;
    let at = ativar(&a, &t).await;
    esquecer_passo(&pool, ana).await;

    // Troca da propria senha: o desafio emitido antes cai.
    let d = desafio(&a).await;
    let (s, v) = post(
        &a,
        "/auth/senha",
        Some(&t),
        json!({"atual": SENHA, "nova": "outra-senha-456"}),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let (s, v) = segundo_fator(&a, &d, &codigo_agora(&at)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    assert_eq!(v["codigo"], "NAO_AUTENTICADO");

    // Redefinicao pelo administrador: idem.
    let (s, v) = entrar(&a, ANA, "outra-senha-456").await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    let d = v["desafio"].as_str().unwrap().to_owned();
    let (s, v) = post(
        &a,
        &format!("/usuarios/{ana}/senha"),
        Some(&admin),
        json!({"senha": "temporaria-789"}),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let (s, v) = segundo_fator(&a, &d, &codigo_agora(&at)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    assert_eq!(v["codigo"], "NAO_AUTENTICADO");
}

#[sqlx::test(migrations = "./migrations")]
async fn remover_de_outra_empresa(pool: PgPool) {
    let (a, _) = preparar(&pool).await;
    let admin = login(&a, ADMIN, SENHA).await;
    let (empresa_b, _) = criar_empresa_teste(&pool, "45723174000110").await;
    let bia = criar_usuario_teste(&pool, empresa_b, "bia@b.com", SENHA, &[], None).await;
    sqlx::query(
        "UPDATE usuario SET totp_segredo = '\\x00'::bytea, totp_nonce = decode(repeat('00', 24), 'hex'), \
           totp_ativado_em = now() WHERE id = $1",
    )
    .bind(bia)
    .execute(&pool)
    .await
    .unwrap();
    let (s, v) = post(
        &a,
        &format!("/usuarios/{bia}/2fa/remover"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    let ativo: bool =
        sqlx::query_scalar("SELECT totp_ativado_em IS NOT NULL FROM usuario WHERE id = $1")
            .bind(bia)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(ativo);
    assert_eq!(auditados(&pool, "remover_2fa", None).await, 0);
}
