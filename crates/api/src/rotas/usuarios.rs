//! Usuarios: `GET`/`POST /usuarios`, `PUT /usuarios/{id}/atribuicoes`,
//! `POST /usuarios/{id}/desativar|reativar|senha`.
use axum::{extract::State, http::StatusCode};
use dominio::{
    auth::{NovaSenha, senha_valida},
    cadastros::{
        AtribuicaoEntrada, AtribuicaoSaida, AtribuicoesEntrada, UsuarioEntrada, UsuarioSaida,
    },
    documentos::Cpf,
    erros::CodigoErro,
    permissoes::Permissao,
    rh::OrigemColaborador,
};
use serde_json::json;
use sqlx::PgConnection;
use std::net::IpAddr;
use uuid::Uuid;

use super::{Ip, ip_de};
use crate::{
    auditoria::{self, Evento},
    auth::{Autenticado, rotas::gerar_hash},
    db::tenant::{Contexto, iniciar},
    erro::{ErroApi, Json, Path},
    estado::Estado,
};

fn invalido(campo: &str) -> ErroApi {
    ErroApi::com_campo(CodigoErro::DadosInvalidos, campo)
}

async fn buscar(c: &mut PgConnection, id: Option<Uuid>) -> Result<Vec<UsuarioSaida>, ErroApi> {
    let us: Vec<(Uuid, String, String, bool, bool)> = sqlx::query_as(
        "SELECT u.id, c.nome, u.email, u.ativo, u.totp_ativado_em IS NOT NULL FROM usuario u \
         JOIN colaborador c ON c.id = u.colaborador_id \
         WHERE ($1::uuid IS NULL OR u.id = $1) ORDER BY c.nome, u.id",
    )
    .bind(id)
    .fetch_all(&mut *c)
    .await?;
    let atrs: Vec<(Uuid, Option<Uuid>, Uuid, String)> = sqlx::query_as(
        "SELECT a.usuario_id, a.filial_id, a.perfil_id, p.nome FROM atribuicao a \
         JOIN perfil p ON p.id = a.perfil_id \
         WHERE ($1::uuid IS NULL OR a.usuario_id = $1) ORDER BY a.id",
    )
    .bind(id)
    .fetch_all(&mut *c)
    .await?;
    Ok(us
        .into_iter()
        .map(|(id, nome, email, ativo, dois_fatores)| UsuarioSaida {
            id,
            nome,
            email,
            ativo,
            dois_fatores,
            atribuicoes: atrs
                .iter()
                .filter(|a| a.0 == id)
                .map(|a| AtribuicaoSaida {
                    filial_id: a.1,
                    perfil_id: a.2,
                    perfil_nome: a.3.clone(),
                })
                .collect(),
        })
        .collect())
}

/// Atribuicao com filial/perfil de outra empresa ou inexistente viola a FK composta: 422.
async fn inserir_atribuicoes(
    c: &mut PgConnection,
    empresa: Uuid,
    usuario: Uuid,
    atrs: &[AtribuicaoEntrada],
) -> Result<(), ErroApi> {
    for a in atrs {
        sqlx::query(
            "INSERT INTO atribuicao (empresa_id, usuario_id, filial_id, perfil_id) VALUES ($1, $2, $3, $4)",
        )
        .bind(empresa)
        .bind(usuario)
        .bind(a.filial_id)
        .bind(a.perfil_id)
        .execute(&mut *c)
        .await
        .map_err(|e| match &e {
            sqlx::Error::Database(d) if d.code().as_deref() == Some("23503") => invalido("atribuicoes"),
            _ => e.into(),
        })?;
    }
    Ok(())
}

/// Lista usuarios com suas atribuicoes.
#[utoipa::path(get, path = "/usuarios", security(("bearer" = [])), responses(
    (status = 200, body = Vec<UsuarioSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
) -> Result<axum::Json<Vec<UsuarioSaida>>, ErroApi> {
    auth.exigir_global(Permissao::UsuarioGerenciar)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let v = buscar(&mut tx, None).await?;
    tx.commit().await?;
    Ok(axum::Json(v))
}

/// Colaborador ja cadastrado que pode ganhar usuario: existe, nao tem usuario e nao foi
/// desligado. A linha fica travada como no desligamento, que entao espera (e desativa o
/// usuario novo) ou ja terminou (e o vinculo e recusado).
async fn colaborador_livre(c: &mut PgConnection, id: Uuid) -> Result<Uuid, ErroApi> {
    let (desligado, tem_usuario): (bool, bool) = sqlx::query_as(
        "SELECT c.situacao = 'desligado', \
                EXISTS (SELECT 1 FROM usuario u WHERE u.colaborador_id = c.id) \
         FROM colaborador c WHERE c.id = $1 FOR NO KEY UPDATE OF c",
    )
    .bind(id)
    .fetch_optional(&mut *c)
    .await?
    .ok_or_else(|| invalido("colaborador_id"))?;
    if desligado || tem_usuario {
        return Err(ErroApi::com_campo(CodigoErro::Conflito, "colaborador_id"));
    }
    Ok(id)
}

/// Cria usuario (com troca de senha no primeiro acesso) e atribuicoes, para um colaborador ja cadastrado (`colaborador_id`) ou um
/// colaborador minimo novo (`nome` + `cpf`).
#[utoipa::path(post, path = "/usuarios", security(("bearer" = [])), request_body = UsuarioEntrada, responses(
    (status = 201, body = UsuarioSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 409, description = "CONFLITO (e-mail ou CPF ja cadastrado; campo colaborador_id: ja tem usuario ou desligado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo nome, cpf, colaborador_id: inexistente ou junto de nome/cpf, email, senha ou atribuicoes)"),
    (status = 503, description = "SERVIDOR_OCUPADO"),
))]
pub async fn criar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<UsuarioEntrada>,
) -> Result<(StatusCode, axum::Json<UsuarioSaida>), ErroApi> {
    auth.exigir_global(Permissao::UsuarioGerenciar)?;
    // `Ok(id)` = colaborador existente; `Err` = colaborador minimo a criar.
    let origem = match e.origem().map_err(invalido)? {
        OrigemColaborador::Existente(id) => Ok(id),
        OrigemColaborador::Novo { nome, cpf } => {
            if nome.trim().is_empty() {
                return Err(invalido("nome"));
            }
            Err((nome, Cpf::parse(&cpf).map_err(|_| invalido("cpf"))?))
        }
    };
    let email = e.email.trim();
    if !email.contains('@') {
        return Err(invalido("email"));
    }
    if !senha_valida(&e.senha) {
        return Err(invalido("senha"));
    }
    let hash = gerar_hash(&estado, e.senha).await?;

    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let colaborador: Uuid =
        match origem {
            Ok(id) => colaborador_livre(&mut tx, id).await?,
            Err((nome, cpf)) => sqlx::query_scalar(
                "INSERT INTO colaborador (empresa_id, nome, cpf) VALUES ($1, $2, $3) RETURNING id",
            )
            .bind(auth.ctx.empresa_id)
            .bind(nome.trim())
            .bind(cpf.digitos())
            .fetch_one(&mut *tx)
            .await?,
        };
    // O administrador digitou a senha: o usuario troca no primeiro acesso, como na redefinicao.
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO usuario (empresa_id, colaborador_id, email, senha_hash, trocar_senha) \
         VALUES ($1, $2, $3, $4, true) RETURNING id",
    )
    .bind(auth.ctx.empresa_id)
    .bind(colaborador)
    .bind(email)
    .bind(hash)
    .fetch_one(&mut *tx)
    .await?;
    inserir_atribuicoes(&mut tx, auth.ctx.empresa_id, id, &e.atribuicoes).await?;
    let depois = buscar(&mut tx, Some(id)).await?.remove(0);
    // `UsuarioSaida` nao traz o vinculo; a auditoria registra a qual colaborador.
    let mut auditado = json!(depois);
    auditado["colaborador_id"] = json!(colaborador);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "criar",
            entidade: "usuario",
            entidade_id: id.to_string(),
            antes: None,
            depois: Some(auditado),
            filial_id: None,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, axum::Json(depois)))
}

/// Substitui todas as atribuicoes; nao permite remover de si a ultima global com `usuario.gerenciar`.
#[utoipa::path(put, path = "/usuarios/{id}/atribuicoes", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do usuario")),
    request_body = AtribuicoesEntrada, responses(
    (status = 200, body = UsuarioSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (atribuicao repetida)"),
    (status = 422, description = "DADOS_INVALIDOS (campo atribuicoes)"),
))]
pub async fn atribuicoes(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<AtribuicoesEntrada>,
) -> Result<axum::Json<UsuarioSaida>, ErroApi> {
    auth.exigir_global(Permissao::UsuarioGerenciar)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM usuario WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ErroApi::novo(CodigoErro::NaoEncontrado))?;
    if auth.ctx.usuario_id == Some(id) {
        let globais: Vec<Uuid> = e
            .atribuicoes
            .iter()
            .filter(|a| a.filial_id.is_none())
            .map(|a| a.perfil_id)
            .collect();
        let mantem: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM perfil_permissao WHERE perfil_id = ANY($1) AND permissao = $2)",
        )
        .bind(&globais)
        .bind(Permissao::UsuarioGerenciar.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if !mantem {
            return Err(invalido("atribuicoes"));
        }
    }
    let antes = buscar(&mut tx, Some(id)).await?.remove(0);
    sqlx::query("DELETE FROM atribuicao WHERE usuario_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    inserir_atribuicoes(&mut tx, auth.ctx.empresa_id, id, &e.atribuicoes).await?;
    let depois = buscar(&mut tx, Some(id)).await?.remove(0);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "atualizar_atribuicoes",
            entidade: "atribuicao",
            entidade_id: id.to_string(),
            antes: Some(json!(antes.atribuicoes)),
            depois: Some(json!(depois.atribuicoes)),
            filial_id: None,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}

/// Liga/desliga o usuario (desligar revoga as sessoes) e audita, na transacao do chamador.
/// Ninguem desativa a si mesmo.
async fn alterar_ativo(
    tx: &mut PgConnection,
    ctx: &Contexto,
    ip: Option<IpAddr>,
    id: Uuid,
    ativo: bool,
) -> Result<UsuarioSaida, ErroApi> {
    if !ativo && ctx.usuario_id == Some(id) {
        return Err(invalido("id"));
    }
    if ativo {
        // Colaborador antes do usuario, na ordem do desligamento (sem deadlock); FOR SHARE
        // segura um desligamento concorrente ate o commit.
        let desligado: Option<bool> = sqlx::query_scalar(
            "SELECT c.situacao = 'desligado' FROM usuario u \
             JOIN colaborador c ON c.id = u.colaborador_id WHERE u.id = $1 FOR SHARE OF c",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if desligado == Some(true) {
            return Err(ErroApi::com_campo(CodigoErro::Conflito, "colaborador_id"));
        }
    }
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM usuario WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ErroApi::novo(CodigoErro::NaoEncontrado))?;
    let antes = buscar(tx, Some(id)).await?.remove(0);
    sqlx::query("UPDATE usuario SET ativo = $2 WHERE id = $1")
        .bind(id)
        .bind(ativo)
        .execute(&mut *tx)
        .await?;
    if !ativo {
        sqlx::query("UPDATE sessao SET revogada = true WHERE usuario_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    let depois = buscar(tx, Some(id)).await?.remove(0);
    auditoria::registrar(
        tx,
        ctx,
        Evento {
            acao: if ativo { "reativar" } else { "desativar" },
            entidade: "usuario",
            entidade_id: id.to_string(),
            antes: Some(json!(antes)),
            depois: Some(json!(depois)),
            filial_id: None,
            ip,
        },
    )
    .await?;
    Ok(depois)
}

/// Desativa o usuario e revoga as sessoes (auditado como `desativar`); tambem usado ao
/// desligar o colaborador.
pub(crate) async fn desativar_usuario(
    tx: &mut PgConnection,
    ctx: &Contexto,
    ip: Option<IpAddr>,
    id: Uuid,
) -> Result<UsuarioSaida, ErroApi> {
    alterar_ativo(tx, ctx, ip, id, false).await
}

async fn mudar_situacao(
    estado: Estado,
    ip: Ip,
    auth: Autenticado,
    id: Uuid,
    ativo: bool,
) -> Result<axum::Json<UsuarioSaida>, ErroApi> {
    auth.exigir_global(Permissao::UsuarioGerenciar)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let depois = alterar_ativo(&mut tx, &auth.ctx, ip_de(&ip), id, ativo).await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}

/// Desativa o usuario e revoga todas as suas sessoes.
#[utoipa::path(post, path = "/usuarios/{id}/desativar", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do usuario")), responses(
    (status = 200, body = UsuarioSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 422, description = "DADOS_INVALIDOS (campo id: nao pode desativar a si mesmo)"),
))]
pub async fn desativar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<UsuarioSaida>, ErroApi> {
    mudar_situacao(estado, ip, auth, id, false).await
}

/// Reativa o usuario (as sessoes revogadas continuam revogadas). Usuario de colaborador
/// desligado continua desativado (readmitir o colaborador antes).
#[utoipa::path(post, path = "/usuarios/{id}/reativar", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do usuario")), responses(
    (status = 200, body = UsuarioSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (campo colaborador_id: colaborador desligado)"),
))]
pub async fn reativar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<UsuarioSaida>, ErroApi> {
    mudar_situacao(estado, ip, auth, id, true).await
}

/// Define senha temporaria (digitada pelo administrador): o usuario tera de troca-la no
/// proximo login, e todas as sessoes dele sao revogadas. A propria senha so muda por
/// `POST /auth/senha`, que exige a atual.
#[utoipa::path(post, path = "/usuarios/{id}/senha", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do usuario")),
    request_body = NovaSenha, responses(
    (status = 204, description = "Senha redefinida; sessoes revogadas"),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 422, description = "DADOS_INVALIDOS (campo senha: fora de 10 a 128 caracteres; \
        campo id: a propria senha)"),
    (status = 503, description = "SERVIDOR_OCUPADO"),
))]
pub async fn redefinir_senha(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<NovaSenha>,
) -> Result<StatusCode, ErroApi> {
    auth.exigir_global(Permissao::UsuarioGerenciar)?;
    if auth.ctx.usuario_id == Some(id) {
        return Err(invalido("id"));
    }
    if !senha_valida(&e.senha) {
        return Err(invalido("senha"));
    }
    let hash = gerar_hash(&estado, e.senha).await?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // Tambem desbloqueia: redefinir e o caminho de quem esqueceu a senha.
    sqlx::query_scalar::<_, Uuid>(
        "UPDATE usuario SET senha_hash = $2, trocar_senha = true, senha_alterada_em = now(), \
           tentativas_falhas = 0, bloqueado_ate = NULL WHERE id = $1 RETURNING id",
    )
    .bind(id)
    .bind(hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ErroApi::novo(CodigoErro::NaoEncontrado))?;
    // Desafio de 2FA emitido com a senha antiga tambem cai.
    sqlx::query("DELETE FROM desafio_2fa WHERE usuario_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let revogadas =
        sqlx::query("UPDATE sessao SET revogada = true WHERE usuario_id = $1 AND NOT revogada")
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "redefinir_senha",
            entidade: "usuario",
            entidade_id: id.to_string(),
            antes: None,
            depois: Some(json!({ "trocar_senha": true, "sessoes_revogadas": revogadas })),
            filial_id: None,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
