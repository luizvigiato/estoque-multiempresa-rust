//! Documentos de parceiro, de nota e de colaborador e foto do produto: conteudo no
//! `ObjectStore`, metadados no banco.
//! Chave do objeto `"{empresa_id}/{id}"`, gerada aqui; remover so marca `removido_em`.
use axum::{
    body::Body,
    extract::{
        Multipart, State,
        multipart::{Field, MultipartError, MultipartRejection},
    },
    http::{StatusCode, header},
    response::Response,
};
use chrono::{DateTime, NaiveDate, Utc};
use dominio::{
    erros::CodigoErro,
    fornecedores::{DocumentoSaida, TipoEntidadeDocumento},
    permissoes::Permissao,
};
use object_store::{ObjectStoreExt, PutPayload, path::Path as Caminho};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    Ip,
    colaboradores::{exigir_alguma, exigir_na, lotacao},
    do_texto, ip_de, para_texto,
};
use crate::{
    arquivos::{disposicao, nome_exibicao, tipo_real},
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Path, Query},
    estado::Estado,
};

const MAX_ARQUIVO: usize = 10 * 1024 * 1024;
const MAX_FOTO: usize = 2 * 1024 * 1024;
const MAX_CAMPO: usize = 1024;

const SELECT_DOC: &str = "SELECT d.id, d.entidade, d.entidade_id, d.tipo, d.nome_arquivo, \
       d.content_type, d.tamanho, d.sha256, d.validade, u.email, d.criado_em \
       FROM documento d JOIN usuario u ON u.id = d.enviado_por";

type LinhaDoc = (
    Uuid,
    String,
    Uuid,
    String,
    String,
    String,
    i64,
    String,
    Option<NaiveDate>,
    String,
    DateTime<Utc>,
);

fn saida(l: LinhaDoc) -> DocumentoSaida {
    DocumentoSaida {
        id: l.0,
        entidade: do_texto(l.1),
        entidade_id: l.2,
        tipo: l.3,
        nome_arquivo: l.4,
        content_type: l.5,
        tamanho: l.6,
        sha256: l.7,
        validade: l.8,
        enviado_por_email: l.9,
        criado_em: l.10,
    }
}

/// Confere permissao e existencia do alvo; devolve a filial (so documento de nota).
/// Nota segue `GET /notas/{id}`: so a da filial ativa existe.
async fn alvo(
    tx: &mut PgConnection,
    auth: &Autenticado,
    entidade: TipoEntidadeDocumento,
    id: Uuid,
    escrita: bool,
) -> Result<Option<Uuid>, ErroApi> {
    match entidade {
        TipoEntidadeDocumento::Parceiro => {
            // Como em `/parceiros`: ver vale na filial ativa, editar exige atribuicao global.
            if escrita {
                auth.exigir_global(Permissao::FornecedorEditar)?;
            } else {
                auth.exigir(Permissao::FornecedorVer)?;
            }
            // shortcut: aceita parceiro so cliente (e mantem os documentos visiveis se o papel
            // de fornecedor sair), exigir papel de fornecedor se aparecer documento de cliente.
            sqlx::query("SELECT 1 FROM parceiro WHERE id = $1")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
            Ok(None)
        }
        TipoEntidadeDocumento::Nota => {
            let filial = auth.filial()?;
            if !escrita {
                auth.exigir(Permissao::ProdutoVer)?;
            }
            let tipo: String =
                sqlx::query_scalar("SELECT tipo FROM nota WHERE id = $1 AND filial_id = $2")
                    .bind(id)
                    .bind(filial)
                    .fetch_one(&mut *tx)
                    .await?;
            if escrita {
                auth.exigir(if tipo == "entrada" {
                    Permissao::EstoqueEntrada
                } else {
                    Permissao::EstoqueSaida
                })?;
            }
            Ok(Some(filial))
        }
        // Documento de colaborador e dado sensivel (LGPD): `rh.dados_sensiveis` (sempre
        // global) e o colaborador visivel como em `/colaboradores`; escrever pede `rh.editar`
        // na lotacao. Sem filial no documento.
        TipoEntidadeDocumento::Colaborador => {
            auth.exigir_global(Permissao::RhDadosSensiveis)?;
            exigir_alguma(auth, Permissao::RhVer)?;
            let lotado = lotacao(&mut *tx, auth, id, false).await?;
            if escrita {
                exigir_na(auth, Permissao::RhEditar, lotado)?;
            }
            Ok(None)
        }
        // Foto do produto: como em `/produtos`, ver na filial ativa e editar so global.
        TipoEntidadeDocumento::Produto => {
            if escrita {
                auth.exigir_global(Permissao::ProdutoEditar)?;
            } else {
                auth.exigir(Permissao::ProdutoVer)?;
            }
            sqlx::query("SELECT 1 FROM produto WHERE id = $1")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
            Ok(None)
        }
    }
}

/// Documento na auditoria. De colaborador (LGPD) sem `nome_arquivo` nem `tipo`: dizem do
/// que se trata (atestado, exame) e `auditoria.ver` nao e acesso a dado sensivel.
fn auditado(mut v: serde_json::Value) -> serde_json::Value {
    if v["entidade"] == "colaborador"
        && let Some(o) = v.as_object_mut()
    {
        o.remove("nome_arquivo");
        o.remove("tipo");
    }
    v
}

fn erro_multipart(e: &MultipartError) -> ErroApi {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        ErroApi::novo(CodigoErro::ArquivoGrandeDemais)
    } else {
        ErroApi::novo(CodigoErro::DadosInvalidos)
    }
}

/// Le o campo inteiro com teto de bytes (`excedeu` vira o erro).
async fn ler(campo: &mut Field<'_>, max: usize, excedeu: ErroApi) -> Result<Vec<u8>, ErroApi> {
    let mut dados = Vec::new();
    while let Some(parte) = campo.chunk().await.map_err(|e| erro_multipart(&e))? {
        if dados.len() + parte.len() > max {
            return Err(excedeu);
        }
        dados.extend_from_slice(&parte);
    }
    Ok(dados)
}

#[derive(Default)]
struct Campos {
    entidade: Option<String>,
    entidade_id: Option<String>,
    tipo: Option<String>,
    validade: Option<String>,
}

struct Meta {
    entidade: TipoEntidadeDocumento,
    entidade_id: Uuid,
    tipo: String,
    validade: Option<NaiveDate>,
}

fn validar(c: Campos) -> Result<Meta, ErroApi> {
    let invalido = |campo: &str| ErroApi::com_campo(CodigoErro::DadosInvalidos, campo);
    let entidade = match c.entidade.as_deref() {
        Some("parceiro") => TipoEntidadeDocumento::Parceiro,
        Some("nota") => TipoEntidadeDocumento::Nota,
        Some("colaborador") => TipoEntidadeDocumento::Colaborador,
        Some("produto") => TipoEntidadeDocumento::Produto,
        _ => return Err(invalido("entidade")),
    };
    let entidade_id = c
        .entidade_id
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| invalido("entidade_id"))?;
    let tipo = c
        .tipo
        .filter(|t| {
            (1..=50).contains(&t.len())
                && t.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .ok_or_else(|| invalido("tipo"))?;
    let validade = c
        .validade
        .map(|v| {
            NaiveDate::parse_from_str(&v, "%Y-%m-%d")
                .ok()
                .filter(|_| v.len() == 10)
                .ok_or_else(|| invalido("validade"))
        })
        .transpose()?;
    if entidade == TipoEntidadeDocumento::Produto {
        if tipo != "foto" {
            return Err(invalido("tipo"));
        }
        if validade.is_some() {
            return Err(invalido("validade"));
        }
    }
    Ok(Meta {
        entidade,
        entidade_id,
        tipo,
        validade,
    })
}

/// (metadados, filial da nota, nome para exibicao, bytes, tipo real).
type Envio = (Meta, Option<Uuid>, String, Vec<u8>, &'static str);

/// Le e valida o multipart; o arquivo vem por ultimo, com alvo e permissao ja conferidos.
async fn receber(
    estado: &Estado,
    auth: &Autenticado,
    multipart: Result<Multipart, MultipartRejection>,
) -> Result<Envio, ErroApi> {
    let mut mp = multipart.map_err(|_| ErroApi::novo(CodigoErro::DadosInvalidos))?;
    let mut campos = Campos::default();
    let mut arquivo = None;
    while let Some(mut campo) = mp.next_field().await.map_err(|e| erro_multipart(&e))? {
        let nome = campo.name().unwrap_or_default().to_owned();
        let duplicado = || ErroApi::com_campo(CodigoErro::DadosInvalidos, nome.clone());
        // O arquivo vem por ultimo: alvo e permissao sao conferidos antes de ler 10 MB.
        if arquivo.is_some() {
            return Err(duplicado());
        }
        let destino = match nome.as_str() {
            "entidade" => &mut campos.entidade,
            "entidade_id" => &mut campos.entidade_id,
            "tipo" => &mut campos.tipo,
            "validade" => &mut campos.validade,
            "arquivo" => {
                let meta = validar(std::mem::take(&mut campos))?;
                let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
                let filial = alvo(&mut tx, auth, meta.entidade, meta.entidade_id, true).await?;
                tx.commit().await?;
                let nome_arquivo = nome_exibicao(campo.file_name().unwrap_or_default());
                let max = if meta.entidade == TipoEntidadeDocumento::Produto {
                    MAX_FOTO
                } else {
                    MAX_ARQUIVO
                };
                let bytes = ler(
                    &mut campo,
                    max,
                    ErroApi::novo(CodigoErro::ArquivoGrandeDemais),
                )
                .await?;
                arquivo = Some((meta, filial, nome_arquivo, bytes));
                continue;
            }
            _ => return Err(duplicado()),
        };
        if destino.is_some() {
            return Err(duplicado());
        }
        let valor = ler(&mut campo, MAX_CAMPO, duplicado()).await?;
        *destino = Some(String::from_utf8(valor).map_err(|_| duplicado())?);
    }
    let Some((meta, filial, nome_arquivo, bytes)) = arquivo else {
        // Sem arquivo: aponta o primeiro problema dos outros campos, senao o arquivo.
        validar(campos)?;
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "arquivo"));
    };
    let content_type = tipo_real(&bytes)
        .filter(|t| meta.entidade != TipoEntidadeDocumento::Produto || t.starts_with("image/"))
        .ok_or_else(|| ErroApi::com_campo(CodigoErro::DadosInvalidos, "arquivo"))?;
    Ok((meta, filial, nome_arquivo, bytes, content_type))
}

/// Envia documento (multipart: `entidade`, `entidade_id`, `tipo`, `validade` opcional e, por
/// ultimo, `arquivo`). O tipo vem do conteudo; o nome enviado so e exibido.
#[utoipa::path(post, path = "/documentos", security(("bearer" = [])),
    request_body(content_type = "multipart/form-data",
        description = "Campos entidade (parceiro|nota|colaborador|produto), entidade_id, tipo ([a-z0-9_], ate 50), \
            validade (aaaa-mm-dd, opcional) e, por ultimo, arquivo (PDF, XML, PNG ou JPEG, ate 10 MB). \
            Produto: tipo foto, sem validade, PNG ou JPEG ate 2 MB; a foto anterior e removida"),
    responses(
    (status = 201, body = DocumentoSaida),
    (status = 403, description = "PERMISSAO_NEGADA (colaborador: rh.dados_sensiveis global e rh.editar na lotacao)"),
    (status = 404, description = "NAO_ENCONTRADO (parceiro, nota da filial ativa ou colaborador visivel)"),
    (status = 413, description = "ARQUIVO_GRANDE_DEMAIS"),
    (status = 422, description = "DADOS_INVALIDOS (campo entidade, entidade_id, tipo, validade, \
        arquivo ou o nome do campo desconhecido/repetido); FILIAL_OBRIGATORIA"),
))]
pub async fn criar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    multipart: Result<Multipart, MultipartRejection>,
) -> Result<(StatusCode, axum::Json<DocumentoSaida>), ErroApi> {
    let (meta, filial, nome_arquivo, bytes, content_type) =
        receber(&estado, &auth, multipart).await?;
    let sha256 = hex::encode(Sha256::digest(&bytes));
    let tamanho = i64::try_from(bytes.len()).unwrap_or(i64::MAX);

    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let id: Uuid = sqlx::query_scalar("SELECT uuidv7()")
        .fetch_one(&mut *tx)
        .await?;
    let chave = format!("{}/{id}", auth.ctx.empresa_id);
    let caminho = Caminho::from(chave.as_str());
    // Objeto antes do commit: linha sem objeto nunca existe; objeto orfao e apagado abaixo.
    estado
        .arquivos
        .put(&caminho, PutPayload::from(bytes))
        .await
        .map_err(|e| {
            tracing::error!(erro = %e, "falha ao gravar documento no armazenamento");
            ErroApi::novo(CodigoErro::Interno)
        })?;
    let gravar = async {
        // Uma foto ativa por produto: a anterior sai na mesma transacao (produto travado contra
        // envios simultaneos).
        if meta.entidade == TipoEntidadeDocumento::Produto {
            // fetch_one: produto sumido vira 404 em vez de seguir sem trava.
            sqlx::query("SELECT 1 FROM produto WHERE id = $1 FOR NO KEY UPDATE")
                .bind(meta.entidade_id)
                .fetch_one(&mut *tx)
                .await?;
            let anteriores: Vec<Uuid> = sqlx::query_scalar(
                "SELECT id FROM documento WHERE entidade = 'produto' AND entidade_id = $1 \
                 AND removido_em IS NULL FOR UPDATE",
            )
            .bind(meta.entidade_id)
            .fetch_all(&mut *tx)
            .await?;
            for anterior in anteriores {
                marcar_removido(&mut tx, &auth, &ip, anterior, None).await?;
            }
        }
        let l: LinhaDoc = sqlx::query_as(&format!(
            "WITH d AS (INSERT INTO documento (id, empresa_id, entidade, entidade_id, filial_id, \
                 tipo, nome_arquivo, content_type, tamanho, sha256, validade, chave_objeto, enviado_por) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING *) \
             {}",
            SELECT_DOC.replace("FROM documento d", "FROM d")
        ))
        .bind(id)
        .bind(auth.ctx.empresa_id)
        .bind(para_texto(&meta.entidade))
        .bind(meta.entidade_id)
        .bind(filial)
        .bind(&meta.tipo)
        .bind(&nome_arquivo)
        .bind(content_type)
        .bind(tamanho)
        .bind(&sha256)
        .bind(meta.validade)
        .bind(&chave)
        .bind(auth.ctx.usuario_id)
        .fetch_one(&mut *tx)
        .await?;
        let doc = saida(l);
        auditoria::registrar(
            &mut tx,
            &auth.ctx,
            Evento {
                acao: "criar",
                entidade: "documento",
                entidade_id: id.to_string(),
                antes: None,
                depois: Some(auditado(json!(doc))),
                filial_id: filial,
                ip: ip_de(&ip),
            },
        )
        .await?;
        tx.commit().await?;
        Ok::<_, ErroApi>(doc)
    }
    .await;
    match gravar {
        Ok(doc) => Ok((StatusCode::CREATED, axum::Json(doc))),
        Err(e) => {
            if let Err(e) = estado.arquivos.delete(&caminho).await {
                tracing::warn!(erro = %e, chave = %chave, "objeto orfao de documento nao apagado");
            }
            Err(e)
        }
    }
}

#[derive(Deserialize)]
pub struct FiltroDocumentos {
    entidade: TipoEntidadeDocumento,
    entidade_id: Uuid,
}

/// Documentos nao removidos do parceiro, da nota ou do colaborador (este so com
/// `rh.dados_sensiveis`; a leitura fica na auditoria como `ver_sensivel`), mais novos
/// primeiro.
#[utoipa::path(get, path = "/documentos", security(("bearer" = [])),
    params(("entidade" = TipoEntidadeDocumento, Query, description = "parceiro, nota, colaborador ou produto"),
           ("entidade_id" = Uuid, Query, description = "Id do parceiro, da nota, do colaborador ou do produto")),
    responses(
    (status = 200, body = Vec<DocumentoSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
))]
pub async fn listar(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Query(f): Query<FiltroDocumentos>,
) -> Result<axum::Json<Vec<DocumentoSaida>>, ErroApi> {
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    alvo(&mut tx, &auth, f.entidade, f.entidade_id, false).await?;
    let linhas: Vec<LinhaDoc> = sqlx::query_as(&format!(
        "{SELECT_DOC} WHERE d.entidade = $1 AND d.entidade_id = $2 AND d.removido_em IS NULL \
         ORDER BY d.criado_em DESC, d.id DESC"
    ))
    .bind(para_texto(&f.entidade))
    .bind(f.entidade_id)
    .fetch_all(&mut *tx)
    .await?;
    // Como `GET /colaboradores/{id}/sensiveis`: a lista ja diz que documentos existem.
    if f.entidade == TipoEntidadeDocumento::Colaborador {
        let filial: Option<Uuid> =
            sqlx::query_scalar("SELECT filial_id FROM colaborador WHERE id = $1")
                .bind(f.entidade_id)
                .fetch_one(&mut *tx)
                .await?;
        auditoria::registrar(
            &mut tx,
            &auth.ctx,
            Evento {
                acao: "ver_sensivel",
                entidade: "colaborador",
                entidade_id: f.entidade_id.to_string(),
                antes: None,
                depois: Some(json!({"documentos": linhas.len()})),
                filial_id: filial,
                ip: ip_de(&ip),
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(axum::Json(linhas.into_iter().map(saida).collect()))
}

#[derive(Deserialize)]
pub struct FiltroVencendo {
    dias: Option<i32>,
}

/// Documentos de parceiro com validade ate hoje + `dias` (vencidos inclusive).
#[utoipa::path(get, path = "/documentos/vencendo", security(("bearer" = [])),
    params(("dias" = Option<i32>, Query, description = "1-365, padrao 30")),
    responses(
    (status = 200, body = Vec<DocumentoSaida>),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 422, description = "DADOS_INVALIDOS (campo dias)"),
))]
pub async fn vencendo(
    State(estado): State<Estado>,
    auth: Autenticado,
    Query(f): Query<FiltroVencendo>,
) -> Result<axum::Json<Vec<DocumentoSaida>>, ErroApi> {
    auth.exigir(Permissao::FornecedorVer)?;
    let dias = f.dias.unwrap_or(30);
    if !(1..=365).contains(&dias) {
        return Err(ErroApi::com_campo(CodigoErro::DadosInvalidos, "dias"));
    }
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let v = vencendo_em(&mut tx, dias).await?;
    tx.commit().await?;
    Ok(axum::Json(v))
}

/// Documentos de fornecedor nao removidos com validade ate `current_date + dias` (vencidos inclusive).
pub(crate) async fn vencendo_em(
    tx: &mut PgConnection,
    dias: i32,
) -> Result<Vec<DocumentoSaida>, ErroApi> {
    let linhas: Vec<LinhaDoc> = sqlx::query_as(&format!(
        "{SELECT_DOC} WHERE d.entidade = 'parceiro' AND d.removido_em IS NULL \
         AND d.validade <= current_date + $1 ORDER BY d.validade, d.id"
    ))
    .bind(dias)
    .fetch_all(tx)
    .await?;
    Ok(linhas.into_iter().map(saida).collect())
}

/// Documento nao removido: `(entidade, entidade_id)`, com a linha travada se `travar`.
async fn documento(
    tx: &mut PgConnection,
    id: Uuid,
    travar: bool,
) -> Result<(TipoEntidadeDocumento, Uuid), ErroApi> {
    let (entidade, entidade_id): (String, Uuid) = sqlx::query_as(&format!(
        "SELECT entidade, entidade_id FROM documento WHERE id = $1 AND removido_em IS NULL{}",
        if travar { " FOR UPDATE" } else { "" }
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    Ok((do_texto(entidade), entidade_id))
}

/// Conteudo do documento. O download e auditado (`baixar`) e gravado antes da resposta.
#[utoipa::path(get, path = "/documentos/{id}/conteudo", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do documento")),
    responses(
    (status = 200, description = "Bytes do arquivo, com Content-Type gravado e Content-Disposition attachment"),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO (inexistente, removido ou nota de outra filial)"),
))]
pub async fn conteudo(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<Response, ErroApi> {
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let (entidade, entidade_id) = documento(&mut tx, id, false).await?;
    let filial = alvo(&mut tx, &auth, entidade, entidade_id, false).await?;
    let (nome, content_type, chave, sha256): (String, String, String, String) = sqlx::query_as(
        "SELECT nome_arquivo, content_type, chave_objeto, sha256 FROM documento WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    // Audita a tentativa: a linha fica gravada mesmo se a leitura do armazenamento falhar.
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "baixar",
            entidade: "documento",
            entidade_id: id.to_string(),
            antes: None,
            depois: Some(auditado(json!({
                "entidade": entidade,
                "entidade_id": entidade_id,
                "nome_arquivo": nome,
                "sha256": sha256,
            }))),
            filial_id: filial,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    let objeto = estado
        .arquivos
        .get(&Caminho::from(chave.as_str()))
        .await
        .map_err(|e| {
            tracing::error!(erro = %e, documento = %id, "falha ao ler documento do armazenamento");
            ErroApi::novo(CodigoErro::Interno)
        })?;
    Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_DISPOSITION, disposicao(&nome))
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        // Arquivo de terceiro: sem cache intermediario e, se aberto no navegador, sem script.
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_SECURITY_POLICY, "sandbox")
        .body(Body::from_stream(objeto.into_stream()))
        .map_err(|_| ErroApi::novo(CodigoErro::Interno))
}

/// Remove o documento (marca `removido_em`; o objeto fica guardado).
#[utoipa::path(delete, path = "/documentos/{id}", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Id do documento")),
    responses(
    (status = 204, description = "Removido"),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO"),
))]
pub async fn remover(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ErroApi> {
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let (entidade, entidade_id) = documento(&mut tx, id, true).await?;
    let filial = alvo(&mut tx, &auth, entidade, entidade_id, true).await?;
    marcar_removido(&mut tx, &auth, &ip, id, filial).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Marca o documento (ja travado) como removido e audita `excluir` com o antes.
async fn marcar_removido(
    tx: &mut PgConnection,
    auth: &Autenticado,
    ip: &Ip,
    id: Uuid,
    filial: Option<Uuid>,
) -> Result<(), ErroApi> {
    let antes: LinhaDoc = sqlx::query_as(&format!("{SELECT_DOC} WHERE d.id = $1"))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let removido_em: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE documento SET removido_em = now(), removido_por = $2 WHERE id = $1 \
         RETURNING removido_em",
    )
    .bind(id)
    .bind(auth.ctx.usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    auditoria::registrar(
        &mut *tx,
        &auth.ctx,
        Evento {
            acao: "excluir",
            entidade: "documento",
            entidade_id: id.to_string(),
            antes: Some(auditado(json!(saida(antes)))),
            depois: Some(
                json!({ "removido_em": removido_em, "removido_por": auth.ctx.usuario_id }),
            ),
            filial_id: filial,
            ip: ip_de(ip),
        },
    )
    .await?;
    Ok(())
}
