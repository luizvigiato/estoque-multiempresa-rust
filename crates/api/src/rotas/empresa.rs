//! `GET`/`PUT /empresa` e `GET`/`PUT /empresa/qualidade`.
use axum::extract::State;
use dominio::{
    cadastros::{EmpresaEntrada, EmpresaSaida},
    erros::CodigoErro,
    fornecedores::ConfigQualidade,
    permissoes::Permissao,
};
use rust_decimal::Decimal;
use serde_json::json;
use sqlx::PgConnection;

use super::{Ip, ip_de, objeto, texto};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Json},
    estado::Estado,
};

type Linha = (
    uuid::Uuid,
    String,
    String,
    String,
    Option<String>,
    String,
    serde_json::Value,
    serde_json::Value,
    chrono::DateTime<chrono::Utc>,
);

const COLUNAS: &str = "id, razao_social, nome_fantasia, cnpj, inscricao_estadual, \
    regime_tributario, endereco, contatos, criado_em";

fn saida(l: Linha) -> EmpresaSaida {
    EmpresaSaida {
        id: l.0,
        razao_social: l.1,
        nome_fantasia: l.2,
        cnpj: l.3,
        inscricao_estadual: l.4,
        regime_tributario: l.5,
        endereco: l.6,
        contatos: l.7,
        criado_em: l.8,
    }
}

/// Dados da empresa do usuario autenticado.
#[utoipa::path(get, path = "/empresa", security(("bearer" = [])), responses(
    (status = 200, body = EmpresaSaida),
    (status = 401, description = "NAO_AUTENTICADO"),
))]
pub async fn obter(
    State(estado): State<Estado>,
    auth: Autenticado,
) -> Result<axum::Json<EmpresaSaida>, ErroApi> {
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let l: Linha = sqlx::query_as(&format!("SELECT {COLUNAS} FROM empresa WHERE id = $1"))
        .bind(auth.ctx.empresa_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(axum::Json(saida(l)))
}

/// Atualiza a empresa (exige `empresa.editar`); `id`, `cnpj` e `criado_em` sao imutaveis.
#[utoipa::path(put, path = "/empresa", security(("bearer" = [])), request_body = EmpresaEntrada, responses(
    (status = 200, body = EmpresaSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "DADOS_INVALIDOS (campo razao_social, nome_fantasia, regime_tributario, endereco ou contatos)"),
))]
pub async fn atualizar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<EmpresaEntrada>,
) -> Result<axum::Json<EmpresaSaida>, ErroApi> {
    auth.exigir_global(Permissao::EmpresaEditar)?;
    let razao_social = texto(&e.razao_social, "razao_social")?;
    let nome_fantasia = texto(&e.nome_fantasia, "nome_fantasia")?;
    objeto(&e.endereco, "endereco")?;
    objeto(&e.contatos, "contatos")?;
    if !["simples", "presumido", "real"].contains(&e.regime_tributario.as_str()) {
        return Err(ErroApi::com_campo(
            CodigoErro::DadosInvalidos,
            "regime_tributario",
        ));
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let antes: Linha = sqlx::query_as(&format!(
        "SELECT {COLUNAS} FROM empresa WHERE id = $1 FOR UPDATE"
    ))
    .bind(auth.ctx.empresa_id)
    .fetch_one(&mut *tx)
    .await?;
    let depois: Linha = sqlx::query_as(&format!(
        "UPDATE empresa SET razao_social = $2, nome_fantasia = $3, inscricao_estadual = $4, \
         regime_tributario = $5, endereco = $6, contatos = $7 WHERE id = $1 RETURNING {COLUNAS}"
    ))
    .bind(auth.ctx.empresa_id)
    .bind(razao_social)
    .bind(nome_fantasia)
    .bind(&e.inscricao_estadual)
    .bind(&e.regime_tributario)
    .bind(&e.endereco)
    .bind(&e.contatos)
    .fetch_one(&mut *tx)
    .await?;
    let (antes, depois) = (saida(antes), saida(depois));
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "atualizar",
            entidade: "empresa",
            entidade_id: depois.id.to_string(),
            antes: Some(json!(antes)),
            depois: Some(json!(depois)),
            filial_id: None,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}

/// Configuracao da qualidade de fornecedores; sem linha gravada, os padroes.
pub(super) async fn config_qualidade(tx: &mut PgConnection) -> Result<ConfigQualidade, ErroApi> {
    let l: Option<(i16, i16, Decimal, Decimal, Decimal)> = sqlx::query_as(
        "SELECT peso_automatico, janela_meses, limite_a, limite_b, limite_alerta \
         FROM config_qualidade",
    )
    .fetch_optional(&mut *tx)
    .await?;
    // Faixas garantidas pelos CHECKs da tabela.
    Ok(
        l.map_or_else(ConfigQualidade::default, |l| ConfigQualidade {
            peso_automatico: u8::try_from(l.0).unwrap_or_default(),
            janela_meses: u8::try_from(l.1).unwrap_or(1),
            limite_a: l.2,
            limite_b: l.3,
            limite_alerta: l.4,
        }),
    )
}

/// Pesos, janela e limites da qualidade de fornecedores (padroes se nunca gravados).
#[utoipa::path(get, path = "/empresa/qualidade", security(("bearer" = [])), responses(
    (status = 200, body = ConfigQualidade),
    (status = 401, description = "NAO_AUTENTICADO"),
))]
pub async fn obter_qualidade(
    State(estado): State<Estado>,
    auth: Autenticado,
) -> Result<axum::Json<ConfigQualidade>, ErroApi> {
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let c = config_qualidade(&mut tx).await?;
    tx.commit().await?;
    Ok(axum::Json(c))
}

/// Grava a configuracao da qualidade (exige `empresa.editar` global).
#[utoipa::path(put, path = "/empresa/qualidade", security(("bearer" = [])), request_body = ConfigQualidade, responses(
    (status = 200, body = ConfigQualidade),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "DADOS_INVALIDOS (campo peso_automatico: 0-100, janela_meses: 1-36, limite_a: 0-100 e acima de limite_b, limite_b ou limite_alerta: 0-100; limites com ate 2 casas)"),
))]
pub async fn atualizar_qualidade(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<ConfigQualidade>,
) -> Result<axum::Json<ConfigQualidade>, ErroApi> {
    auth.exigir_global(Permissao::EmpresaEditar)?;
    e.validar()
        .map_err(|c| ErroApi::com_campo(CodigoErro::DadosInvalidos, c))?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // Trava a empresa: sem linha ainda, nao ha o que travar em config_qualidade.
    sqlx::query("SELECT 1 FROM empresa WHERE id = $1 FOR NO KEY UPDATE")
        .bind(auth.ctx.empresa_id)
        .execute(&mut *tx)
        .await?;
    let antes = config_qualidade(&mut tx).await?;
    sqlx::query(
        "INSERT INTO config_qualidade \
             (empresa_id, peso_automatico, janela_meses, limite_a, limite_b, limite_alerta) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (empresa_id) DO UPDATE SET peso_automatico = $2, janela_meses = $3, \
             limite_a = $4, limite_b = $5, limite_alerta = $6",
    )
    .bind(auth.ctx.empresa_id)
    .bind(i16::from(e.peso_automatico))
    .bind(i16::from(e.janela_meses))
    .bind(e.limite_a)
    .bind(e.limite_b)
    .bind(e.limite_alerta)
    .execute(&mut *tx)
    .await?;
    let depois = config_qualidade(&mut tx).await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "atualizar",
            entidade: "config_qualidade",
            entidade_id: auth.ctx.empresa_id.to_string(),
            antes: Some(json!(antes)),
            depois: Some(json!(depois)),
            filial_id: None,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}
