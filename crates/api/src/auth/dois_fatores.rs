//! 2FA TOTP opcional: ativar (`/auth/2fa/iniciar` + `/auth/2fa/confirmar`), desativar com a
//! senha, o segundo passo do login (`/auth/2fa`) e a remocao pelo administrador. Segredo,
//! codigos e desafio nunca vao para a auditoria nem para o log.
use axum::{extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use dominio::{
    auth::{
        CodigoDoisFatores, CodigosRecuperacao, ConfirmacaoDoisFatores, DesafioLogin,
        InicioDoisFatores, RespostaLogin, SenhaDoisFatores,
    },
    erros::CodigoErro,
    permissoes::Permissao,
};
use serde_json::json;
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use super::{
    Autenticado,
    cifra::Chave2fa,
    iniciar_sem_empresa,
    rotas::{Ip, abrir_sessao, conferir, contar_falha, evento},
    sessao, totp,
};
use crate::{
    auditoria,
    db::tenant::{Contexto, iniciar},
    erro::{ErroApi, Json, Path},
    estado::Estado,
};

fn chave(estado: &Estado) -> Result<&Chave2fa, ErroApi> {
    estado
        .chave_2fa
        .as_deref()
        .ok_or(ErroApi::novo(CodigoErro::Indisponivel))
}

fn usuario(auth: &Autenticado) -> Uuid {
    auth.ctx.usuario_id.expect("sessao sempre tem usuario")
}

// shortcut: sem rotacao de `API_CHAVE_2FA` (trocar a chave invalida todos os segredos ate o
// administrador remover o 2FA de cada um) e sem `zeroize` do segredo/chave em memoria; adotar
// os dois (chave com id + recifrar em lote, crate `zeroize`) se a chave precisar girar ou se a
// API passar a rodar em host compartilhado.

/// Segredo decifrado. Falha e configuracao (chave trocada ou dado corrompido), nao erro do
/// usuario: 503 INDISPONIVEL e error log, para o administrador ver e remover o 2FA.
fn decifrar(
    chave: &Chave2fa,
    usuario_id: Uuid,
    cifrado: &[u8],
    nonce: &[u8],
) -> Result<Vec<u8>, ErroApi> {
    chave.decifrar(usuario_id, cifrado, nonce).ok_or_else(|| {
        tracing::error!(
            %usuario_id,
            "segredo 2FA nao decifra: API_CHAVE_2FA trocada ou dado corrompido; \
             remova o 2FA do usuario (POST /usuarios/{{id}}/2fa/remover)"
        );
        ErroApi::novo(CodigoErro::Indisponivel)
    })
}

/// Contexto de quem ainda nao terminou o login: a acao nao e do usuario autenticado.
fn sem_ator(ctx: &Contexto) -> Contexto {
    Contexto {
        empresa_id: ctx.empresa_id,
        usuario_id: None,
    }
}

/// Desafio do login (5 min, uso unico; so o SHA-256 no banco). Apaga os anteriores do
/// usuario, entao ha no maximo um por usuario. Chamado com a linha do usuario travada.
pub(super) async fn emitir_desafio(
    tx: &mut PgConnection,
    ctx: &Contexto,
    ip: &Ip,
) -> Result<DesafioLogin, ErroApi> {
    let usuario_id = ctx.usuario_id.expect("desafio sempre tem usuario");
    sqlx::query("DELETE FROM desafio_2fa WHERE usuario_id = $1")
        .bind(usuario_id)
        .execute(&mut *tx)
        .await?;
    let (desafio, hash) = sessao::novo_token();
    let (desafio_id, expira_em): (Uuid, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO desafio_2fa (empresa_id, usuario_id, token_hash, expira_em) \
         VALUES ($1, $2, $3, now() + interval '5 minutes') RETURNING id, expira_em",
    )
    .bind(ctx.empresa_id)
    .bind(usuario_id)
    .bind(hash)
    .fetch_one(&mut *tx)
    .await?;
    let ev = evento(
        "login_desafio",
        usuario_id,
        ip,
        Some(json!({ "desafio_id": desafio_id })),
    );
    auditoria::registrar(tx, &sem_ator(ctx), ev).await?;
    Ok(DesafioLogin { desafio, expira_em })
}

/// Segredo cifrado, nonce, ultimo passo aceito, bloqueado, ativo com 2FA.
type LinhaLogin2fa = (Option<Vec<u8>>, Option<Vec<u8>>, Option<i64>, bool, bool);

/// Segundo passo do login: desafio de `POST /auth/login` + codigo TOTP (6 digitos) ou um
/// codigo de recuperacao. Codigo errado conta no bloqueio do usuario, como senha errada, e
/// o desafio continua valendo ate vencer; o certo consome o desafio e abre a sessao.
#[utoipa::path(post, path = "/auth/2fa", request_body = CodigoDoisFatores, responses(
    (status = 200, body = RespostaLogin),
    (status = 401, description = "NAO_AUTENTICADO (desafio inexistente, vencido ou usado: \
        volte ao login); CREDENCIAIS_INVALIDAS (campo codigo: codigo errado ou ja usado)"),
    (status = 423, description = "USUARIO_BLOQUEADO"),
    (status = 503, description = "INDISPONIVEL (servidor sem API_CHAVE_2FA, ou segredo que nao \
        decifra com a chave atual: o administrador remove o 2FA do usuario)"),
))]
pub async fn segundo_fator(
    State(estado): State<Estado>,
    ip: Ip,
    Json(pedido): Json<CodigoDoisFatores>,
) -> Result<axum::Json<RespostaLogin>, ErroApi> {
    let nao_autenticado = || ErroApi::novo(CodigoErro::NaoAutenticado);
    // Sem o limite por IP do login: o desafio (256 bits) nao se adivinha, nao ha Argon2 aqui,
    // e o codigo ja e barrado pelo bloqueio do usuario (5 erros = 15 min). Gastar a cota do
    // login tambem aqui so cortaria pela metade os logins legitimos atras do mesmo NAT.
    let chave = chave(&estado)?;
    let mut tx = iniciar_sem_empresa(&estado.pool).await?;
    let achado: Option<(Uuid, Uuid, Uuid)> =
        sqlx::query_as("SELECT desafio_id, usuario_id, empresa_id FROM auth_buscar_desafio($1)")
            .bind(sessao::hash_token(&pedido.desafio))
            .fetch_optional(&mut *tx)
            .await?;
    tx.commit().await?;
    let (desafio_id, usuario_id, empresa_id) = achado.ok_or_else(nao_autenticado)?;

    let ctx = Contexto {
        empresa_id,
        usuario_id: Some(usuario_id),
    };
    let mut tx = iniciar(&estado.pool, &ctx).await?;
    // Trava o usuario: pedidos paralelos (o mesmo codigo duas vezes, inclusive) passam um
    // por vez, e o segundo ja ve o passo gravado pelo primeiro.
    let (cifrado, nonce, ultimo, bloqueado, ativo): LinhaLogin2fa = sqlx::query_as(
        "SELECT totp_segredo, totp_nonce, totp_ultimo_passo, \
           coalesce(bloqueado_ate > now(), false), ativo AND totp_ativado_em IS NOT NULL \
         FROM usuario WHERE id = $1 FOR UPDATE",
    )
    .bind(usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    if bloqueado {
        tracing::warn!(%usuario_id, "2fa de usuario bloqueado");
        return Err(ErroApi::novo(CodigoErro::UsuarioBloqueado));
    }
    // Reconfere sob a trava: outro pedido pode ter usado ou substituido o desafio.
    let vivo: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM desafio_2fa \
         WHERE id = $1 AND usado_em IS NULL AND expira_em > now())",
    )
    .bind(desafio_id)
    .fetch_one(&mut *tx)
    .await?;
    let (true, true, Some(cifrado), Some(nonce)) = (vivo, ativo, cifrado, nonce) else {
        return Err(nao_autenticado());
    };
    let segredo = decifrar(chave, usuario_id, &cifrado, &nonce)?;

    let metodo = if totp::parece_totp(&pedido.codigo) {
        let ultimo = ultimo.and_then(|u| u64::try_from(u).ok());
        match totp::conferir(&segredo, &pedido.codigo, totp::passo_atual(), ultimo) {
            Some(passo) => {
                sqlx::query("UPDATE usuario SET totp_ultimo_passo = $2 WHERE id = $1")
                    .bind(usuario_id)
                    .bind(i64::try_from(passo).map_err(|_| ErroApi::novo(CodigoErro::Interno))?)
                    .execute(&mut *tx)
                    .await?;
                Some("totp")
            }
            None => None,
        }
    } else {
        usar_recuperacao(&mut tx, &ctx, &ip, &pedido.codigo).await?
    };
    let Some(metodo) = metodo else {
        let bloqueou = contar_falha(&mut tx, usuario_id).await?;
        let ev = evento(
            "login_2fa_falha",
            usuario_id,
            &ip,
            Some(json!({ "motivo": "codigo", "bloqueou": bloqueou })),
        );
        auditoria::registrar(&mut tx, &sem_ator(&ctx), ev).await?;
        tx.commit().await?;
        return Err(ErroApi::com_campo(
            CodigoErro::CredenciaisInvalidas,
            "codigo",
        ));
    };
    // Consome o desafio: o mesmo nao abre uma segunda sessao.
    let consumido = sqlx::query(
        "UPDATE desafio_2fa SET usado_em = now() \
         WHERE id = $1 AND usado_em IS NULL AND expira_em > now()",
    )
    .bind(desafio_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if consumido != 1 {
        // Venceu entre a conferencia e agora: nada do que foi feito acima vale (rollback).
        return Err(nao_autenticado());
    }
    let resposta = abrir_sessao(&mut tx, &ctx, &ip, Some(metodo)).await?;
    tx.commit().await?;
    Ok(axum::Json(resposta))
}

/// Gasta o codigo de recuperacao (uso unico, atomico); `Some("recuperacao")` se valeu.
async fn usar_recuperacao(
    tx: &mut PgConnection,
    ctx: &Contexto,
    ip: &Ip,
    codigo: &str,
) -> Result<Option<&'static str>, ErroApi> {
    let usuario_id = ctx.usuario_id.expect("login sempre tem usuario");
    let usado: Option<Uuid> = sqlx::query_scalar(
        "UPDATE recuperacao_2fa SET usado_em = now() \
         WHERE usuario_id = $1 AND hash = $2 AND usado_em IS NULL RETURNING id",
    )
    .bind(usuario_id)
    .bind(totp::hash_recuperacao(codigo))
    .fetch_optional(&mut *tx)
    .await?;
    if usado.is_none() {
        return Ok(None);
    }
    let restantes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM recuperacao_2fa WHERE usuario_id = $1 AND usado_em IS NULL",
    )
    .bind(usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    let ev = evento(
        "recuperacao_usada",
        usuario_id,
        ip,
        Some(json!({ "restantes": restantes })),
    );
    auditoria::registrar(tx, ctx, ev).await?;
    Ok(Some("recuperacao"))
}

/// Confere a senha da sessao, como `POST /auth/senha`: Argon2 pelo semaforo e fora da
/// transacao; errada conta no bloqueio, audita `acao_falha` (sem a senha) e responde 422
/// `senha`. Certa: transacao com a linha do usuario travada.
async fn com_senha(
    estado: &Estado,
    auth: &Autenticado,
    ip: &Ip,
    senha: String,
    acao_falha: &'static str,
) -> Result<Transaction<'static, Postgres>, ErroApi> {
    let usuario_id = usuario(auth);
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
    let senha_ok = conferir(estado, senha, hash.clone()).await?;

    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let (hash_atual, bloqueado_atual): (String, bool) = sqlx::query_as(
        "SELECT senha_hash, coalesce(bloqueado_ate > now(), false) \
         FROM usuario WHERE id = $1 FOR UPDATE",
    )
    .bind(usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    if bloqueado_atual {
        return Err(ErroApi::novo(CodigoErro::UsuarioBloqueado));
    }
    if hash_atual != hash {
        // A senha mudou no meio: a conferida ja nao vale. Nao e falha do usuario.
        return Err(ErroApi::novo(CodigoErro::Conflito));
    }
    if !senha_ok {
        let bloqueou = contar_falha(&mut tx, usuario_id).await?;
        let ev = evento(
            acao_falha,
            usuario_id,
            ip,
            Some(json!({ "motivo": "senha", "bloqueou": bloqueou })),
        );
        auditoria::registrar(&mut tx, &auth.ctx, ev).await?;
        tx.commit().await?;
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "senha"));
    }
    Ok(tx)
}

/// Comeca a ativacao: exige a senha (sessao roubada nao liga 2FA para trancar o dono fora),
/// gera o segredo (cifrado no banco, pendente ate confirmar) e devolve o base32 e a URI
/// `otpauth://` para o aplicativo autenticador. Repetir troca o pendente.
#[utoipa::path(post, path = "/auth/2fa/iniciar", security(("bearer" = [])),
    request_body = SenhaDoisFatores, responses(
    (status = 200, body = InicioDoisFatores),
    (status = 401, description = "NAO_AUTENTICADO"),
    (status = 409, description = "CONFLITO (2FA ja ativo, ou a senha mudou durante o pedido)"),
    (status = 422, description = "DADOS_INVALIDOS (campo senha: senha errada)"),
    (status = 423, description = "USUARIO_BLOQUEADO"),
    (status = 503, description = "INDISPONIVEL (servidor sem API_CHAVE_2FA); SERVIDOR_OCUPADO"),
))]
pub async fn iniciar_ativacao(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(pedido): Json<SenhaDoisFatores>,
) -> Result<axum::Json<InicioDoisFatores>, ErroApi> {
    // Antes do Argon2: sem chave nao ha o que conferir.
    let chave = chave(&estado)?;
    let usuario_id = usuario(&auth);
    let mut tx = com_senha(&estado, &auth, &ip, pedido.senha, "iniciar_2fa_falha").await?;
    let (email, ativo, emissor): (String, bool, String) = sqlx::query_as(
        "SELECT u.email, u.totp_ativado_em IS NOT NULL, e.nome_fantasia \
         FROM usuario u JOIN empresa e ON e.id = u.empresa_id WHERE u.id = $1",
    )
    .bind(usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    if ativo {
        return Err(ErroApi::novo(CodigoErro::Conflito));
    }
    let segredo = rand::random::<[u8; totp::TAMANHO_SEGREDO]>();
    let (cifrado, nonce) = chave.cifrar(usuario_id, &segredo);
    sqlx::query(
        "UPDATE usuario SET totp_segredo = $2, totp_nonce = $3, totp_ultimo_passo = NULL \
         WHERE id = $1",
    )
    .bind(usuario_id)
    .bind(cifrado)
    .bind(nonce)
    .execute(&mut *tx)
    .await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        evento("iniciar_2fa", usuario_id, &ip, None),
    )
    .await?;
    tx.commit().await?;
    let segredo = totp::base32(&segredo);
    Ok(axum::Json(InicioDoisFatores {
        uri: totp::uri(&emissor, &email, &segredo),
        segredo,
    }))
}

/// Confirma a ativacao com um codigo do aplicativo e devolve os 8 codigos de recuperacao
/// (mostrados so agora; o banco guarda o SHA-256). O codigo usado aqui nao vale no login.
#[utoipa::path(post, path = "/auth/2fa/confirmar", security(("bearer" = [])),
    request_body = ConfirmacaoDoisFatores, responses(
    (status = 200, body = CodigosRecuperacao),
    (status = 401, description = "NAO_AUTENTICADO"),
    (status = 409, description = "CONFLITO (2FA ja ativo ou ativacao nao iniciada)"),
    (status = 422, description = "DADOS_INVALIDOS (campo codigo; conta no bloqueio)"),
    (status = 423, description = "USUARIO_BLOQUEADO"),
    (status = 503, description = "INDISPONIVEL (sem API_CHAVE_2FA ou segredo que nao decifra)"),
))]
pub async fn confirmar_ativacao(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(pedido): Json<ConfirmacaoDoisFatores>,
) -> Result<axum::Json<CodigosRecuperacao>, ErroApi> {
    let chave = chave(&estado)?;
    let usuario_id = usuario(&auth);
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let (cifrado, nonce, ativo, bloqueado): (Option<Vec<u8>>, Option<Vec<u8>>, bool, bool) =
        sqlx::query_as(
            "SELECT totp_segredo, totp_nonce, totp_ativado_em IS NOT NULL, \
               coalesce(bloqueado_ate > now(), false) \
             FROM usuario WHERE id = $1 FOR UPDATE",
        )
        .bind(usuario_id)
        .fetch_one(&mut *tx)
        .await?;
    if bloqueado {
        return Err(ErroApi::novo(CodigoErro::UsuarioBloqueado));
    }
    let (false, Some(cifrado), Some(nonce)) = (ativo, cifrado, nonce) else {
        return Err(ErroApi::novo(CodigoErro::Conflito));
    };
    let segredo = decifrar(chave, usuario_id, &cifrado, &nonce)?;
    // Codigo errado conta no bloqueio como no login: limita adivinhacao com sessao roubada.
    let Some(passo) = totp::conferir(&segredo, &pedido.codigo, totp::passo_atual(), None) else {
        let bloqueou = contar_falha(&mut tx, usuario_id).await?;
        let ev = evento(
            "confirmar_2fa_falha",
            usuario_id,
            &ip,
            Some(json!({ "motivo": "codigo", "bloqueou": bloqueou })),
        );
        auditoria::registrar(&mut tx, &auth.ctx, ev).await?;
        tx.commit().await?;
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "codigo"));
    };
    sqlx::query("UPDATE usuario SET totp_ativado_em = now(), totp_ultimo_passo = $2 WHERE id = $1")
        .bind(usuario_id)
        .bind(i64::try_from(passo).map_err(|_| ErroApi::novo(CodigoErro::Interno))?)
        .execute(&mut *tx)
        .await?;
    let codigos: Vec<String> = (0..totp::CODIGOS_RECUPERACAO)
        .map(|_| totp::novo_codigo_recuperacao())
        .collect();
    let hashes: Vec<Vec<u8>> = codigos.iter().map(|c| totp::hash_recuperacao(c)).collect();
    sqlx::query("DELETE FROM recuperacao_2fa WHERE usuario_id = $1")
        .bind(usuario_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO recuperacao_2fa (empresa_id, usuario_id, hash) \
         SELECT $1, $2, unnest($3::bytea[])",
    )
    .bind(auth.ctx.empresa_id)
    .bind(usuario_id)
    .bind(hashes)
    .execute(&mut *tx)
    .await?;
    let ev = evento(
        "ativar_2fa",
        usuario_id,
        &ip,
        Some(json!({ "codigos_recuperacao": codigos.len() })),
    );
    auditoria::registrar(&mut tx, &auth.ctx, ev).await?;
    tx.commit().await?;
    Ok(axum::Json(CodigosRecuperacao { codigos }))
}

/// Tira o 2FA do usuario: segredo, codigos de recuperacao e desafios. `false` se nao estava
/// ativo (nada muda).
async fn limpar(tx: &mut PgConnection, usuario_id: Uuid) -> Result<bool, sqlx::Error> {
    let tirado = sqlx::query(
        "UPDATE usuario SET totp_segredo = NULL, totp_nonce = NULL, totp_ativado_em = NULL, \
           totp_ultimo_passo = NULL WHERE id = $1 AND totp_ativado_em IS NOT NULL",
    )
    .bind(usuario_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if tirado {
        for sql in [
            "DELETE FROM recuperacao_2fa WHERE usuario_id = $1",
            "DELETE FROM desafio_2fa WHERE usuario_id = $1",
        ] {
            sqlx::query(sql).bind(usuario_id).execute(&mut *tx).await?;
        }
    }
    Ok(tirado)
}

/// Desativa o proprio 2FA; exige a senha (errada conta no bloqueio, como no login).
#[utoipa::path(post, path = "/auth/2fa/desativar", security(("bearer" = [])),
    request_body = SenhaDoisFatores, responses(
    (status = 204, description = "2FA desativado"),
    (status = 401, description = "NAO_AUTENTICADO"),
    (status = 409, description = "CONFLITO (2FA nao esta ativo, ou a senha mudou durante o \
        pedido)"),
    (status = 422, description = "DADOS_INVALIDOS (campo senha: senha errada)"),
    (status = 423, description = "USUARIO_BLOQUEADO"),
    (status = 503, description = "SERVIDOR_OCUPADO"),
))]
pub async fn desativar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(pedido): Json<SenhaDoisFatores>,
) -> Result<StatusCode, ErroApi> {
    let usuario_id = usuario(&auth);
    let mut tx = com_senha(&estado, &auth, &ip, pedido.senha, "desativar_2fa_falha").await?;
    if !limpar(&mut tx, usuario_id).await? {
        return Err(ErroApi::novo(CodigoErro::Conflito));
    }
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        evento("desativar_2fa", usuario_id, &ip, None),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Remove o 2FA de outro usuario (ex.: perdeu o celular e os codigos de recuperacao). O
/// proprio so sai por `POST /auth/2fa/desativar`, que exige a senha. Redefinir a senha
/// (`POST /usuarios/{id}/senha`) NAO remove o 2FA.
#[utoipa::path(post, path = "/usuarios/{id}/2fa/remover", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do usuario")),
    responses(
    (status = 204, description = "2FA removido"),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (o usuario nao tem 2FA ativo)"),
    (status = 422, description = "DADOS_INVALIDOS (campo id: o proprio usuario)"),
))]
pub async fn remover(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ErroApi> {
    auth.exigir_global(Permissao::UsuarioGerenciar)?;
    if auth.ctx.usuario_id == Some(id) {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "id"));
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM usuario WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ErroApi::novo(CodigoErro::NaoEncontrado))?;
    if !limpar(&mut tx, id).await? {
        return Err(ErroApi::novo(CodigoErro::Conflito));
    }
    auditoria::registrar(&mut tx, &auth.ctx, evento("remover_2fa", id, &ip, None)).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
