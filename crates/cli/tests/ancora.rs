use api::{
    auditoria::{self, Evento},
    db::tenant::Contexto,
};
use cli::ancora::{Ancora, ancorar, verificar_ancoras};
use cli::{NovaEmpresa, criar_empresa};
use sqlx::PgPool;
use std::process::{Command, Output};
use uuid::Uuid;

const CHAVE: &[u8] = &[7; 32];
const CHAVE_HEX: &str = "0707070707070707070707070707070707070707070707070707070707070707";

fn dados(cnpj: &str) -> NovaEmpresa {
    NovaEmpresa {
        razao_social: "Acme Ltda".into(),
        nome_fantasia: "Acme".into(),
        cnpj: cnpj.into(),
        regime: "simples".into(),
        admin_nome: "Admin".into(),
        admin_cpf: "11144477735".into(),
        admin_email: "admin@acme.com".into(),
        admin_senha: "senha-bem-longa".into(),
    }
}

/// Empresa com `1 + extras` linhas de auditoria.
async fn empresa(pool: &PgPool, cnpj: &str, extras: usize) -> Uuid {
    let id = criar_empresa(pool, dados(cnpj)).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    for i in 0..extras {
        auditoria::registrar(
            &mut tx,
            &Contexto {
                empresa_id: id,
                usuario_id: None,
            },
            Evento {
                acao: "editar",
                entidade: "empresa",
                entidade_id: id.to_string(),
                antes: None,
                depois: Some(serde_json::json!({ "i": i })),
                filial_id: None,
                ip: None,
            },
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    id
}

fn texto(ancoras: &[Ancora]) -> String {
    ancoras
        .iter()
        .map(|a| serde_json::to_string(a).unwrap() + "\n")
        .collect()
}

/// Erros de verificacao, um por linha do arquivo.
async fn erros(pool: &PgPool, chave: &[u8], arquivo: &str) -> Vec<Option<String>> {
    verificar_ancoras(pool, chave, arquivo)
        .await
        .unwrap()
        .into_iter()
        .map(|(_, r)| r.err())
        .collect()
}

async fn ids(pool: &PgPool, empresa: Uuid) -> Vec<i64> {
    sqlx::query_scalar("SELECT id FROM auditoria WHERE empresa_id = $1 ORDER BY id")
        .bind(empresa)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// Roda o binario contra o banco deste teste.
async fn cli(pool: &PgPool, chave: &str, args: &[&str]) -> Output {
    let banco: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(pool)
        .await
        .unwrap();
    let url = std::env::var("DATABASE_URL").unwrap();
    let (base, _) = url.rsplit_once('/').unwrap();
    Command::new(env!("CARGO_BIN_EXE_estoque-cli"))
        .args(args)
        .env("DATABASE_URL", format!("{base}/{banco}"))
        .env("AUDITORIA_CHAVE_ANCORA", chave)
        .output()
        .unwrap()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn ancora_valida(pool: PgPool) {
    let a = empresa(&pool, "11222333000181", 2).await;
    let b = empresa(&pool, "45723174000110", 0).await;
    let saida = cli(&pool, CHAVE_HEX, &["ancorar"]).await;
    assert!(saida.status.success(), "{saida:?}");
    let stdout = String::from_utf8(saida.stdout).unwrap();
    let ancoras: Vec<Ancora> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(ancoras.len(), 2);
    let de = |e: Uuid| ancoras.iter().find(|x| x.empresa_id == e).unwrap();
    assert_eq!(de(a).auditoria_id, ids(&pool, a).await.last().copied());
    assert_eq!(de(b).auditoria_id, ids(&pool, b).await.last().copied());
    assert_eq!(de(a).cnpj, "11222333000181");
    assert!(!stdout.contains(CHAVE_HEX));

    // A trilha continua crescendo depois da ancora: ela continua valida.
    empresa(&pool, "06990590000123", 1).await;
    let arquivo =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ancora-{a}.jsonl"));
    std::fs::write(&arquivo, &stdout).unwrap();
    let saida = cli(
        &pool,
        CHAVE_HEX,
        &["verificar-ancora", arquivo.to_str().unwrap()],
    )
    .await;
    std::fs::remove_file(&arquivo).unwrap();
    assert!(saida.status.success(), "{saida:?}");
    let stdout = String::from_utf8(saida.stdout).unwrap();
    assert_eq!(stdout.matches("OK").count(), 2, "{stdout}");
}

#[sqlx::test(migrations = "../api/migrations")]
async fn hash_adulterado_antes_da_ancora(pool: PgPool) {
    let a = empresa(&pool, "11222333000181", 3).await;
    let b = empresa(&pool, "45723174000110", 1).await;
    let arquivo = texto(&ancorar(&pool, CHAVE).await.unwrap());
    // Superusuario: a aplicacao nao tem UPDATE na auditoria; aqui simula quem tem acesso ao banco.
    let anterior = ids(&pool, a).await[1];
    sqlx::query("UPDATE auditoria SET hash = sha256(hash) WHERE id = $1")
        .bind(anterior)
        .execute(&pool)
        .await
        .unwrap();
    let r = verificar_ancoras(&pool, CHAVE, &arquivo).await.unwrap();
    let falha = r
        .iter()
        .find(|(rotulo, _)| rotulo.contains(&a.to_string()))
        .unwrap()
        .1
        .clone()
        .unwrap_err();
    assert!(falha.contains("cadeia quebrada"), "{falha}");
    assert!(falha.contains(&anterior.to_string()), "{falha}");
    // A outra empresa nao e afetada.
    assert!(
        r.iter()
            .find(|(rotulo, _)| rotulo.contains(&b.to_string()))
            .unwrap()
            .1
            .is_ok()
    );
    // E nao se assina uma trilha ja quebrada.
    let erro = ancorar(&pool, CHAVE).await.unwrap_err().to_string();
    assert!(erro.contains("cadeia quebrada"), "{erro}");
}

#[sqlx::test(migrations = "../api/migrations")]
async fn linha_ancorada_alterada(pool: PgPool) {
    let a = empresa(&pool, "11222333000181", 2).await;
    let arquivo = texto(&ancorar(&pool, CHAVE).await.unwrap());
    let ultima = *ids(&pool, a).await.last().unwrap();
    sqlx::query("UPDATE auditoria SET hash = sha256(hash) WHERE id = $1")
        .bind(ultima)
        .execute(&pool)
        .await
        .unwrap();
    let e = erros(&pool, CHAVE, &arquivo).await;
    let falha = e[0].as_deref().unwrap();
    assert!(falha.contains("foi alterada"), "{falha}");
}

#[sqlx::test(migrations = "../api/migrations")]
async fn ultimas_linhas_apagadas(pool: PgPool) {
    let a = empresa(&pool, "11222333000181", 3).await;
    let arquivo = texto(&ancorar(&pool, CHAVE).await.unwrap());
    let ids = ids(&pool, a).await;
    sqlx::query("DELETE FROM auditoria WHERE id >= $1")
        .bind(ids[2])
        .execute(&pool)
        .await
        .unwrap();
    // O que sobrou ainda e uma cadeia integra: so a ancora denuncia o corte.
    let mut c = pool.acquire().await.unwrap();
    assert_eq!(auditoria::verificar(&mut c, a).await.unwrap(), None);
    let e = erros(&pool, CHAVE, &arquivo).await;
    let falha = e[0].as_deref().unwrap();
    assert!(falha.contains("nao existe mais"), "{falha}");
    assert!(falha.contains(&ids[3].to_string()), "{falha}");
}

#[sqlx::test(migrations = "../api/migrations")]
async fn chave_errada(pool: PgPool) {
    let a = empresa(&pool, "11222333000181", 1).await;
    let arquivo = texto(&ancorar(&pool, CHAVE).await.unwrap());
    let e = erros(&pool, &[8; 32], &arquivo).await;
    assert!(e[0].as_deref().unwrap().contains("HMAC"), "{e:?}");

    // Linha editada (outro auditoria_id) com a chave certa: tambem cai no HMAC.
    let mut editada: Ancora = serde_json::from_str(arquivo.trim()).unwrap();
    editada.auditoria_id = editada.auditoria_id.map(|i| i - 1);
    let e = erros(&pool, CHAVE, &texto(&[editada])).await;
    assert!(e[0].as_deref().unwrap().contains("HMAC"), "{e:?}");

    // Pelo binario: codigo de saida diferente de zero e mensagem clara.
    let caminho =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ancora-{a}.jsonl"));
    std::fs::write(&caminho, &arquivo).unwrap();
    let outra = "08".repeat(32);
    let saida = cli(
        &pool,
        &outra,
        &["verificar-ancora", caminho.to_str().unwrap()],
    )
    .await;
    std::fs::remove_file(&caminho).unwrap();
    assert!(!saida.status.success());
    assert!(String::from_utf8_lossy(&saida.stdout).contains("HMAC"));

    // Chave ausente ou curta: erro claro, sem ecoar o valor.
    let saida = cli(&pool, "abcd", &["ancorar"]).await;
    assert!(!saida.status.success());
    let stderr = String::from_utf8_lossy(&saida.stderr);
    assert!(stderr.contains("AUDITORIA_CHAVE_ANCORA"), "{stderr}");
    assert!(!stderr.contains("abcd"), "{stderr}");
}

#[sqlx::test(migrations = "../api/migrations")]
async fn ancora_de_empresa_sem_auditoria(pool: PgPool) {
    let vazia: Uuid = sqlx::query_scalar(
        "INSERT INTO empresa (razao_social, nome_fantasia, cnpj, regime_tributario) \
         VALUES ('Vazia Ltda', 'Vazia', '11222333000181', 'simples') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let ancoras = ancorar(&pool, CHAVE).await.unwrap();
    assert_eq!(ancoras.len(), 1);
    assert_eq!(ancoras[0].empresa_id, vazia);
    assert_eq!(ancoras[0].auditoria_id, None);
    assert_eq!(ancoras[0].hash, None);
    let arquivo = texto(&ancoras);
    assert_eq!(erros(&pool, CHAVE, &arquivo).await, vec![None]);

    // Fingir que havia trilha ancorada nao passa no HMAC.
    let mut a = ancoras.into_iter().next().unwrap();
    a.auditoria_id = Some(1);
    let e = erros(&pool, CHAVE, &texto(&[a])).await;
    assert!(e[0].as_deref().unwrap().contains("HMAC"), "{e:?}");

    // Arquivo vazio ou linha ilegivel tambem falham.
    assert!(verificar_ancoras(&pool, CHAVE, "\n").await.is_err());
    let e = erros(&pool, CHAVE, "{nao e json}\n").await;
    assert!(e[0].is_some());
}

#[sqlx::test(migrations = "../api/migrations")]
async fn ancora_malformada_com_hmac_valido(pool: PgPool) {
    let a = empresa(&pool, "11222333000181", 1).await;
    let mut ancora = ancorar(&pool, CHAVE).await.unwrap().remove(0);
    assert_eq!(ancora.empresa_id, a);
    // So id ou so hash nao e "empresa sem auditoria", mesmo assinado.
    ancora.hash = None;
    cli::ancora::assinar(CHAVE, &mut ancora);
    let e = erros(&pool, CHAVE, &texto(&[ancora])).await;
    assert!(e[0].as_deref().unwrap().contains("malformada"), "{e:?}");
}

#[sqlx::test(migrations = "../api/migrations")]
async fn rotulo_usa_cnpj_do_banco(pool: PgPool) {
    empresa(&pool, "11222333000181", 1).await;
    let mut ancora = ancorar(&pool, CHAVE).await.unwrap().remove(0);
    // O CNPJ fica fora do HMAC: editado no arquivo, nao muda o rotulo.
    ancora.cnpj = "99999999000191".into();
    let r = verificar_ancoras(&pool, CHAVE, &texto(&[ancora]))
        .await
        .unwrap();
    assert!(r[0].0.contains("11222333000181"), "{}", r[0].0);
    assert!(!r[0].0.contains("99999999000191"), "{}", r[0].0);
    assert!(r[0].1.is_ok());
}
