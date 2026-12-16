//! Ancora externa da trilha de auditoria: o ultimo elo da cadeia de cada empresa,
//! assinado com HMAC-SHA256 e guardado fora do servidor. Quem apaga as ultimas linhas
//! ou reescreve a cadeia inteira no banco nao consegue refazer a ancora sem a chave.
use anyhow::{Context, bail};
use api::auditoria::verificar_ate;
use chrono::{SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
pub struct Ancora {
    pub empresa_id: Uuid,
    /// Informativo: fora do HMAC; a verificacao mostra o CNPJ do banco.
    pub cnpj: String,
    /// `None` quando a empresa ainda nao tinha auditoria.
    pub auditoria_id: Option<i64>,
    /// SHA-256 da linha `auditoria_id`, em hex minusculo.
    pub hash: Option<String>,
    /// Momento da ancora, RFC 3339 UTC.
    pub em: String,
    pub hmac: String,
}

/// Le a chave em hex (32 bytes ou mais). A mensagem de erro nunca repete o valor.
pub fn chave_de_hex(hex: &str) -> anyhow::Result<Vec<u8>> {
    match hex::decode(hex.trim()) {
        Ok(c) if c.len() >= 32 => Ok(c),
        _ => {
            bail!("AUDITORIA_CHAVE_ANCORA deve ter 32 bytes ou mais em hex (openssl rand -hex 32)")
        }
    }
}

fn mac(chave: &[u8], a: &Ancora) -> Hmac<Sha256> {
    // Campos de formato fixo (uuid, inteiro, hex, RFC 3339): nenhum contem `|`.
    let mensagem = format!(
        "{}|{}|{}|{}",
        a.empresa_id,
        a.auditoria_id.map(|i| i.to_string()).unwrap_or_default(),
        a.hash.as_deref().unwrap_or_default(),
        a.em
    );
    let mut m = Hmac::<Sha256>::new_from_slice(chave).expect("HMAC aceita qualquer tamanho");
    m.update(mensagem.as_bytes());
    m
}

/// Preenche `a.hmac` com a assinatura dos demais campos.
pub fn assinar(chave: &[u8], a: &mut Ancora) {
    a.hmac = hex::encode(mac(chave, a).finalize().into_bytes());
}

/// (empresa, cnpj, ultima linha da auditoria, hash dela).
type UltimoElo = (Uuid, String, Option<i64>, Option<Vec<u8>>);

/// Uma ancora por empresa, com o ultimo elo da cadeia. Recusa assinar uma cadeia quebrada.
/// Conecta como dono do banco: o RLS da auditoria nao se aplica a ele (sem FORCE).
pub async fn ancorar(pool: &PgPool, chave: &[u8]) -> anyhow::Result<Vec<Ancora>> {
    let mut tx = pool.begin().await?;
    let ultimos: Vec<UltimoElo> = sqlx::query_as(
        "SELECT e.id, e.cnpj, a.id, a.hash FROM empresa e \
         LEFT JOIN LATERAL (SELECT id, hash FROM auditoria WHERE empresa_id = e.id \
                            ORDER BY id DESC LIMIT 1) a ON true \
         ORDER BY e.cnpj",
    )
    .fetch_all(&mut *tx)
    .await?;
    let em = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let mut ancoras = Vec::with_capacity(ultimos.len());
    for (empresa_id, cnpj, auditoria_id, hash) in ultimos {
        if let Some(id) = auditoria_id
            && let Some(quebra) = verificar_ate(&mut tx, empresa_id, Some(id)).await?
        {
            bail!(
                "empresa {empresa_id} ({cnpj}): cadeia quebrada na linha {quebra}; nada foi ancorado"
            );
        }
        let mut a = Ancora {
            empresa_id,
            cnpj,
            auditoria_id,
            hash: hash.map(hex::encode),
            em: em.clone(),
            hmac: String::new(),
        };
        assinar(chave, &mut a);
        ancoras.push(a);
    }
    Ok(ancoras)
}

async fn conferir(pool: &PgPool, chave: &[u8], a: &Ancora) -> anyhow::Result<Result<(), String>> {
    let assinatura = hex::decode(&a.hmac).unwrap_or_default();
    if mac(chave, a).verify_slice(&assinatura).is_err() {
        return Ok(Err(
            "HMAC nao confere: chave errada ou linha do arquivo alterada".into(),
        ));
    }
    // HMAC valido: os campos sao os que `ancorar` gravou.
    let (id, hash) = match (a.auditoria_id, a.hash.as_deref()) {
        (Some(id), Some(hash)) => (id, hash),
        (None, None) => return Ok(Ok(())),
        _ => {
            return Ok(Err(
                "ancora malformada: auditoria_id e hash vem juntos".into()
            ));
        }
    };
    let mut tx = pool.begin().await?;
    let atual: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT hash FROM auditoria WHERE id = $1 AND empresa_id = $2")
            .bind(id)
            .bind(a.empresa_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(atual) = atual else {
        return Ok(Err(format!(
            "a linha {id} da auditoria nao existe mais: trilha truncada ou apagada"
        )));
    };
    if hex::encode(atual) != hash {
        return Ok(Err(format!(
            "a linha {id} da auditoria foi alterada: o hash difere do ancorado"
        )));
    }
    if let Some(quebra) = verificar_ate(&mut tx, a.empresa_id, Some(id)).await? {
        return Ok(Err(format!(
            "cadeia quebrada na linha {quebra}, antes da ancora (linha {id})"
        )));
    }
    Ok(Ok(()))
}

/// O `cnpj` do arquivo fica fora do HMAC: o rotulo usa o do banco (ou o id, se a empresa sumiu).
async fn cnpj_no_banco(pool: &PgPool, empresa_id: Uuid) -> anyhow::Result<String> {
    let cnpj: Option<String> = sqlx::query_scalar("SELECT cnpj FROM empresa WHERE id = $1")
        .bind(empresa_id)
        .fetch_optional(pool)
        .await?;
    Ok(cnpj.unwrap_or_else(|| empresa_id.to_string()))
}

/// Confere cada linha do arquivo. Devolve (rotulo, resultado) por linha; `Err` so para
/// falhas de banco ou arquivo sem ancoras.
pub async fn verificar_ancoras(
    pool: &PgPool,
    chave: &[u8],
    arquivo: &str,
) -> anyhow::Result<Vec<(String, Result<(), String>)>> {
    let mut resultados = Vec::new();
    for (n, linha) in arquivo.lines().enumerate() {
        if linha.trim().is_empty() {
            continue;
        }
        let r = match serde_json::from_str::<Ancora>(linha) {
            Ok(a) => (
                format!(
                    "linha {}: empresa {} ({})",
                    n + 1,
                    a.empresa_id,
                    cnpj_no_banco(pool, a.empresa_id).await?
                ),
                conferir(pool, chave, &a)
                    .await
                    .with_context(|| format!("linha {}", n + 1))?,
            ),
            Err(e) => (
                format!("linha {}", n + 1),
                Err(format!("linha ilegivel: {e}")),
            ),
        };
        resultados.push(r);
    }
    if resultados.is_empty() {
        bail!("arquivo sem ancoras");
    }
    Ok(resultados)
}
