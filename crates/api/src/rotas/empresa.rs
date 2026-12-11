//! `GET`/`PUT /empresa`.
use axum::extract::State;
use dominio::{
    cadastros::{EmpresaEntrada, EmpresaSaida},
    erros::CodigoErro,
    permissoes::Permissao,
};
use serde_json::json;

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
