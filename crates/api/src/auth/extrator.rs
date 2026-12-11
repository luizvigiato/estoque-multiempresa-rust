//! Extrator `Autenticado`: valida `Authorization: Bearer <token>`.
use axum::{extract::FromRequestParts, http::request::Parts};
use dominio::erros::CodigoErro;
use uuid::Uuid;

use super::{iniciar_sem_empresa, sessao::hash_token};
use crate::{db::tenant::Contexto, erro::ErroApi, estado::Estado};

pub struct Autenticado {
    pub ctx: Contexto,
    pub sessao_id: Uuid,
}

impl FromRequestParts<Estado> for Autenticado {
    type Rejection = ErroApi;

    async fn from_request_parts(parts: &mut Parts, estado: &Estado) -> Result<Self, ErroApi> {
        let token = parts
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(' '))
            .filter(|(esquema, _)| esquema.eq_ignore_ascii_case("bearer"))
            .map(|(_, t)| t.trim())
            .filter(|t| !t.is_empty())
            .ok_or(ErroApi::novo(CodigoErro::NaoAutenticado))?;
        let mut tx = iniciar_sem_empresa(&estado.pool).await?;
        let linha: Option<(Uuid, Uuid, Uuid)> =
            sqlx::query_as("SELECT sessao_id, usuario_id, empresa_id FROM auth_buscar_sessao($1)")
                .bind(hash_token(token))
                .fetch_optional(&mut *tx)
                .await?;
        // Commit grava o `ultimo_uso` (expiracao deslizante).
        tx.commit().await?;
        let (sessao_id, usuario_id, empresa_id) =
            linha.ok_or(ErroApi::novo(CodigoErro::NaoAutenticado))?;
        Ok(Self {
            ctx: Contexto {
                empresa_id,
                usuario_id: Some(usuario_id),
            },
            sessao_id,
        })
    }
}
