//! Extrator `Autenticado`: valida `Authorization: Bearer <token>`.
use std::collections::HashSet;

use axum::{
    extract::FromRequestParts,
    http::{Method, request::Parts},
};
use dominio::{erros::CodigoErro, permissoes::Permissao};
use uuid::Uuid;

use super::{
    iniciar_sem_empresa,
    permissoes::{AtribuicaoCarregada, carregar_atribuicoes, permissoes_efetivas},
    sessao::hash_token,
};
use crate::{
    db::tenant::{Contexto, iniciar},
    erro::ErroApi,
    estado::Estado,
};

pub struct Autenticado {
    pub ctx: Contexto,
    pub sessao_id: Uuid,
    pub filial_ativa: Option<Uuid>,
    pub permissoes: HashSet<Permissao>,
    /// So atribuicoes com escopo "todas as filiais".
    pub permissoes_globais: HashSet<Permissao>,
    atribuicoes: Vec<AtribuicaoCarregada>,
}

impl Autenticado {
    /// # Errors
    /// `PermissaoNegada` se a permissao nao esta no conjunto efetivo.
    pub fn exigir(&self, p: Permissao) -> Result<(), ErroApi> {
        if self.permissoes.contains(&p) {
            Ok(())
        } else {
            Err(self.negada(p))
        }
    }

    /// 403 rastreavel no log (sem linha de auditoria: a tentativa nao alterou dados).
    fn negada(&self, p: Permissao) -> ErroApi {
        tracing::warn!(
            usuario_id = ?self.ctx.usuario_id,
            empresa_id = %self.ctx.empresa_id,
            filial_id = ?self.filial_ativa,
            permissao = ?p,
            "permissao negada"
        );
        ErroApi::novo(CodigoErro::PermissaoNegada)
    }
}

impl Autenticado {
    /// Filiais com atribuicao propria da permissao; `None` se ela vale em todas (global).
    #[must_use]
    pub fn filiais_com(&self, p: Permissao) -> Option<Vec<Uuid>> {
        if self.permissoes_globais.contains(&p) {
            return None;
        }
        Some(
            self.atribuicoes
                .iter()
                .filter(|a| a.permissoes.contains(&p))
                .filter_map(|a| a.filial_id)
                .collect(),
        )
    }

    /// Filial ativa (`X-Filial-Id`).
    ///
    /// # Errors
    /// `FilialObrigatoria` se o cabecalho nao veio.
    pub fn filial(&self) -> Result<Uuid, ErroApi> {
        self.filial_ativa
            .ok_or(ErroApi::novo(CodigoErro::FilialObrigatoria))
    }

    /// Permissao de nivel empresa: exige atribuicao global, nao so da filial ativa.
    ///
    /// # Errors
    /// `PermissaoNegada` se nao houver atribuicao global.
    pub fn exigir_global(&self, p: Permissao) -> Result<(), ErroApi> {
        if self.permissoes_globais.contains(&p) {
            Ok(())
        } else {
            Err(self.negada(p))
        }
    }
}

/// Unicas rotas de uma sessao com senha temporaria (`usuario.trocar_senha`); qualquer
/// outra, inclusive as que vierem depois, responde `SENHA_EXPIRADA`.
fn livre_com_senha_temporaria(metodo: &Method, caminho: &str) -> bool {
    matches!(
        (metodo.as_str(), caminho),
        ("POST", "/auth/senha" | "/auth/logout") | ("GET", "/auth/eu")
    )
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
        let ctx = Contexto {
            empresa_id,
            usuario_id: Some(usuario_id),
        };
        let sem_acesso = || ErroApi::novo(CodigoErro::FilialSemAcesso);
        // Cabecalho malformado tambem e 403: nao revela o que existe.
        let filial_ativa = match parts.headers.get("x-filial-id") {
            None => None,
            Some(v) => Some(
                v.to_str()
                    .ok()
                    .and_then(|v| v.trim().parse::<Uuid>().ok())
                    .ok_or_else(sem_acesso)?,
            ),
        };
        let mut tx = iniciar(&estado.pool, &ctx).await?;
        let trocar_senha: bool =
            sqlx::query_scalar("SELECT trocar_senha FROM usuario WHERE id = $1")
                .bind(usuario_id)
                .fetch_one(&mut *tx)
                .await?;
        if trocar_senha && !livre_com_senha_temporaria(&parts.method, parts.uri.path()) {
            tracing::debug!(%usuario_id, %empresa_id, "sessao com senha temporaria fora da troca");
            return Err(ErroApi::novo(CodigoErro::SenhaExpirada));
        }
        let atribuicoes: Vec<AtribuicaoCarregada> = carregar_atribuicoes(&mut tx, usuario_id)
            .await?
            .into_iter()
            .map(|a| a.carregada)
            .collect();
        if let Some(f) = filial_ativa {
            // RLS esconde filial de outra empresa: parece inexistente.
            let existe: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM filial WHERE id = $1 AND ativa)")
                    .bind(f)
                    .fetch_one(&mut *tx)
                    .await?;
            if !existe
                || !atribuicoes
                    .iter()
                    .any(|a| a.filial_id.is_none() || a.filial_id == Some(f))
            {
                tracing::warn!(
                    %usuario_id,
                    %empresa_id,
                    filial_id = %f,
                    "filial sem acesso"
                );
                return Err(sem_acesso());
            }
        }
        tx.commit().await?;
        Ok(Self {
            ctx,
            sessao_id,
            filial_ativa,
            permissoes: permissoes_efetivas(&atribuicoes, filial_ativa),
            permissoes_globais: permissoes_efetivas(&atribuicoes, None),
            atribuicoes,
        })
    }
}
