//! Avaliacoes de fornecedor e qualidade: `GET`/`POST /parceiros/{id}/avaliacoes`,
//! `GET /parceiros/{id}/qualidade`, `GET /parceiros/{id}/qualidade/historico` e
//! `GET /fornecedores/qualidade`.
//!
//! A qualidade e calculada na leitura: o SQL so agrega (medias na janela) e nota final,
//! classe e alerta saem das funcoes de `dominio::fornecedores`. Conferencias de nota
//! estornada nao contam.
//!
//! Janela: datas do banco (`current_date`, `data_recebida` e `criado_em::date`, todas no
//! fuso da sessao). Para uma janela de N meses que termina no dia `fim` (inclusive), conta
//! `[fim + 1 dia - N meses, fim]` (`- N meses` com o ajuste de fim de mes do calendario).
//! Na qualidade atual `fim` e hoje; no historico, o ultimo dia de cada mes, e a janela de
//! um mes M cobre exatamente os N meses de calendario que terminam em M. Por isso o mes
//! atual do historico (janela ate o fim do mes) pode diferir de `/qualidade` (janela ate
//! hoje): o inicio das duas janelas e diferente.
use axum::{extract::State, http::StatusCode};
use chrono::{Datelike, Days, Months, NaiveDate};
use dominio::{
    erros::CodigoErro,
    fornecedores::{
        AvaliacaoEntrada, AvaliacaoSaida, Classe, ConfigQualidade, MesQualidade,
        QualidadeFornecedor, arredondar, classe, nota_avaliacao, nota_final, sugerir_bloqueio,
    },
    permissoes::Permissao,
};
use rust_decimal::Decimal;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Ip, do_texto, empresa::config_qualidade, ip_de, produtos::opcional};
use crate::{
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Json, Path},
    estado::Estado,
};

/// Primeiro dia da janela de `meses` que termina em `fim` (inclusive).
fn inicio_janela(fim: NaiveDate, meses: u8) -> NaiveDate {
    (fim + Days::new(1)) - Months::new(u32::from(meses))
}

async fn hoje(tx: &mut PgConnection) -> Result<NaiveDate, ErroApi> {
    Ok(sqlx::query_scalar("SELECT current_date")
        .fetch_one(&mut *tx)
        .await?)
}

/// 404 se o parceiro nao existe na empresa ou nao e fornecedor.
async fn exigir_fornecedor(tx: &mut PgConnection, id: Uuid) -> Result<(), ErroApi> {
    sqlx::query("SELECT 1 FROM parceiro WHERE id = $1 AND fornecedor")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    Ok(())
}

/// Nota final e classe a partir das medias (ja arredondadas).
fn final_e_classe(
    auto: Option<Decimal>,
    manual: Option<Decimal>,
    cfg: &ConfigQualidade,
) -> (Option<Decimal>, Option<Classe>) {
    let nota = nota_final(auto, manual, cfg.peso_automatico);
    (nota, nota.map(|n| classe(n, cfg)))
}

/// (id, nome, situacao, media auto, conferencias, media manual, avaliacoes).
type LinhaQualidade = (
    Uuid,
    String,
    String,
    Option<Decimal>,
    i64,
    Option<Decimal>,
    i64,
);

/// Medias por fornecedor na janela `[$2, $3]`; `$1` filtra um fornecedor (ou todos);
/// `$4` limita as linhas (NULL = sem limite).
const AGREGADO: &str = "SELECT p.id, p.nome, p.situacao_fornecedor, c.media, c.n, a.media, a.n \
     FROM parceiro p \
     CROSS JOIN LATERAL ( \
         SELECT avg(c.nota) AS media, count(*) AS n \
         FROM conferencia c JOIN nota n ON n.id = c.nota_id \
         WHERE n.parceiro_id = p.id AND NOT n.estornada \
           AND c.data_recebida BETWEEN $2 AND $3) c \
     CROSS JOIN LATERAL ( \
         SELECT avg(a.nota) AS media, count(*) AS n \
         FROM avaliacao_fornecedor a \
         WHERE a.parceiro_id = p.id AND a.criado_em::date BETWEEN $2 AND $3) a \
     WHERE p.fornecedor AND ($1::uuid IS NULL OR p.id = $1) LIMIT $4";

/// Qualidade atual de um fornecedor (`Some`) ou de todos (`None`), ate `limite` fornecedores.
pub(crate) async fn qualidades(
    tx: &mut PgConnection,
    id: Option<Uuid>,
    limite: Option<i64>,
) -> Result<Vec<QualidadeFornecedor>, ErroApi> {
    let cfg = config_qualidade(&mut *tx).await?;
    let fim = hoje(&mut *tx).await?;
    let linhas: Vec<LinhaQualidade> = sqlx::query_as(AGREGADO)
        .bind(id)
        .bind(inicio_janela(fim, cfg.janela_meses))
        .bind(fim)
        .bind(limite)
        .fetch_all(&mut *tx)
        .await?;
    Ok(linhas
        .into_iter()
        .map(|l| {
            let (auto, manual) = (l.3.map(arredondar), l.5.map(arredondar));
            let (nota, classe) = final_e_classe(auto, manual, &cfg);
            QualidadeFornecedor {
                parceiro_id: l.0,
                nome: l.1,
                situacao: do_texto(l.2),
                nota_automatica: auto,
                nota_manual: manual,
                nota,
                classe,
                conferencias: l.4,
                avaliacoes: l.6,
                sugerir_bloqueio: sugerir_bloqueio(nota, &cfg),
            }
        })
        .collect())
}

/// Nota de qualidade atual do fornecedor.
#[utoipa::path(get, path = "/parceiros/{id}/qualidade", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do fornecedor")), responses(
    (status = 200, body = QualidadeFornecedor),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO (inclusive parceiro que nao e fornecedor)"),
))]
pub async fn obter(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<QualidadeFornecedor>, ErroApi> {
    auth.exigir(Permissao::FornecedorVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let q = qualidades(&mut tx, Some(id), None)
        .await?
        .pop()
        .ok_or_else(|| ErroApi::novo(CodigoErro::NaoEncontrado))?;
    tx.commit().await?;
    Ok(axum::Json(q))
}

/// Ranking de todos os fornecedores: nota decrescente; sem nota por ultimo.
#[utoipa::path(get, path = "/fornecedores/qualidade", security(("bearer" = [])), responses(
    (status = 200, body = Vec<QualidadeFornecedor>),
    (status = 403, description = "PERMISSAO_NEGADA"),
))]
pub async fn ranking(
    State(estado): State<Estado>,
    auth: Autenticado,
) -> Result<axum::Json<Vec<QualidadeFornecedor>>, ErroApi> {
    auth.exigir(Permissao::FornecedorVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let lista = ranking_ordenado(&mut tx, None).await?;
    tx.commit().await?;
    Ok(axum::Json(lista))
}

/// Qualidade de todos os fornecedores: nota decrescente; sem nota por ultimo.
pub(crate) async fn ranking_ordenado(
    tx: &mut PgConnection,
    limite: Option<i64>,
) -> Result<Vec<QualidadeFornecedor>, ErroApi> {
    let mut lista = qualidades(tx, None, limite).await?;
    // `None < Some`: em ordem decrescente, sem nota fica no fim.
    lista.sort_by(|a, b| {
        b.nota
            .cmp(&a.nota)
            .then_with(|| a.nome.cmp(&b.nome))
            .then_with(|| a.parceiro_id.cmp(&b.parceiro_id))
    });
    Ok(lista)
}

/// Nota e classe dos 12 meses ate o atual, cada mes com a janela terminando no seu ultimo dia.
#[utoipa::path(get, path = "/parceiros/{id}/qualidade/historico", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do fornecedor")), responses(
    (status = 200, body = Vec<MesQualidade>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO (inclusive parceiro que nao e fornecedor)"),
))]
pub async fn historico(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<Vec<MesQualidade>>, ErroApi> {
    auth.exigir(Permissao::FornecedorVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    exigir_fornecedor(&mut tx, id).await?;
    let cfg = config_qualidade(&mut tx).await?;
    let hoje = hoje(&mut tx).await?;
    let mes_atual = hoje.with_day(1).unwrap_or(hoje);
    // (primeiro dia, ultimo dia) dos 12 meses, do mais antigo ao atual.
    let meses: Vec<(NaiveDate, NaiveDate)> = (0..12)
        .rev()
        .map(|i| {
            let inicio = mes_atual - Months::new(i);
            (inicio, inicio + Months::new(1) - Days::new(1))
        })
        .collect();
    let desde = inicio_janela(meses[0].1, cfg.janela_meses);
    // (data, nota, automatica?) de tudo que cai em alguma das janelas.
    let linhas: Vec<(NaiveDate, Decimal, bool)> = sqlx::query_as(
        "SELECT c.data_recebida, c.nota, true FROM conferencia c JOIN nota n ON n.id = c.nota_id \
         WHERE n.parceiro_id = $1 AND NOT n.estornada AND c.data_recebida BETWEEN $2 AND $3 \
         UNION ALL \
         SELECT a.criado_em::date, a.nota, false FROM avaliacao_fornecedor a \
         WHERE a.parceiro_id = $1 AND a.criado_em::date BETWEEN $2 AND $3",
    )
    .bind(id)
    .bind(desde)
    .bind(hoje)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let historico = meses
        .into_iter()
        .map(|(inicio, fim)| {
            let janela = inicio_janela(fim, cfg.janela_meses)..=fim;
            let media = |automatica: bool| {
                let notas: Vec<Decimal> = linhas
                    .iter()
                    .filter(|l| l.2 == automatica && janela.contains(&l.0))
                    .map(|l| l.1)
                    .collect();
                (!notas.is_empty())
                    .then(|| arredondar(notas.iter().sum::<Decimal>() / Decimal::from(notas.len())))
            };
            let (nota, classe) = final_e_classe(media(true), media(false), &cfg);
            MesQualidade {
                mes: inicio.format("%Y-%m").to_string(),
                nota,
                classe,
            }
        })
        .collect();
    Ok(axum::Json(historico))
}

type LinhaAvaliacao = (
    Uuid,
    i16,
    i16,
    i16,
    Decimal,
    Option<String>,
    String,
    chrono::DateTime<chrono::Utc>,
);

const COLUNAS_AVALIACAO: &str = "a.id, a.preco, a.atendimento, a.documentacao, a.nota, \
     a.comentario, u.email, a.criado_em";

fn avaliacao(l: LinhaAvaliacao) -> AvaliacaoSaida {
    // Faixa 1-5 garantida pelos CHECKs.
    let n = |v: i16| u8::try_from(v).unwrap_or_default();
    AvaliacaoSaida {
        id: l.0,
        preco: n(l.1),
        atendimento: n(l.2),
        documentacao: n(l.3),
        nota: l.4,
        comentario: l.5,
        avaliado_por_email: l.6,
        criado_em: l.7,
    }
}

/// Avaliacoes do fornecedor, das mais recentes as mais antigas.
#[utoipa::path(get, path = "/parceiros/{id}/avaliacoes", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do fornecedor")), responses(
    (status = 200, body = Vec<AvaliacaoSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO (inclusive parceiro que nao e fornecedor)"),
))]
pub async fn avaliacoes(
    State(estado): State<Estado>,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<Vec<AvaliacaoSaida>>, ErroApi> {
    auth.exigir(Permissao::FornecedorVer)?;
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    exigir_fornecedor(&mut tx, id).await?;
    // shortcut: lista inteira, sem paginacao; paginar por cursor se um fornecedor passar
    // de algumas centenas de avaliacoes.
    let linhas: Vec<LinhaAvaliacao> = sqlx::query_as(&format!(
        "SELECT {COLUNAS_AVALIACAO} FROM avaliacao_fornecedor a \
         JOIN usuario u ON u.id = a.avaliado_por \
         WHERE a.parceiro_id = $1 ORDER BY a.criado_em DESC, a.id DESC"
    ))
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(axum::Json(linhas.into_iter().map(avaliacao).collect()))
}

/// Teto do comentario da avaliacao, em caracteres.
const MAX_COMENTARIO: usize = 1000;

/// Registra avaliacao manual (preco, atendimento e documentacao de 1 a 5). So-insercao.
#[utoipa::path(post, path = "/parceiros/{id}/avaliacoes", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do fornecedor")),
    request_body = AvaliacaoEntrada, responses(
    (status = 201, body = AvaliacaoSaida),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO (inclusive parceiro que nao e fornecedor)"),
    (status = 422, description = "DADOS_INVALIDOS (campo preco, atendimento ou documentacao: 1-5; comentario: mais de 1000 caracteres)"),
))]
pub async fn avaliar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
    Json(e): Json<AvaliacaoEntrada>,
) -> Result<(StatusCode, axum::Json<AvaliacaoSaida>), ErroApi> {
    auth.exigir_global(Permissao::FornecedorEditar)?;
    for (v, campo) in [
        (e.preco, "preco"),
        (e.atendimento, "atendimento"),
        (e.documentacao, "documentacao"),
    ] {
        if !(1..=5).contains(&v) {
            return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, campo));
        }
    }
    let comentario = opcional(e.comentario.as_deref());
    if comentario
        .as_ref()
        .is_some_and(|c| c.chars().count() > MAX_COMENTARIO)
    {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "comentario"));
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    exigir_fornecedor(&mut tx, id).await?;
    let l: LinhaAvaliacao = sqlx::query_as(&format!(
        "WITH a AS ( \
             INSERT INTO avaliacao_fornecedor (empresa_id, parceiro_id, preco, atendimento, \
                                               documentacao, nota, comentario, avaliado_por) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *) \
         SELECT {COLUNAS_AVALIACAO} FROM a JOIN usuario u ON u.id = a.avaliado_por"
    ))
    .bind(auth.ctx.empresa_id)
    .bind(id)
    .bind(i16::from(e.preco))
    .bind(i16::from(e.atendimento))
    .bind(i16::from(e.documentacao))
    .bind(nota_avaliacao(&e))
    .bind(comentario)
    .bind(auth.ctx.usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    let depois = avaliacao(l);
    let mut auditado = json!(depois);
    auditado["parceiro_id"] = json!(id);
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "criar",
            entidade: "avaliacao_fornecedor",
            entidade_id: depois.id.to_string(),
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
