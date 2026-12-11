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

use super::{Autenticado, iniciar_sem_empresa, permissoes, senha, sessao};
use crate::{
    auditoria::{self, Evento},
    db::tenant::{Contexto, iniciar},
    erro::{ErroApi, Json},
    estado::Estado,
};

const MAX_TENTATIVAS: i32 = 5;

/// Hash real com os mesmos parametros: e-mail desconhecido custa o mesmo tempo.
pub(crate) static HASH_FICTICIO: LazyLock<String> =
    LazyLock::new(|| senha::gerar_hash("senha-ficticia"));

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

/// Conta a falha; a 5a bloqueia por 15 min e zera o contador.
async fn contar_falha(conn: &mut sqlx::PgConnection, usuario_id: Uuid) -> Result<(), sqlx::Error> {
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
    .execute(conn)
    .await?;
    Ok(())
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
    let achado: Option<(Uuid, Uuid, String, bool, bool)> = sqlx::query_as(
        "SELECT id, empresa_id, senha_hash, ativo, coalesce(bloqueado_ate > now(), false) \
         FROM auth_buscar_usuario($1)",
    )
    .bind(pedido.email.trim())
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;

    let Some((usuario_id, empresa_id, hash, ativo, bloqueado)) = achado else {
        conferir(pedido.senha, HASH_FICTICIO.clone()).await?;
        tracing::warn!("login com e-mail desconhecido");
        return Err(credenciais_invalidas());
    };

    // Argon2 sem transacao nem conexao: nao prende o pool nem a linha do usuario.
    // Confere mesmo se inativo: o tempo de resposta nao revela o estado da conta.
    let senha_ok = !bloqueado && conferir(pedido.senha, hash.clone()).await?;

    let ctx = Contexto {
        empresa_id,
        usuario_id: Some(usuario_id),
    };
    let mut tx = iniciar(&estado.pool, &ctx).await?;
    // Reconfere sob FOR UPDATE: tentativas paralelas nao furam o bloqueio.
    let (hash_atual, ativo_atual, bloqueado_atual): (String, bool, bool) = sqlx::query_as(
        "SELECT senha_hash, ativo, coalesce(bloqueado_ate > now(), false) \
         FROM usuario WHERE id = $1 FOR UPDATE",
    )
    .bind(usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    let bloqueado = bloqueado || bloqueado_atual;

    let motivo = if bloqueado {
        Some("bloqueado")
    } else if !(ativo && ativo_atual) {
        Some("inativo")
    } else if hash_atual != hash {
        Some("senha_alterada")
    } else if senha_ok {
        None
    } else {
        contar_falha(&mut tx, usuario_id).await?;
        Some("senha")
    };
    if let Some(motivo) = motivo {
        // Falha nao e acao do usuario autenticado; a entidade continua sendo ele.
        let ctx_falha = Contexto {
            empresa_id,
            usuario_id: None,
        };
        let ev = evento(
            "login_falha",
            usuario_id,
            &ip,
            Some(json!({ "motivo": motivo })),
        );
        auditoria::registrar(&mut tx, &ctx_falha, ev).await?;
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
#[utoipa::path(post, path = "/auth/logout", security(("bearer" = [])), responses(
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

#[derive(Serialize, ToSchema)]
pub struct EuUsuario {
    id: Uuid,
    email: String,
    nome: String,
}

#[derive(Serialize, ToSchema)]
pub struct EuEmpresa {
    id: Uuid,
    nome_fantasia: String,
}

#[derive(Serialize, ToSchema)]
pub struct EuAtribuicao {
    filial_id: Option<Uuid>,
    filial_nome: Option<String>,
    perfil: String,
    #[schema(value_type = Vec<String>)]
    permissoes: Vec<dominio::permissoes::Permissao>,
}

#[derive(Serialize, ToSchema)]
pub struct RespostaEu {
    usuario: EuUsuario,
    empresa: EuEmpresa,
    atribuicoes: Vec<EuAtribuicao>,
}

/// Usuario autenticado, empresa e atribuicoes.
#[utoipa::path(get, path = "/auth/eu", security(("bearer" = [])), responses(
    (status = 200, body = RespostaEu),
    (status = 401, description = "NAO_AUTENTICADO"),
    (status = 403, description = "FILIAL_SEM_ACESSO"),
))]
pub async fn eu(
    State(estado): State<Estado>,
    auth: Autenticado,
) -> Result<axum::Json<RespostaEu>, ErroApi> {
    let usuario_id = auth.ctx.usuario_id.expect("sessao sempre tem usuario");
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let (email, nome): (String, String) = sqlx::query_as(
        "SELECT u.email, c.nome FROM usuario u \
         JOIN colaborador c ON c.id = u.colaborador_id WHERE u.id = $1",
    )
    .bind(usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    let (empresa_id, nome_fantasia): (Uuid, String) =
        sqlx::query_as("SELECT id, nome_fantasia FROM empresa WHERE id = $1")
            .bind(auth.ctx.empresa_id)
            .fetch_one(&mut *tx)
            .await?;
    let atribuicoes = permissoes::carregar_atribuicoes(&mut tx, usuario_id)
        .await?
        .into_iter()
        .map(|a| EuAtribuicao {
            filial_id: a.carregada.filial_id,
            filial_nome: a.filial_nome,
            perfil: a.perfil,
            permissoes: a.carregada.permissoes,
        })
        .collect();
    tx.commit().await?;
    Ok(axum::Json(RespostaEu {
        usuario: EuUsuario {
            id: usuario_id,
            email,
            nome,
        },
        empresa: EuEmpresa {
            id: empresa_id,
            nome_fantasia,
        },
        atribuicoes,
    }))
}
