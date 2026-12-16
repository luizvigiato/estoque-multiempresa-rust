//! `GET /relatorios/{tipo}`: cada relatorio vira uma `Tabela` com celulas ja formatadas em
//! pt-BR, montada a partir das mesmas consultas das telas. A previa JSON nao e auditada.
//!
//! Teto: toda consulta busca no maximo `LIMITE_LINHAS + 1` linhas; a linha a mais so diz
//! que o relatorio passou do teto (`RELATORIO_GRANDE_DEMAIS`), sem carregar o resto.
//!
//! Fuso: a transacao passa para `FUSO` (`usar_fuso`); o periodo `de`/`ate` vira instantes
//! e as horas sao formatadas pelo banco nesse fuso, como o app mostra.
use std::collections::HashMap;

use axum::{
    body::Body,
    extract::State,
    http::header,
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use dominio::{
    auditoria::FiltroAuditoria,
    erros::CodigoErro,
    estoque::{MovimentacaoSaida, TipoMovimentacao},
    formato::{data, decimal_para_texto, quantidade},
    fornecedores::{Classe, SituacaoFornecedor},
    permissoes::Permissao,
    relatorios::{
        Alinhamento, Coluna, FiltroRelatorio, FormatoRelatorio, LIMITE_LINHAS, LINHAS_PREVIA, Par,
        Tabela, TipoRelatorio, csv,
    },
};
use rust_decimal::Decimal;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    Ip,
    auditoria::consultar,
    estoque::{FiltroMov, consultar_lotes, consultar_saldos, linha, movimentacoes},
    ip_de, para_texto,
    produtos::opcional,
    qualidade::ranking_ordenado,
};
use crate::{
    arquivos::disposicao,
    auditoria::{self, Evento},
    auth::Autenticado,
    db::tenant::iniciar,
    erro::{ErroApi, Path, Query},
    estado::Estado,
    pdf::pdf,
};

use Alinhamento::{Direita as D, Esquerda as E};

/// Linhas buscadas por relatorio: uma a mais que o teto.
#[expect(clippy::cast_possible_wrap, reason = "10 001 cabe em i64")]
const BUSCA: i64 = LIMITE_LINHAS as i64 + 1;

// shortcut: fuso fixo do Brasil; virar configuracao da empresa quando houver cliente em outro fuso.
const FUSO: &str = "America/Sao_Paulo";

/// Datas (`current_date`, `::date`) e horas da transacao no fuso dos relatorios.
pub(crate) async fn usar_fuso(tx: &mut PgConnection) -> Result<(), ErroApi> {
    sqlx::query("SELECT set_config('TimeZone', $1, true)")
        .bind(FUSO)
        .execute(tx)
        .await?;
    Ok(())
}

fn colunas(c: &[(&str, &str, Alinhamento)]) -> Vec<Coluna> {
    c.iter()
        .map(|&(codigo, rotulo, alinhamento)| Coluna {
            codigo: codigo.to_owned(),
            rotulo: rotulo.to_owned(),
            alinhamento,
        })
        .collect()
}

fn par(rotulo: &str, valor: impl Into<String>) -> Par {
    Par {
        rotulo: rotulo.to_owned(),
        valor: valor.into(),
    }
}

fn invalido(campo: &str) -> ErroApi {
    ErroApi::com_campo(CodigoErro::DadosInvalidos, campo)
}

/// Recusa acima do teto; `campo` e `de` quando o relatorio tem periodo.
fn conferir<T>(v: &[T], periodo: bool) -> Result<(), ErroApi> {
    if v.len() <= LIMITE_LINHAS {
        Ok(())
    } else if periodo {
        Err(ErroApi::com_campo(CodigoErro::RelatorioGrandeDemais, "de"))
    } else {
        Err(ErroApi::novo(CodigoErro::RelatorioGrandeDemais))
    }
}

fn tabela(
    tipo: TipoRelatorio,
    titulo: &str,
    filtros: Vec<Par>,
    colunas: Vec<Coluna>,
    linhas: Vec<Vec<String>>,
    totais: Vec<Par>,
) -> Tabela {
    Tabela {
        tipo,
        titulo: titulo.to_owned(),
        filtros,
        colunas,
        total_linhas: i64::try_from(linhas.len()).unwrap_or(i64::MAX),
        linhas,
        totais,
    }
}

fn dinheiro(d: Decimal) -> String {
    decimal_para_texto(d, 2)
}

fn opcional_txt(s: Option<&str>) -> String {
    s.unwrap_or_default().to_owned()
}

fn rotulo_tipo(t: TipoMovimentacao) -> &'static str {
    match t {
        TipoMovimentacao::Entrada => "Entrada",
        TipoMovimentacao::Saida => "Saída",
        TipoMovimentacao::Ajuste => "Ajuste",
        TipoMovimentacao::TransferenciaSaida => "Transferência (saída)",
        TipoMovimentacao::TransferenciaEntrada => "Transferência (entrada)",
        TipoMovimentacao::PerdaTransito => "Perda em trânsito",
        TipoMovimentacao::Estorno => "Estorno",
    }
}

fn rotulo_situacao(s: SituacaoFornecedor) -> &'static str {
    match s {
        SituacaoFornecedor::EmHomologacao => "Em homologação",
        SituacaoFornecedor::Ativo => "Ativo",
        SituacaoFornecedor::Bloqueado => "Bloqueado",
        SituacaoFornecedor::Inativo => "Inativo",
    }
}

fn rotulo_classe(c: Classe) -> &'static str {
    match c {
        Classe::A => "A",
        Classe::B => "B",
        Classe::C => "C",
    }
}

async fn nome_filial(tx: &mut PgConnection, id: Uuid) -> Result<String, ErroApi> {
    Ok(sqlx::query_scalar("SELECT nome FROM filial WHERE id = $1")
        .bind(id)
        .fetch_one(tx)
        .await?)
}

/// Periodo obrigatorio validado e os instantes `[inicio de de, fim de ate]` no fuso do banco.
async fn periodo(
    tx: &mut PgConnection,
    f: &FiltroRelatorio,
) -> Result<(Par, DateTime<Utc>, DateTime<Utc>), ErroApi> {
    let (de, ate) = f
        .periodo(true)
        .map_err(invalido)?
        .ok_or_else(|| invalido("de"))?;
    let (inicio, fim): (DateTime<Utc>, DateTime<Utc>) = sqlx::query_as(
        "SELECT $1::date::timestamptz, ($2::date + 1)::timestamptz - interval '1 microsecond'",
    )
    .bind(de)
    .bind(ate)
    .fetch_one(tx)
    .await?;
    Ok((
        par("Período", format!("{} a {}", data(de), data(ate))),
        inicio,
        fim,
    ))
}

/// `dd/mm/aaaa hh:mm:ss` no fuso do banco, na mesma ordem.
async fn datas_horas(
    tx: &mut PgConnection,
    instantes: Vec<DateTime<Utc>>,
) -> Result<Vec<String>, ErroApi> {
    Ok(sqlx::query_scalar(
        "SELECT to_char(t, 'DD/MM/YYYY HH24:MI:SS') \
         FROM unnest($1::timestamptz[]) WITH ORDINALITY AS x(t, i) ORDER BY i",
    )
    .bind(instantes)
    .fetch_all(tx)
    .await?)
}

/// Monta o relatorio inteiro (ate `LIMITE_LINHAS` linhas), conferindo as permissoes:
/// `relatorio.ver` mais a do dado.
pub(crate) async fn montar(
    tx: &mut PgConnection,
    auth: &Autenticado,
    tipo: TipoRelatorio,
    f: &FiltroRelatorio,
) -> Result<Tabela, ErroApi> {
    auth.exigir(Permissao::RelatorioVer)?;
    usar_fuso(&mut *tx).await?;
    match tipo {
        TipoRelatorio::PosicaoEstoque => posicao(tx, auth, f).await,
        TipoRelatorio::Movimentacoes => movimentacoes_periodo(tx, auth, f).await,
        TipoRelatorio::AbaixoMinimo => abaixo_minimo(tx, auth).await,
        TipoRelatorio::Vencendo => vencendo(tx, auth, f).await,
        TipoRelatorio::HistoricoProduto => historico(tx, auth, f).await,
        TipoRelatorio::RankingFornecedores => ranking(tx, auth).await,
        TipoRelatorio::Auditoria => trilha(tx, auth, f).await,
    }
}

/// Filial ativa com `produto.ver` nela.
fn filial_com_produto(auth: &Autenticado) -> Result<Uuid, ErroApi> {
    let filial = auth.filial()?;
    auth.exigir(Permissao::ProdutoVer)?;
    Ok(filial)
}

async fn posicao(
    tx: &mut PgConnection,
    auth: &Autenticado,
    f: &FiltroRelatorio,
) -> Result<Tabela, ErroApi> {
    let (filiais, filtro) = if f.todas == Some(true) {
        // Global: todas as ativas; senao so as filiais onde ha produto.ver.
        let filiais = auth.filiais_com(Permissao::ProdutoVer);
        if filiais.as_ref().is_some_and(Vec::is_empty) {
            return Err(ErroApi::novo(CodigoErro::PermissaoNegada));
        }
        (filiais, par("Filiais", "Todas as permitidas"))
    } else {
        let filial = filial_com_produto(auth)?;
        let nome = nome_filial(tx, filial).await?;
        (Some(vec![filial]), par("Filial", nome))
    };
    let v = consultar_saldos(tx, filiais.as_deref(), None, false, Some(BUSCA)).await?;
    conferir(&v, false)?;
    let total: Decimal = v.iter().map(|l| l.saldo.valor).sum();
    let linhas = v
        .into_iter()
        .map(|l| {
            let s = l.saldo;
            vec![
                l.filial_nome,
                s.codigo,
                s.descricao,
                para_texto(&s.unidade),
                quantidade(s.quantidade),
                dinheiro(s.custo_medio),
                dinheiro(s.valor),
            ]
        })
        .collect();
    Ok(tabela(
        TipoRelatorio::PosicaoEstoque,
        "Posição de estoque",
        vec![filtro],
        colunas(&[
            ("filial", "Filial", E),
            ("codigo", "Código", E),
            ("descricao", "Descrição", E),
            ("unidade", "Unidade", E),
            ("quantidade", "Quantidade", D),
            ("custo_medio", "Custo médio", D),
            ("valor", "Valor", D),
        ]),
        linhas,
        vec![par("Valor total", dinheiro(total))],
    ))
}

/// Celulas comuns de uma movimentacao: data/hora ja formatada, depois `meio`, depois valores.
fn celulas_mov(
    m: &MovimentacaoSaida,
    data_hora: String,
    meio: impl IntoIterator<Item = String>,
) -> Vec<String> {
    let mut l = vec![data_hora];
    l.extend(meio);
    l.extend([
        opcional_txt(m.lote_codigo.as_deref()),
        m.series.join(", "),
        quantidade(m.quantidade),
        dinheiro(m.custo_unitario),
        dinheiro(m.valor),
        opcional_txt(m.usuario_email.as_deref()),
    ]);
    l
}

async fn movimentacoes_periodo(
    tx: &mut PgConnection,
    auth: &Autenticado,
    f: &FiltroRelatorio,
) -> Result<Tabela, ErroApi> {
    let filial = filial_com_produto(auth)?;
    let tipo = opcional(f.tipo.as_deref())
        .map(|t| {
            serde_json::from_value::<TipoMovimentacao>(serde_json::Value::String(t))
                .map_err(|_| invalido("tipo"))
        })
        .transpose()?;
    let (filtro_periodo, de, ate) = periodo(tx, f).await?;
    let v = movimentacoes(
        tx,
        FiltroMov {
            filiais: Some(&[filial]),
            de: Some(de),
            ate: Some(ate),
            tipo,
            limite: Some(BUSCA),
            ..Default::default()
        },
    )
    .await?;
    conferir(&v, true)?;
    let ids: Vec<Uuid> = v.iter().map(|m| m.id).collect();
    let produtos: HashMap<Uuid, (String, String)> = sqlx::query_as::<_, (Uuid, String, String)>(
        "SELECT m.id, p.codigo, p.descricao FROM movimentacao m \
         JOIN produto p ON p.id = m.produto_id WHERE m.id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|(id, c, d)| (id, (c, d)))
    .collect();
    let horas = datas_horas(tx, v.iter().map(|m| m.criado_em).collect()).await?;
    let linhas = v
        .into_iter()
        .zip(horas)
        .map(|(m, h)| {
            let (codigo, descricao) = produtos.get(&m.id).cloned().unwrap_or_default();
            let tipo = rotulo_tipo(m.tipo).to_owned();
            celulas_mov(&m, h, [tipo, codigo, descricao])
        })
        .collect();
    let mut filtros = vec![
        par("Filial", nome_filial(tx, filial).await?),
        filtro_periodo,
    ];
    if let Some(t) = tipo {
        filtros.push(par("Tipo", rotulo_tipo(t)));
    }
    Ok(tabela(
        TipoRelatorio::Movimentacoes,
        "Movimentações por período",
        filtros,
        colunas(&[
            ("data_hora", "Data/hora", E),
            ("tipo", "Tipo", E),
            ("codigo", "Código", E),
            ("descricao", "Descrição", E),
            ("lote", "Lote", E),
            ("series", "Séries", E),
            ("quantidade", "Quantidade", D),
            ("custo_unitario", "Custo unitário", D),
            ("valor", "Valor", D),
            ("usuario", "Usuário", E),
        ]),
        linhas,
        vec![],
    ))
}

async fn abaixo_minimo(tx: &mut PgConnection, auth: &Autenticado) -> Result<Tabela, ErroApi> {
    let filial = filial_com_produto(auth)?;
    let v = consultar_saldos(tx, Some(&[filial]), None, true, Some(BUSCA)).await?;
    conferir(&v, false)?;
    let linhas = v
        .into_iter()
        .map(|l| {
            let s = l.saldo;
            let minimo = s.minimo.unwrap_or_default();
            vec![
                s.codigo,
                s.descricao,
                para_texto(&s.unidade),
                quantidade(s.quantidade),
                quantidade(minimo),
                quantidade(minimo - s.quantidade),
            ]
        })
        .collect();
    Ok(tabela(
        TipoRelatorio::AbaixoMinimo,
        "Produtos abaixo do mínimo",
        vec![par("Filial", nome_filial(tx, filial).await?)],
        colunas(&[
            ("codigo", "Código", E),
            ("descricao", "Descrição", E),
            ("unidade", "Unidade", E),
            ("quantidade", "Quantidade", D),
            ("minimo", "Mínimo", D),
            ("falta", "Falta", D),
        ]),
        linhas,
        vec![],
    ))
}

async fn vencendo(
    tx: &mut PgConnection,
    auth: &Autenticado,
    f: &FiltroRelatorio,
) -> Result<Tabela, ErroApi> {
    let filial = filial_com_produto(auth)?;
    let dias = f.dias.unwrap_or(30);
    if !(1..=365).contains(&dias) {
        return Err(invalido("dias"));
    }
    let v = consultar_lotes(tx, filial, None, Some(i32::from(dias)), Some(BUSCA)).await?;
    conferir(&v, false)?;
    let linhas = v
        .into_iter()
        .map(|l| {
            vec![
                l.produto_codigo,
                l.produto_descricao,
                l.lote.codigo,
                l.lote.validade.map(data).unwrap_or_default(),
                quantidade(l.lote.quantidade),
            ]
        })
        .collect();
    Ok(tabela(
        TipoRelatorio::Vencendo,
        "Lotes próximos ao vencimento",
        vec![
            par("Filial", nome_filial(tx, filial).await?),
            par(
                "Vencendo em até",
                format!("{dias} dias (vencidos inclusive)"),
            ),
        ],
        colunas(&[
            ("codigo", "Código", E),
            ("descricao", "Descrição", E),
            ("lote", "Lote", E),
            ("validade", "Validade", E),
            ("quantidade", "Quantidade", D),
        ]),
        linhas,
        vec![],
    ))
}

async fn historico(
    tx: &mut PgConnection,
    auth: &Autenticado,
    f: &FiltroRelatorio,
) -> Result<Tabela, ErroApi> {
    let produto = f.produto_id.ok_or_else(|| invalido("produto_id"))?;
    let serie = opcional(f.serie.as_deref());
    let v = linha(tx, auth, produto, serie.as_deref(), Some(BUSCA)).await?;
    conferir(&v, false)?;
    let (codigo, descricao): (String, String) =
        sqlx::query_as("SELECT codigo, descricao FROM produto WHERE id = $1")
            .bind(produto)
            .fetch_one(&mut *tx)
            .await?;
    let horas = datas_horas(tx, v.iter().map(|m| m.criado_em).collect()).await?;
    let linhas = v
        .into_iter()
        .zip(horas)
        .map(|(m, h)| {
            let meio = [m.filial_nome.clone(), rotulo_tipo(m.tipo).to_owned()];
            celulas_mov(&m, h, meio)
        })
        .collect();
    let mut filtros = vec![par("Produto", format!("{codigo} — {descricao}"))];
    if let Some(s) = serie {
        filtros.push(par("Série", s));
    }
    Ok(tabela(
        TipoRelatorio::HistoricoProduto,
        "Histórico do produto",
        filtros,
        colunas(&[
            ("data_hora", "Data/hora", E),
            ("filial", "Filial", E),
            ("tipo", "Tipo", E),
            ("lote", "Lote", E),
            ("series", "Séries", E),
            ("quantidade", "Quantidade", D),
            ("custo_unitario", "Custo unitário", D),
            ("valor", "Valor", D),
            ("usuario", "Usuário", E),
        ]),
        linhas,
        vec![],
    ))
}

async fn ranking(tx: &mut PgConnection, auth: &Autenticado) -> Result<Tabela, ErroApi> {
    auth.exigir(Permissao::FornecedorVer)?;
    let v = ranking_ordenado(tx, Some(BUSCA)).await?;
    conferir(&v, false)?;
    let nota = |n: Option<Decimal>| n.map(dinheiro).unwrap_or_default();
    let linhas = v
        .into_iter()
        .enumerate()
        .map(|(i, q)| {
            vec![
                (i + 1).to_string(),
                q.nome,
                rotulo_situacao(q.situacao).to_owned(),
                nota(q.nota_automatica),
                nota(q.nota_manual),
                nota(q.nota),
                q.classe.map(rotulo_classe).unwrap_or_default().to_owned(),
                q.conferencias.to_string(),
                q.avaliacoes.to_string(),
            ]
        })
        .collect();
    Ok(tabela(
        TipoRelatorio::RankingFornecedores,
        "Ranking de fornecedores",
        vec![],
        colunas(&[
            ("posicao", "Posição", D),
            ("fornecedor", "Fornecedor", E),
            ("situacao", "Situação", E),
            ("nota_automatica", "Nota automática", D),
            ("nota_manual", "Nota manual", D),
            ("nota", "Nota final", D),
            ("classe", "Classe", E),
            ("conferencias", "Conferências", D),
            ("avaliacoes", "Avaliações", D),
        ]),
        linhas,
        vec![],
    ))
}

async fn trilha(
    tx: &mut PgConnection,
    auth: &Autenticado,
    f: &FiltroRelatorio,
) -> Result<Tabela, ErroApi> {
    auth.exigir_global(Permissao::AuditoriaVer)?;
    let (filtro_periodo, de, ate) = periodo(tx, f).await?;
    let entidade = opcional(f.entidade.as_deref());
    let v = consultar(
        tx,
        &FiltroAuditoria {
            entidade: entidade.clone(),
            usuario_id: f.usuario_id,
            de: Some(de),
            ate: Some(ate),
            ..Default::default()
        },
        BUSCA,
    )
    .await?;
    conferir(&v, true)?;
    let horas = datas_horas(tx, v.iter().map(|i| i.criado_em).collect()).await?;
    let linhas = v
        .into_iter()
        .zip(horas)
        .map(|(i, h)| {
            vec![
                h,
                opcional_txt(i.usuario_email.as_deref()),
                i.acao,
                i.entidade,
                i.entidade_id,
                opcional_txt(i.ip.as_deref()),
            ]
        })
        .collect();
    let mut filtros = vec![filtro_periodo];
    if let Some(e) = entidade {
        filtros.push(par("Entidade", e));
    }
    if let Some(u) = f.usuario_id {
        let email: Option<String> = sqlx::query_scalar("SELECT email FROM usuario WHERE id = $1")
            .bind(u)
            .fetch_optional(&mut *tx)
            .await?;
        filtros.push(par("Usuário", email.unwrap_or_else(|| u.to_string())));
    }
    Ok(tabela(
        TipoRelatorio::Auditoria,
        "Trilha de auditoria",
        filtros,
        colunas(&[
            ("data_hora", "Data/hora", E),
            ("usuario", "Usuário", E),
            ("acao", "Ação", E),
            ("entidade", "Entidade", E),
            ("entidade_id", "Id da entidade", E),
            ("ip", "IP", E),
        ]),
        linhas,
        vec![],
    ))
}

/// Previa do relatorio (JSON): as primeiras `LINHAS_PREVIA` linhas e o total em `total_linhas`.
/// Com `formato=csv|pdf`, o relatorio inteiro para download, auditado (`exportar`).
/// Cada relatorio exige `relatorio.ver` e a permissao do dado (veja `TipoRelatorio`).
#[utoipa::path(get, path = "/relatorios/{tipo}", security(("bearer" = [])),
    params(("tipo" = TipoRelatorio, Path, description = "Relatorio"), FiltroRelatorio),
    responses(
    (status = 200, description = "formato=json: Tabela; csv: text/csv (UTF-8 com BOM, `;`); \
        pdf: application/pdf. Arquivos com Content-Disposition attachment", body = Tabela),
    (status = 403, description = "PERMISSAO_NEGADA"),
    (status = 404, description = "NAO_ENCONTRADO (tipo desconhecido; historico: produto inexistente)"),
    (status = 422, description = "FILIAL_OBRIGATORIA; RELATORIO_GRANDE_DEMAIS (campo de, ou nulo sem periodo); \
        DADOS_INVALIDOS (campo de, ate, tipo, dias ou produto_id; parametro malformado)"),
))]
pub async fn relatorio(
    State(estado): State<Estado>,
    ip: Ip,
    auth: Autenticado,
    Path(tipo): Path<TipoRelatorio>,
    Query(f): Query<FiltroRelatorio>,
) -> Result<Response, ErroApi> {
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    let mut t = montar(&mut tx, &auth, tipo, &f).await?;
    if f.formato == FormatoRelatorio::Json {
        tx.commit().await?;
        t.linhas.truncate(LINHAS_PREVIA);
        return Ok(axum::Json(t).into_response());
    }
    // Hora e data do banco no fuso de `usar_fuso` (mesma fonte dos filtros de periodo).
    let (empresa, email, agora, hoje): (String, String, String, String) = sqlx::query_as(
        "SELECT e.nome_fantasia, u.email, to_char(now(), 'DD/MM/YYYY HH24:MI'), \
                to_char(current_date, 'YYYY-MM-DD') \
         FROM empresa e, usuario u WHERE e.id = $1 AND u.id = $2",
    )
    .bind(auth.ctx.empresa_id)
    .bind(auth.ctx.usuario_id)
    .fetch_one(&mut *tx)
    .await?;
    let codigo = serde_json::to_value(tipo)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    auditoria::registrar(
        &mut tx,
        &auth.ctx,
        Evento {
            acao: "exportar",
            entidade: "relatorio",
            entidade_id: codigo.clone(),
            antes: None,
            depois: Some(
                json!({"formato": f.formato, "filtros": t.filtros, "linhas": t.linhas.len()}),
            ),
            filial_id: auth.filial_ativa,
            ip: ip_de(&ip),
        },
    )
    .await?;
    tx.commit().await?;
    let (corpo, extensao, tipo_conteudo) = if f.formato == FormatoRelatorio::Csv {
        (csv(&t), "csv", "text/csv; charset=utf-8")
    } else {
        // ~10 000 linhas sao CPU por algumas dezenas de ms: fora das threads do runtime.
        let corpo = tokio::task::spawn_blocking(move || pdf(&t, &empresa, &email, &agora))
            .await
            .map_err(|_| ErroApi::novo(CodigoErro::Interno))?;
        (corpo, "pdf", "application/pdf")
    };
    let nome = format!("{codigo}-{hoje}.{extensao}");
    Response::builder()
        .header(header::CONTENT_TYPE, tipo_conteudo)
        .header(header::CONTENT_DISPOSITION, disposicao(&nome))
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(corpo))
        .map_err(|_| ErroApi::novo(CodigoErro::Interno))
}
