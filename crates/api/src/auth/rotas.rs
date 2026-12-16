//! Rotas `/auth/login`, `/auth/logout`, `/auth/eu` e `/auth/senha`. O 2FA fica em
//! `dois_fatores`.
use std::{
    net::SocketAddr,
    sync::{Arc, LazyLock},
};

use axum::{
    Extension,
    extract::{ConnectInfo, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use dominio::{
    auth::{
        DesafioLogin, EuAtribuicao, EuEmpresa, EuUsuario, PedidoLogin, RespostaEu, RespostaLogin,
        TrocaSenha, senha_valida,
    },
    erros::CodigoErro,
};
use serde_json::json;
use uuid::Uuid;

use super::{Autenticado, dois_fatores, iniciar_sem_empresa, permissoes, senha, sessao};
use crate::{
    auditoria::{self, Evento},
    db::tenant::{Contexto, iniciar},
    erro::{ErroApi, Json},
    estado::Estado,
};

const MAX_TENTATIVAS: i32 = 5;

/// Hash real com os mesmos parametros: CNPJ ou e-mail desconhecido custa o mesmo tempo.
pub(crate) static HASH_FICTICIO: LazyLock<String> =
    LazyLock::new(|| senha::gerar_hash("senha-ficticia"));

pub(super) type Ip = Option<Extension<ConnectInfo<SocketAddr>>>;

/// Argon2 e CPU pesado: fora das threads do runtime e limitado por `Estado::argon2`.
/// Sem vaga recusa na hora (503): uma fila de Argon2 so prolongaria a sobrecarga.
async fn argon2<T: Send + 'static>(
    estado: &Estado,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ErroApi> {
    let vaga = Arc::clone(&estado.argon2)
        .try_acquire_owned()
        .map_err(|_| ErroApi::novo(CodigoErro::ServidorOcupado))?;
    // A vaga vai junto: so volta quando o calculo termina, mesmo se o cliente desistir.
    tokio::task::spawn_blocking(move || {
        let _vaga = vaga;
        f()
    })
    .await
    .map_err(|_| ErroApi::novo(CodigoErro::Interno))
}

pub(super) async fn conferir(
    estado: &Estado,
    senha: String,
    hash: String,
) -> Result<bool, ErroApi> {
    argon2(estado, move || senha::conferir(&senha, &hash)).await
}

/// Hash Argon2 de senha nova, pela mesma vaga do login.
pub(crate) async fn gerar_hash(estado: &Estado, senha: String) -> Result<String, ErroApi> {
    argon2(estado, move || senha::gerar_hash(&senha)).await
}

pub(super) fn evento<'a>(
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

/// Conta a falha; a 5a bloqueia por 15 min e zera o contador. `true` se bloqueou.
pub(super) async fn contar_falha(
    conn: &mut sqlx::PgConnection,
    usuario_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE usuario SET \
           bloqueado_ate = CASE WHEN tentativas_falhas + 1 >= $2 \
             THEN now() + interval '15 minutes' ELSE bloqueado_ate END, \
           tentativas_falhas = CASE WHEN tentativas_falhas + 1 >= $2 \
             THEN 0 ELSE tentativas_falhas + 1 END \
         WHERE id = $1 \
         RETURNING coalesce(bloqueado_ate > now(), false)",
    )
    .bind(usuario_id)
    .bind(MAX_TENTATIVAS)
    .fetch_one(conn)
    .await
}

/// Login completo: zera o contador de falhas, abre a sessao e audita `login`
/// (`dois_fatores`: `totp` ou `recuperacao` quando veio de `POST /auth/2fa`).
pub(super) async fn abrir_sessao(
    tx: &mut sqlx::PgConnection,
    ctx: &Contexto,
    ip: &Ip,
    dois_fatores: Option<&str>,
) -> Result<RespostaLogin, ErroApi> {
    let usuario_id = ctx.usuario_id.expect("login sempre tem usuario");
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
    .bind(ctx.empresa_id)
    .bind(usuario_id)
    .bind(token_hash)
    .fetch_one(&mut *tx)
    .await?;
    let mut depois = json!({"sessao_id": sessao_id});
    if let Some(metodo) = dois_fatores {
        depois["dois_fatores"] = json!(metodo);
    }
    auditoria::registrar(tx, ctx, evento("login", usuario_id, ip, Some(depois))).await?;
    Ok(RespostaLogin { token, expira_em })
}

/// Autentica por CNPJ da empresa, e-mail e senha e abre uma sessao. CNPJ inexistente,
/// e-mail inexistente e senha errada dao a mesma resposta (`CREDENCIAIS_INVALIDAS`).
/// Usuario com 2FA: senha certa responde **202** com `DesafioLogin` (sem sessao); o login
/// termina em `POST /auth/2fa`. Sem 2FA, 200 com `RespostaLogin`, como sempre.
#[utoipa::path(post, path = "/auth/login", request_body = PedidoLogin, responses(
    (status = 200, body = RespostaLogin),
    (status = 202, body = DesafioLogin,
        description = "2FA ativo: falta o codigo em POST /auth/2fa (desafio vale 5 min)"),
    (status = 401, description = "CREDENCIAIS_INVALIDAS"),
    (status = 423, description = "USUARIO_BLOQUEADO (so com a senha certa; senha errada \
        durante o bloqueio recebe CREDENCIAIS_INVALIDAS)"),
    (status = 429, description = "MUITAS_TENTATIVAS"),
    (status = 503, description = "SERVIDOR_OCUPADO; INDISPONIVEL (usuario com 2FA e servidor \
        sem API_CHAVE_2FA)"),
))]
pub async fn login(
    State(estado): State<Estado>,
    ip: Ip,
    Json(pedido): Json<PedidoLogin>,
) -> Result<Response, ErroApi> {
    let credenciais_invalidas = || ErroApi::novo(CodigoErro::CredenciaisInvalidas);
    let ip_origem = ip.as_ref().map(|Extension(ConnectInfo(a))| a.ip());
    // Antes de banco e Argon2: barra adivinhacao de senha e consumo de CPU por IP.
    if !estado.limite_login.permitir(ip_origem) {
        tracing::warn!(ip = ?ip_origem, "login: excesso de tentativas do IP");
        return Err(ErroApi::novo(CodigoErro::MuitasTentativas));
    }

    let mut tx = iniciar_sem_empresa(&estado.pool).await?;
    let achado: Option<(Uuid, Uuid, String, bool, bool)> = sqlx::query_as(
        "SELECT id, empresa_id, senha_hash, ativo, coalesce(bloqueado_ate > now(), false) \
         FROM auth_buscar_usuario($1, $2)",
    )
    .bind(&pedido.cnpj)
    .bind(pedido.email.trim())
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;

    let Some((usuario_id, empresa_id, hash, ativo, bloqueado)) = achado else {
        conferir(&estado, pedido.senha, HASH_FICTICIO.clone()).await?;
        // Sem usuario nao ha trilha de empresa a gravar: CNPJ errado nao toca na de ninguem.
        tracing::warn!("login com CNPJ ou e-mail desconhecido");
        return Err(credenciais_invalidas());
    };

    // Argon2 sem transacao nem conexao: nao prende o pool nem a linha do usuario.
    // Confere mesmo se inativo ou bloqueado: o tempo de resposta nao revela o estado da conta.
    let senha_ok = conferir(&estado, pedido.senha, hash.clone()).await?;

    let ctx = Contexto {
        empresa_id,
        usuario_id: Some(usuario_id),
    };
    let mut tx = iniciar(&estado.pool, &ctx).await?;
    // Reconfere sob FOR UPDATE: tentativas paralelas nao furam o bloqueio.
    let (hash_atual, ativo_atual, bloqueado_atual, com_2fa): (String, bool, bool, bool) =
        sqlx::query_as(
            "SELECT senha_hash, ativo, coalesce(bloqueado_ate > now(), false), \
               totp_ativado_em IS NOT NULL \
             FROM usuario WHERE id = $1 FOR UPDATE",
        )
        .bind(usuario_id)
        .fetch_one(&mut *tx)
        .await?;
    if bloqueado || bloqueado_atual {
        // A falha que aplicou o bloqueio ja esta auditada (`bloqueou`); auditar ou contar
        // cada tentativa durante o bloqueio so encheria a trilha.
        tracing::warn!(%usuario_id, "login de usuario bloqueado");
        // So quem sabe a senha descobre o bloqueio; senao a resposta e a de e-mail
        // desconhecido e o 423 nao serve de oraculo de contas existentes.
        return Err(if senha_ok && hash_atual == hash {
            ErroApi::novo(CodigoErro::UsuarioBloqueado)
        } else {
            credenciais_invalidas()
        });
    }

    let mut bloqueou = false;
    let motivo = if !(ativo && ativo_atual) {
        Some("inativo")
    } else if hash_atual != hash {
        Some("senha_alterada")
    } else if senha_ok {
        None
    } else {
        bloqueou = contar_falha(&mut tx, usuario_id).await?;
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
            Some(json!({ "motivo": motivo, "bloqueou": bloqueou })),
        );
        auditoria::registrar(&mut tx, &ctx_falha, ev).await?;
        // Commit antes do erro: contador e auditoria precisam persistir.
        tx.commit().await?;
        return Err(credenciais_invalidas());
    }

    if com_2fa {
        // Sem a chave nao ha como conferir o codigo: recusa em vez de entrar so com a senha.
        if estado.chave_2fa.is_none() {
            tracing::error!(%usuario_id, "login com 2FA sem API_CHAVE_2FA configurada");
            return Err(ErroApi::novo(CodigoErro::Indisponivel));
        }
        // O contador de falhas NAO zera aqui: so o codigo certo termina o login. Senao quem
        // sabe a senha renovaria as tentativas de codigo a cada novo desafio.
        let desafio = dois_fatores::emitir_desafio(&mut tx, &ctx, &ip).await?;
        tx.commit().await?;
        return Ok((StatusCode::ACCEPTED, axum::Json(desafio)).into_response());
    }
    let resposta = abrir_sessao(&mut tx, &ctx, &ip, None).await?;
    tx.commit().await?;
    Ok(axum::Json(resposta).into_response())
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
    let (email, nome, trocar_senha, dois_fatores): (String, String, bool, bool) = sqlx::query_as(
        "SELECT u.email, c.nome, u.trocar_senha, u.totp_ativado_em IS NOT NULL FROM usuario u \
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
        trocar_senha,
        dois_fatores,
    }))
}

/// Troca a propria senha: exige a atual (errada conta no bloqueio do usuario, como no
/// login), tira a obrigacao de troca e revoga todas as outras sessoes do usuario.
#[utoipa::path(post, path = "/auth/senha", security(("bearer" = [])), request_body = TrocaSenha,
    responses(
    (status = 204, description = "Senha trocada; as outras sessoes foram revogadas"),
    (status = 401, description = "NAO_AUTENTICADO"),
    (status = 409, description = "CONFLITO (a senha mudou durante o pedido; repita)"),
    (status = 422, description = "DADOS_INVALIDOS (campo atual: senha atual errada; \
        campo nova: fora de 10 a 128 caracteres ou igual a atual)"),
    (status = 423, description = "USUARIO_BLOQUEADO"),
    (status = 503, description = "SERVIDOR_OCUPADO"),
))]
pub async fn trocar_senha(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(pedido): Json<TrocaSenha>,
) -> Result<StatusCode, ErroApi> {
    let usuario_id = auth.ctx.usuario_id.expect("sessao sempre tem usuario");
    if !senha_valida(&pedido.nova) || pedido.nova == pedido.atual {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "nova"));
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let (hash, bloqueado): (String, bool) = sqlx::query_as(
        "SELECT senha_hash, coalesce(bloqueado_ate > now(), false) FROM usuario WHERE id = $1",
    )
    .bind(usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    if bloqueado {
        return Err(ErroApi::novo(CodigoErro::UsuarioBloqueado));
    }
    // Argon2 fora da transacao, como no login.
    let senha_ok = conferir(&estado, pedido.atual, hash.clone()).await?;
    let novo_hash = if senha_ok {
        Some(gerar_hash(&estado, pedido.nova).await?)
    } else {
        None
    };

    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let (hash_atual, bloqueado_atual, obrigatoria): (String, bool, bool) = sqlx::query_as(
        "SELECT senha_hash, coalesce(bloqueado_ate > now(), false), trocar_senha \
         FROM usuario WHERE id = $1 FOR UPDATE",
    )
    .bind(usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    if bloqueado_atual {
        return Err(ErroApi::novo(CodigoErro::UsuarioBloqueado));
    }
    if hash_atual != hash {
        // Outra troca terminou no meio: a senha conferida ja nao vale. Nao e falha do usuario.
        return Err(ErroApi::novo(CodigoErro::Conflito));
    }
    let senha_errada = || ErroApi::com_campo(CodigoErro::DadosInvalidos, "atual");
    let Some(novo_hash) = novo_hash else {
        let bloqueou = contar_falha(&mut tx, usuario_id).await?;
        let ev = evento(
            "trocar_senha_falha",
            usuario_id,
            &ip,
            Some(json!({ "motivo": "senha_atual", "bloqueou": bloqueou })),
        );
        auditoria::registrar(&mut tx, &auth.ctx, ev).await?;
        tx.commit().await?;
        return Err(senha_errada());
    };
    sqlx::query(
        "UPDATE usuario SET senha_hash = $2, trocar_senha = false, senha_alterada_em = now(), \
           tentativas_falhas = 0, bloqueado_ate = NULL WHERE id = $1",
    )
    .bind(usuario_id)
    .bind(novo_hash)
    .execute(&mut *tx)
    .await?;
    // Desafio de 2FA emitido com a senha antiga tambem cai.
    sqlx::query("DELETE FROM desafio_2fa WHERE usuario_id = $1")
        .bind(usuario_id)
        .execute(&mut *tx)
        .await?;
    let revogadas = sqlx::query(
        "UPDATE sessao SET revogada = true WHERE usuario_id = $1 AND id <> $2 AND NOT revogada",
    )
    .bind(usuario_id)
    .bind(auth.sessao_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let ev = evento(
        "trocar_senha",
        usuario_id,
        &ip,
        Some(json!({ "obrigatoria": obrigatoria, "sessoes_revogadas": revogadas })),
    );
    auditoria::registrar(&mut tx, &auth.ctx, ev).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
