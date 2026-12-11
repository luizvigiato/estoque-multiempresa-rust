//! Rotas `/auth/login` e `/auth/logout`.
use std::{net::SocketAddr, sync::LazyLock};

use axum::{
    Extension,
    extract::{ConnectInfo, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use dominio::erros::CodigoErro;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Autenticado, iniciar_sem_empresa, senha, sessao};
use crate::{
    auditoria::{self, Evento},
    db::tenant::{Contexto, iniciar},
    erro::{ErroApi, Json},
    estado::Estado,
};

const MAX_TENTATIVAS: i32 = 5;

/// Hash real com os mesmos parametros: e-mail desconhecido custa o mesmo tempo.
static HASH_FICTICIO: LazyLock<String> = LazyLock::new(|| senha::gerar_hash("senha-ficticia"));

#[derive(Deserialize, ToSchema)]
pub struct PedidoLogin {
    pub email: String,
    pub senha: String,
}

#[derive(Serialize, ToSchema)]
pub struct RespostaLogin {
    pub token: String,
    pub expira_em: DateTime<Utc>,
}

type Ip = Option<Extension<ConnectInfo<SocketAddr>>>;

/// Argon2 e CPU pesado: fora das threads do runtime.
async fn conferir(senha: String, hash: String) -> Result<bool, ErroApi> {
    tokio::task::spawn_blocking(move || senha::conferir(&senha, &hash))
        .await
        .map_err(|_| ErroApi::novo(CodigoErro::Interno))
}

fn evento<'a>(
    acao: &'a str,
    usuario_id: Uuid,
    ip: &Ip,
    depois: Option<serde_json::Value>,
) -> Evento<'a> {
    Evento {
        acao,
        entidade: "usuario",
        entidade_id: usuario_id.to_string(),
        antes: None,
        depois,
        filial_id: None,
        ip: ip.as_ref().map(|Extension(ConnectInfo(a))| a.ip()),
    }
}

/// Autentica por e-mail e senha e abre uma sessao.
#[utoipa::path(post, path = "/auth/login", request_body = PedidoLogin, responses(
    (status = 200, body = RespostaLogin),
    (status = 401, description = "CREDENCIAIS_INVALIDAS"),
    (status = 423, description = "USUARIO_BLOQUEADO"),
))]
pub async fn login(
    State(estado): State<Estado>,
    ip: Ip,
    Json(pedido): Json<PedidoLogin>,
) -> Result<axum::Json<RespostaLogin>, ErroApi> {
    let credenciais_invalidas = || ErroApi::novo(CodigoErro::CredenciaisInvalidas);

    let mut tx = iniciar_sem_empresa(&estado.pool).await?;
    let achado: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, empresa_id FROM auth_buscar_usuario($1)")
            .bind(&pedido.email)
            .fetch_optional(&mut *tx)
            .await?;
    tx.commit().await?;

    let Some((usuario_id, empresa_id)) = achado else {
        conferir(pedido.senha, HASH_FICTICIO.clone()).await?;
        tracing::warn!("login com e-mail desconhecido");
        return Err(credenciais_invalidas());
    };

    let ctx = Contexto {
        empresa_id,
        usuario_id: Some(usuario_id),
    };
    let mut tx = iniciar(&estado.pool, &ctx).await?;
    // FOR UPDATE serializa logins do mesmo usuario: tentativas paralelas nao furam o bloqueio.
    let (hash, ativo, bloqueado): (String, bool, bool) = sqlx::query_as(
        "SELECT senha_hash, ativo, coalesce(bloqueado_ate > now(), false) \
         FROM usuario WHERE id = $1 FOR UPDATE",
    )
    .bind(usuario_id)
    .fetch_one(&mut *tx)
    .await?;

    let motivo = if bloqueado {
        Some("bloqueado")
    } else {
        // Confere mesmo se inativo: o tempo de resposta nao revela o estado da conta.
        let senha_ok = conferir(pedido.senha, hash).await?;
        if !ativo {
            Some("inativo")
        } else if senha_ok {
            None
        } else {
            sqlx::query(
                "UPDATE usuario SET \
                   bloqueado_ate = CASE WHEN tentativas_falhas + 1 >= $2 \
                     THEN now() + interval '15 minutes' ELSE bloqueado_ate END, \
                   tentativas_falhas = CASE WHEN tentativas_falhas + 1 >= $2 \
                     THEN 0 ELSE tentativas_falhas + 1 END \
                 WHERE id = $1",
            )
            .bind(usuario_id)
            .bind(MAX_TENTATIVAS)
            .execute(&mut *tx)
            .await?;
            Some("senha")
        }
    };
    if let Some(motivo) = motivo {
        let ev = evento(
            "login_falha",
            usuario_id,
            &ip,
            Some(json!({ "motivo": motivo })),
        );
        auditoria::registrar(&mut tx, &ctx, ev).await?;
        // Commit antes do erro: contador e auditoria precisam persistir.
        tx.commit().await?;
        return Err(if bloqueado {
            ErroApi::novo(CodigoErro::UsuarioBloqueado)
        } else {
            credenciais_invalidas()
        });
    }

    sqlx::query(
        "UPDATE usuario SET tentativas_falhas = 0, bloqueado_ate = NULL, ultimo_acesso = now() \
         WHERE id = $1",
    )
    .bind(usuario_id)
    .execute(&mut *tx)
    .await?;
    let (token, token_hash) = sessao::novo_token();
    let (sessao_id, expira_em): (Uuid, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO sessao (empresa_id, usuario_id, token_hash, expira_em) \
         VALUES ($1, $2, $3, now() + interval '30 days') RETURNING id, expira_em",
    )
    .bind(empresa_id)
    .bind(usuario_id)
    .bind(token_hash)
    .fetch_one(&mut *tx)
    .await?;
    auditoria::registrar(
        &mut tx,
        &ctx,
        evento(
            "login",
            usuario_id,
            &ip,
            Some(json!({"sessao_id": sessao_id})),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(RespostaLogin { token, expira_em }))
}

/// Revoga a sessao do token enviado.
#[utoipa::path(post, path = "/auth/logout", responses(
    (status = 204, description = "Sessao revogada"),
    (status = 401, description = "NAO_AUTENTICADO"),
))]
pub async fn logout(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
) -> Result<StatusCode, ErroApi> {
    let usuario_id = auth.ctx.usuario_id.expect("sessao sempre tem usuario");
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    sqlx::query("UPDATE sessao SET revogada = true WHERE id = $1")
        .bind(auth.sessao_id)
        .execute(&mut *tx)
        .await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        evento(
            "logout",
            usuario_id,
            &ip,
            Some(json!({"sessao_id": auth.sessao_id})),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
