#![allow(dead_code)] // cada binario de teste usa um subconjunto

pub mod transferencias;

use app::AppWindow;
use slint::ComponentHandle;
use sqlx::PgPool;
use std::{net::SocketAddr, time::Duration, time::Instant};
use uuid::Uuid;

/// Sobe a API real em processo numa porta livre; devolve a URL base.
pub async fn subir_api(pool: PgPool) -> String {
    subir(api::estado::Estado::novo(pool)).await
}

/// Como `subir_api`, com `API_CHAVE_2FA` configurada (2FA disponivel).
pub async fn subir_api_2fa(pool: PgPool) -> String {
    let chave = api::auth::cifra::Chave2fa::de_hex(&"7a".repeat(32)).unwrap();
    subir(api::estado::Estado {
        chave_2fa: Some(std::sync::Arc::new(chave)),
        ..api::estado::Estado::novo(pool)
    })
    .await
}

async fn subir(estado: api::estado::Estado) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let api = api::app(estado);
    tokio::spawn(async move {
        axum::serve(
            listener,
            api.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    url
}

/// Roda o laco de eventos ate `pronto` (ou falha apos 10 s).
pub fn esperar(j: &AppWindow, pronto: impl Fn(&AppWindow) -> bool + 'static) {
    let fraca = j.as_weak();
    let inicio = Instant::now();
    let t = slint::Timer::default();
    t.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(10),
        move || {
            let j = fraca.unwrap();
            assert!(inicio.elapsed() < Duration::from_secs(10), "tempo esgotado");
            if pronto(&j) {
                slint::quit_event_loop().unwrap();
            }
        },
    );
    slint::run_event_loop().unwrap();
}

/// Roda o laco de eventos por `ms` (deixa respostas pendentes chegarem).
pub fn esperar_ms(j: &AppWindow, ms: u64) {
    let fim = Instant::now() + Duration::from_millis(ms);
    esperar(j, move |_| Instant::now() >= fim);
}

/// CNPJ da empresa dos testes (`criar_empresa_teste`).
pub const CNPJ: &str = "11222333000181";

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

/// CPF valido e unico no processo (DVs calculados).
fn cpf_unico() -> String {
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

/// Cria a janela e fixa o idioma-fonte (pt-BR): os testes nao dependem do LANG do host.
/// Chame depois de iniciar o backend de testes.
pub fn nova_janela() -> AppWindow {
    let j = AppWindow::new().unwrap();
    slint::select_bundled_translation("").unwrap();
    j
}

/// Homologa o fornecedor (nasce `em_homologacao`; nota de entrada exige `ativo`).
pub async fn homologar(c: &app::cliente::Cliente, fornecedor: Uuid) {
    use dominio::fornecedores::{SituacaoEntrada, SituacaoFornecedor};
    c.mudar_situacao(
        fornecedor,
        &SituacaoEntrada {
            situacao: SituacaoFornecedor::Ativo,
            motivo: None,
        },
    )
    .await
    .unwrap();
}

/// Conferencia padrao das notas de entrada dos testes (emissao 2026-12-01): recebida na
/// emissao, conforme e sem avaria.
pub fn conferencia() -> dominio::fornecedores::ConferenciaEntrada {
    dominio::fornecedores::ConferenciaEntrada {
        data_prevista: None,
        data_recebida: "2026-12-01".parse().unwrap(),
        quantidade_conforme: true,
        sem_avaria: true,
        observacao: None,
    }
}
