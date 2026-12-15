//! `GET`/`POST /colaboradores`, `GET`/`PUT /colaboradores/{id}`,
//! `POST /colaboradores/{id}/situacao` e `GET`/`PUT /colaboradores/{id}/sensiveis`.
//!
//! Visibilidade: `rh.ver`/`rh.editar` valem na filial de lotacao; global alcanca todos,
//! inclusive os sem lotacao. Fora do alcance de `rh.ver` = inexistente (404).
//! Dados sensiveis (LGPD) so pelas rotas `/sensiveis`, com `rh.dados_sensiveis` global; a
//! auditoria deles guarda so os nomes dos campos.
use axum::{extract::State, http::StatusCode};
use chrono::{NaiveDate, Utc};
use dominio::{
    documentos::Cpf,
    erros::CodigoErro,
    permissoes::Permissao,
    rh::{
        ColaboradorEntrada, ColaboradorSaida, Endereco, FiltroColaboradores, SensiveisEntrada,
        SensiveisSaida, SituacaoColaborador, SituacaoColaboradorEntrada, campos_alterados,
    },
};
use rust_decimal::Decimal;
use serde_json::json;
use sqlx::{PgConnection, types::Json as JsonDb};
use uuid::Uuid;

use super::{
    Ip, do_texto, escapar_like, ip_de, para_texto,
    produtos::{opcional, so_digitos},
    usuarios::desativar_usuario,
};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Json, Path, Query},
    estado::Estado,
};

fn invalido(campo: &str) -> ErroApi {
    ErroApi::com_campo(CodigoErro::DadosInvalidos, campo)
}

type Linha = (
    Uuid,
    String,
    String,
    Option<NaiveDate>,
    Option<String>,
    Option<String>,
    Option<JsonDb<Endereco>>,
    Option<String>,
    Option<String>,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    Option<NaiveDate>,
    Option<NaiveDate>,
    String,
    Option<Uuid>,
);

/// `situacao` sai efetiva: `ferias` quando gravada `ativo` e hoje (do banco) cai num periodo
/// nao cancelado. Mesma regra de `dominio::rh::situacao_efetiva`, feita no SQL para filtrar.
const SELECT: &str = "SELECT * FROM (\
     SELECT c.id, c.nome, c.cpf, c.nascimento, c.email, c.telefone, c.endereco, c.cargo, \
            c.setor, c.filial_id, f.nome AS filial_nome, c.tipo_contrato, c.admissao, \
            c.desligamento, \
            CASE WHEN c.situacao = 'ativo' AND EXISTS (\
                SELECT 1 FROM ferias fe WHERE fe.colaborador_id = c.id \
                AND fe.cancelada_em IS NULL AND current_date BETWEEN fe.inicio AND fe.fim) \
            THEN 'ferias' ELSE c.situacao END AS situacao, \
            u.id AS usuario_id \
     FROM colaborador c \
     LEFT JOIN filial f ON f.id = c.filial_id \
     LEFT JOIN usuario u ON u.colaborador_id = c.id) c";

fn saida(l: Linha) -> ColaboradorSaida {
    ColaboradorSaida {
        id: l.0,
        nome: l.1,
        // Gravado validado; a mascara fixa so cobre CPF antigo fora do padrao.
        cpf_mascarado: Cpf::parse(&l.2).map_or_else(|_| "***.***.***-**".into(), |c| c.mascarado()),
        nascimento: l.3,
        email: l.4,
        telefone: l.5,
        endereco: l.6.map(|JsonDb(e)| e),
        cargo: l.7,
        setor: l.8,
        filial_id: l.9,
        filial_nome: l.10,
        tipo_contrato: l.11.map(do_texto),
        admissao: l.12,
        desligamento: l.13,
        situacao: do_texto(l.14),
        usuario_id: l.15,
    }
}

async fn buscar(tx: &mut PgConnection, id: Uuid) -> Result<ColaboradorSaida, ErroApi> {
    let l: Linha = sqlx::query_as(&format!("{SELECT} WHERE c.id = $1"))
        .bind(id)
        .fetch_one(tx)
        .await?;
    Ok(saida(l))
}

/// Lotacao `filial` ao alcance de `p` (`None` = sem lotacao: so global).
fn alcanca(auth: &Autenticado, p: Permissao, filial: Option<Uuid>) -> bool {
    auth.filiais_com(p)
        .is_none_or(|fs| filial.is_some_and(|f| fs.contains(&f)))
}

/// 403 se `p` nao alcanca a lotacao.
pub(crate) fn exigir_na(
    auth: &Autenticado,
    p: Permissao,
    filial: Option<Uuid>,
) -> Result<(), ErroApi> {
    if alcanca(auth, p, filial) {
        Ok(())
    } else {
        // Nao e global (senao alcancaria): da o 403 com o log de permissao negada.
        auth.exigir_global(p)
    }
}

/// 403 se `p` nao vale em filial nenhuma (antes de revelar se o colaborador existe).
pub(crate) fn exigir_alguma(auth: &Autenticado, p: Permissao) -> Result<(), ErroApi> {
    if auth.filiais_com(p).is_some_and(|fs| fs.is_empty()) {
        auth.exigir_global(p)
    } else {
        Ok(())
    }
}

/// Lotacao do colaborador visivel com `rh.ver` (linha travada se `travar`); senao 404.
pub(crate) async fn lotacao(
    tx: &mut PgConnection,
    auth: &Autenticado,
    id: Uuid,
    travar: bool,
) -> Result<Option<Uuid>, ErroApi> {
    let filial: Option<Uuid> = sqlx::query_scalar(&format!(
        "SELECT filial_id FROM colaborador WHERE id = $1{}",
        if travar { " FOR NO KEY UPDATE" } else { "" }
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if alcanca(auth, Permissao::RhVer, filial) {
        Ok(filial)
    } else {
        Err(ErroApi::novo(CodigoErro::NaoEncontrado))
    }
}

/// Filial inexistente (ou de outra empresa, escondida pelo RLS) viola a FK composta.
fn filial_invalida(e: sqlx::Error) -> ErroApi {
    match &e {
        sqlx::Error::Database(d) if d.code().as_deref() == Some("23503") => invalido("filial_id"),
        _ => e.into(),
    }
}

/// Lista colaboradores ao alcance de `rh.ver`, por nome (e CPF exato, com `rh.dados_sensiveis`).
#[utoipa::path(get, path = "/colaboradores", security(("bearer" = [])), params(FiltroColaboradores), responses(
    (status = 200, body = Vec<ColaboradorSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "DADOS_INVALIDOS"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<FiltroColaboradores>,
) -> Result<axum::Json<Vec<ColaboradorSaida>>, ErroApi> {
    exigir_alguma(&auth, Permissao::RhVer)?;
    let busca = opcional(f.busca.as_deref());
    // CPF completo e sensivel: sem `rh.dados_sensiveis` global a busca e so por nome (senao,
    // com os digitos da mascara, poucas buscas exatas revelariam o CPF).
    let cpf = busca
        .as_deref()
        .filter(|_| auth.filiais_com(Permissao::RhDadosSensiveis).is_none())
        .map(so_digitos)
        .filter(|d| d.len() == 11);
    let nome = busca.map(|b| escapar_like(&b));
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // shortcut: lista inteira, sem paginacao; paginar por cursor (como /produtos) se uma
    // empresa passar de alguns milhares de colaboradores.
    let linhas: Vec<Linha> = sqlx::query_as(&format!(
        "{SELECT} WHERE ($1::uuid[] IS NULL OR c.filial_id = ANY($1)) \
           AND ($2::text IS NULL OR c.nome ILIKE '%' || $2 || '%' OR c.cpf = $3::text) \
           AND ($4::text IS NULL OR c.situacao = $4) \
           AND ($5::uuid IS NULL OR c.filial_id = $5) \
         ORDER BY c.nome, c.id"
    ))
    .bind(auth.filiais_com(Permissao::RhVer))
    .bind(nome)
    .bind(cpf)
    .bind(f.situacao.map(|s| para_texto(&s)))
    .bind(f.filial_id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(axum::Json(linhas.into_iter().map(saida).collect()))
}

/// Busca um colaborador (sem dados sensiveis: CPF so mascarado).
#[utoipa::path(get, path = "/colaboradores/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do colaborador")), responses(
    (status = 200, body = ColaboradorSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO (inclusive lotado fora das filiais com rh.ver)"),
))]
pub async fn obter(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<ColaboradorSaida>, ErroApi> {
    exigir_alguma(&auth, Permissao::RhVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    lotacao(&mut tx, &auth, id, false).await?;
    let c = buscar(&mut tx, id).await?;
    tx.commit().await?;
    Ok(axum::Json(c))
}

/// Cria colaborador na filial de lotacao (`rh.editar` nela; sem lotacao, global).
#[utoipa::path(post, path = "/colaboradores", security(("bearer" = [])), request_body = ColaboradorEntrada, responses(
    (status = 201, body = ColaboradorSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 409, description = "CONFLITO (campo cpf: ja cadastrado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo nome, cpf: obrigatorio, nascimento, email, telefone, endereco.<campo>, cargo, setor, admissao ou filial_id)"),
))]
pub async fn criar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Json(e): Json<ColaboradorEntrada>,
) -> Result<(StatusCode, axum::Json<ColaboradorSaida>), ErroApi> {
    exigir_na(&auth, Permissao::RhEditar, e.filial_id)?;
    e.validar(Utc::now().date_naive()).map_err(invalido)?;
    let cpf = e
        .cpf
        .as_deref()
        .and_then(|c| Cpf::parse(c).ok())
        .ok_or_else(|| invalido("cpf"))?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO colaborador (empresa_id, nome, cpf, nascimento, email, telefone, endereco, \
                                  cargo, setor, filial_id, tipo_contrato, admissao) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING id",
    )
    .bind(auth.ctx.empresa_id)
    .bind(e.nome.trim())
    .bind(cpf.digitos())
    .bind(e.nascimento)
    .bind(opcional(e.email.as_deref()))
    .bind(opcional(e.telefone.as_deref()))
    .bind(e.endereco.as_ref().map(JsonDb))
    .bind(e.cargo.trim())
    .bind(opcional(e.setor.as_deref()))
    .bind(e.filial_id)
    .bind(para_texto(&e.tipo_contrato))
    .bind(e.admissao)
    .fetch_one(&mut *tx)
    .await
    .map_err(filial_invalida)?;
    let depois = buscar(&mut tx, id).await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "criar",
            entidade: "colaborador",
            entidade_id: id.to_string(),
            antes: None,
            // `ColaboradorSaida` nao tem campo sensivel (CPF mascarado).
            depois: Some(json!(depois)),
            filial_id: depois.filial_id,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, axum::Json(depois)))
}

/// Atualiza o cadastro. Trocar a lotacao exige `rh.editar` na filial antiga e na nova;
/// `cpf` ausente mantem o atual; presente (mesmo igual) exige `rh.dados_sensiveis` global,
/// senao a resposta confirmaria um CPF adivinhado.
#[utoipa::path(put, path = "/colaboradores/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do colaborador")),
    request_body = ColaboradorEntrada, responses(
    (status = 200, body = ColaboradorSaida),
    (status = 403, description = "PERMISSAO_NEGADA (inclusive cpf enviado sem rh.dados_sensiveis global)"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (campo cpf: ja cadastrado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo nome, cpf, nascimento, email, telefone, endereco.<campo>, cargo, setor, admissao: depois do desligamento, ou filial_id)"),
))]
pub async fn atualizar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<ColaboradorEntrada>,
) -> Result<axum::Json<ColaboradorSaida>, ErroApi> {
    exigir_alguma(&auth, Permissao::RhEditar)?;
    e.validar(Utc::now().date_naive()).map_err(invalido)?;
    let cpf = e
        .cpf
        .as_deref()
        .map(Cpf::parse)
        .transpose()
        .map_err(|_| invalido("cpf"))?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let filial = lotacao(&mut tx, &auth, id, true).await?;
    exigir_na(&auth, Permissao::RhEditar, filial)?;
    exigir_na(&auth, Permissao::RhEditar, e.filial_id)?;
    if cpf.is_some() {
        auth.exigir_global(Permissao::RhDadosSensiveis)?;
    }
    let (desligamento, cpf_atual): (Option<NaiveDate>, Option<String>) =
        sqlx::query_as("SELECT desligamento, cpf FROM colaborador WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if desligamento.is_some_and(|d| e.admissao > d) {
        return Err(invalido("admissao"));
    }
    let antes = buscar(&mut tx, id).await?;
    sqlx::query(
        "UPDATE colaborador SET nome = $2, cpf = coalesce($3, cpf), nascimento = $4, email = $5, telefone = $6, \
                endereco = $7, cargo = $8, setor = $9, filial_id = $10, tipo_contrato = $11, \
                admissao = $12 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(e.nome.trim())
    .bind(cpf.as_ref().map(Cpf::digitos))
    .bind(e.nascimento)
    .bind(opcional(e.email.as_deref()))
    .bind(opcional(e.telefone.as_deref()))
    .bind(e.endereco.as_ref().map(JsonDb))
    .bind(e.cargo.trim())
    .bind(opcional(e.setor.as_deref()))
    .bind(e.filial_id)
    .bind(para_texto(&e.tipo_contrato))
    .bind(e.admissao)
    .execute(&mut *tx)
    .await
    .map_err(filial_invalida)?;
    let depois = buscar(&mut tx, id).await?;
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "atualizar",
            entidade: "colaborador",
            entidade_id: id.to_string(),
            antes: Some(json!(antes)),
            depois: Some(json!(depois)),
            filial_id: depois.filial_id,
            ip: ip_de(&ip),
        },
    )
    .await?;
    // As mascaras podem coincidir: a troca de CPF precisa de rastro proprio, sem os valores.
    if cpf
        .as_ref()
        .is_some_and(|c| cpf_atual.as_deref() != Some(c.digitos()))
    {
        let campos = json!({"campos": ["cpf"]});
        auditoria::registrar(
            &mut tx,
            &auth.ctx,
            Evento {
                acao: "atualizar",
                entidade: "colaborador_sensivel",
                entidade_id: id.to_string(),
                antes: Some(campos.clone()),
                depois: Some(campos),
                filial_id: depois.filial_id,
                ip: ip_de(&ip),
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(axum::Json(depois))
}

/// Muda a situacao gravada (`ativo`, `afastado`, `desligado`). Desligar desativa o usuario
/// vinculado e revoga as sessoes dele na mesma transacao; desligado so volta a `ativo`
/// (readmissao, limpa a data).
#[utoipa::path(post, path = "/colaboradores/{id}/situacao", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do colaborador")),
    request_body = SituacaoColaboradorEntrada, responses(
    (status = 200, body = ColaboradorSaida),
    (status = 403, description = "PERMISSAO_NEGADA (inclusive desligar quem tem usuario.gerenciar global sem te-la)"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 409, description = "CONFLITO (campo situacao: mesma situacao, ou desligado para afastado)"),
    (status = 422, description = "DADOS_INVALIDOS (campo situacao: ferias; data_desligamento: obrigatoria so com desligado, nao antes da admissao; id: desligar a si mesmo)"),
))]
pub async fn situacao(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<SituacaoColaboradorEntrada>,
) -> Result<axum::Json<ColaboradorSaida>, ErroApi> {
    use SituacaoColaborador::{Ativo, Desligado};
    exigir_alguma(&auth, Permissao::RhEditar)?;
    e.validar().map_err(invalido)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let filial = lotacao(&mut tx, &auth, id, true).await?;
    exigir_na(&auth, Permissao::RhEditar, filial)?;
    let (gravada, admissao, desligamento): (String, Option<NaiveDate>, Option<NaiveDate>) =
        sqlx::query_as("SELECT situacao, admissao, desligamento FROM colaborador WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    let de: SituacaoColaborador = do_texto(gravada);
    if de == e.situacao || (de == Desligado && e.situacao != Ativo) {
        return Err(ErroApi::com_campo(CodigoErro::Conflito, "situacao"));
    }
    if let (Some(d), Some(a)) = (e.data_desligamento, admissao)
        && d < a
    {
        return Err(invalido("data_desligamento"));
    }
    let usuario: Option<(Uuid, bool)> = if e.situacao == Desligado {
        sqlx::query_as(
            "SELECT u.id, EXISTS (SELECT 1 FROM atribuicao a \
                 JOIN perfil_permissao pp ON pp.perfil_id = a.perfil_id \
                 WHERE a.usuario_id = u.id AND a.filial_id IS NULL AND pp.permissao = $2) \
             FROM usuario u WHERE u.colaborador_id = $1 AND u.ativo FOR NO KEY UPDATE",
        )
        .bind(id)
        .bind(Permissao::UsuarioGerenciar.as_str())
        .fetch_optional(&mut *tx)
        .await?
    } else {
        None
    };
    // Desligar um administrador de usuarios e desativa-lo: so quem tambem administra.
    if usuario.is_some_and(|(_, admin)| admin) {
        auth.exigir_global(Permissao::UsuarioGerenciar)?;
    }
    sqlx::query("UPDATE colaborador SET situacao = $2, desligamento = $3 WHERE id = $1")
        .bind(id)
        .bind(para_texto(&e.situacao))
        .bind(e.data_desligamento)
        .execute(&mut *tx)
        .await?;
    if let Some((u, _)) = usuario {
        desativar_usuario(&mut tx, &auth.ctx, ip_de(&ip), u).await?;
    }
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "situacao",
            entidade: "colaborador",
            entidade_id: id.to_string(),
            antes: Some(json!({"situacao": de, "desligamento": desligamento})),
            depois: Some(json!({"situacao": e.situacao, "desligamento": e.data_desligamento})),
            filial_id: filial,
            ip: ip_de(&ip),
        },
    )
    .await?;
    let depois = buscar(&mut tx, id).await?;
    tx.commit().await?;
    Ok(axum::Json(depois))
}

type LinhaSensiveis = (
    String,
    Option<String>,
    Option<Decimal>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

const COLUNAS_SENSIVEIS: &str = "cpf, rg, salario, banco, agencia, conta, pix";

fn sensiveis(l: LinhaSensiveis) -> SensiveisSaida {
    SensiveisSaida {
        cpf: l.0,
        rg: l.1,
        salario: l.2,
        banco: l.3,
        agencia: l.4,
        conta: l.5,
        pix: l.6,
    }
}

/// Le os dados sensiveis. Cada leitura fica na auditoria (`ver_sensivel`, so os nomes dos
/// campos preenchidos).
#[utoipa::path(get, path = "/colaboradores/{id}/sensiveis", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do colaborador")), responses(
    (status = 200, body = SensiveisSaida),
    (status = 403, description = "PERMISSAO_NEGADA (rh.dados_sensiveis e sempre global)"),
    (status = 404, description = "NAO_ENCONTRADO"),
))]
pub async fn ver_sensiveis(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<SensiveisSaida>, ErroApi> {
    auth.exigir_global(Permissao::RhDadosSensiveis)?;
    exigir_alguma(&auth, Permissao::RhVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let filial = lotacao(&mut tx, &auth, id, false).await?;
    let s = sensiveis(
        sqlx::query_as(&format!(
            "SELECT {COLUNAS_SENSIVEIS} FROM colaborador WHERE id = $1"
        ))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?,
    );
    // Contra um registro vazio, "alterados" = os preenchidos.
    let vazio = SensiveisSaida {
        cpf: String::new(),
        rg: None,
        salario: None,
        banco: None,
        agencia: None,
        conta: None,
        pix: None,
    };
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "ver_sensivel",
            entidade: "colaborador",
            entidade_id: id.to_string(),
            antes: None,
            depois: Some(json!({"campos": campos_alterados(&vazio, &s)})),
            filial_id: filial,
            ip: ip_de(&ip),
        },
    )
    .await?;
    // A leitura so sai depois de a linha de auditoria estar gravada.
    tx.commit().await?;
    Ok(axum::Json(s))
}

/// Teto dos textos sensiveis, em caracteres.
const MAX_TEXTO_SENSIVEL: usize = 100;

/// Normaliza (vazio = nulo) e valida; erro = campo.
fn validar_sensiveis(e: &SensiveisEntrada) -> Result<[Option<String>; 5], ErroApi> {
    if let Some(s) = e.salario {
        // numeric(12, 2): positivo, ate 2 casas e abaixo de 10^10.
        if s <= Decimal::ZERO || s.normalize().scale() > 2 || s >= Decimal::from(10_000_000_000_i64)
        {
            return Err(invalido("salario"));
        }
    }
    let mut textos = [
        (&e.rg, "rg"),
        (&e.banco, "banco"),
        (&e.agencia, "agencia"),
        (&e.conta, "conta"),
        (&e.pix, "pix"),
    ]
    .map(|(v, campo)| (opcional(v.as_deref()), campo));
    for (v, campo) in &textos {
        if v.as_ref()
            .is_some_and(|t| t.chars().count() > MAX_TEXTO_SENSIVEL)
        {
            return Err(invalido(campo));
        }
    }
    Ok(textos.each_mut().map(|(v, _)| v.take()))
}

/// Substitui RG, salario e dados bancarios (campo ausente ou vazio = apaga). A auditoria
/// (`atualizar` em `colaborador_sensivel`) guarda so quais campos mudaram. Sem corpo na
/// resposta: ler os valores e outro evento (`GET`, auditado).
#[utoipa::path(put, path = "/colaboradores/{id}/sensiveis", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do colaborador")),
    request_body = SensiveisEntrada, responses(
    (status = 204),
    (status = 403, description = "PERMISSAO_NEGADA (rh.dados_sensiveis global e rh.editar na lotacao)"),
    (status = 404, description = "NAO_ENCONTRADO"),
    (status = 422, description = "DADOS_INVALIDOS (campo salario: positivo, ate 2 casas e menor que 10^10; rg, banco, agencia, conta ou pix: ate 100 caracteres)"),
))]
pub async fn atualizar_sensiveis(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<SensiveisEntrada>,
) -> Result<StatusCode, ErroApi> {
    auth.exigir_global(Permissao::RhDadosSensiveis)?;
    exigir_alguma(&auth, Permissao::RhEditar)?;
    let [rg, banco, agencia, conta, pix] = validar_sensiveis(&e)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let filial = lotacao(&mut tx, &auth, id, true).await?;
    exigir_na(&auth, Permissao::RhEditar, filial)?;
    let antes = sensiveis(
        sqlx::query_as(&format!(
            "SELECT {COLUNAS_SENSIVEIS} FROM colaborador WHERE id = $1"
        ))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?,
    );
    let depois = sensiveis(
        sqlx::query_as(&format!(
            "UPDATE colaborador SET rg = $2, salario = $3, banco = $4, agencia = $5, conta = $6, \
                    pix = $7 \
             WHERE id = $1 RETURNING {COLUNAS_SENSIVEIS}"
        ))
        .bind(id)
        .bind(rg)
        .bind(e.salario)
        .bind(banco)
        .bind(agencia)
        .bind(conta)
        .bind(pix)
        .fetch_one(&mut *tx)
        .await?,
    );
    let campos = json!({"campos": campos_alterados(&antes, &depois)});
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "atualizar",
            entidade: "colaborador_sensivel",
            entidade_id: id.to_string(),
            antes: Some(campos.clone()),
            depois: Some(campos),
            filial_id: filial,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
