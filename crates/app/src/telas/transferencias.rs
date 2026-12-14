//! Tela Transferencias: enviadas/recebidas pela filial ativa (`GET /transferencias`), nova
//! (`POST /transferencias`, itens em `telas::itens`), detalhe, recebimento conferido no destino
//! (`POST /transferencias/{id}/receber`) e cancelamento na origem (`.../cancelar`).
use super::estoque::{curto, data_hora};
use super::itens;
use super::shell::{Shell, erro_campo, modelo};
use crate::cliente::ErroCliente;
use crate::estado::erros::tratar_erro;
use crate::formato::{decimal_de_texto, decimal_para_campo, decimal_para_texto, moeda};
use crate::{
    AppWindow, DetalheTransferencia, ErroCampo, ItemNotaUi, ItemRecebimentoUi, ItemSerie, ItensUi,
    LinhaItemTransferencia, LinhaTransferencia, TransferenciasUi,
};
use dominio::{
    estoque::{
        Direcao, FiltroTransferencias, ItemRecebimento, ItemTransferenciaEntrada,
        ItemTransferenciaSaida, RecebimentoEntrada, SituacaoTransferencia, TransferenciaEntrada,
        TransferenciaSaida,
    },
    permissoes::Permissao,
    produtos::{ErroQuantidade, Unidade, validar_quantidade},
};
use rust_decimal::{Decimal, RoundingStrategy};
use slint::{ComponentHandle, Model, SharedString};
use uuid::Uuid;

/// Campos do editor que a API (ou a validacao local) pode apontar, alem de `itens[i].x`.
const CAMPOS: &[&str] = &["destino_id", "itens"];

/// Lista carregada (o detalhe sai dela), transferencia do detalhe e destinos do editor.
/// Cada carga tem seu numero de sequencia: so a resposta mais recente e aceita.
#[derive(Default)]
pub(crate) struct Consulta {
    seq: u64,
    seq_destinos: u64,
    lista: Vec<TransferenciaSaida>,
    detalhe: Option<TransferenciaSaida>,
    /// Ids das opcoes do combo de destino.
    destinos: Vec<Uuid>,
    /// Unidade de cada item do recebimento aberto (mesma ordem de `detalhe.itens`).
    unidades: Vec<Unidade>,
}

/// O que a filial ativa pode fazer com a transferencia (alem da permissao).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Acoes {
    pub receber: bool,
    pub cancelar: bool,
}

/// Receber so no destino e cancelar so na origem, ambos enquanto em transito.
#[must_use]
pub fn acoes_disponiveis(t: &TransferenciaSaida, filial_ativa: Uuid) -> Acoes {
    let pendente = t.situacao == SituacaoTransferencia::Pendente;
    Acoes {
        receber: pendente && t.destino_id == filial_ativa,
        cancelar: pendente && t.origem_id == filial_ativa,
    }
}

fn situacao(s: SituacaoTransferencia) -> i32 {
    match s {
        SituacaoTransferencia::Pendente => 0,
        SituacaoTransferencia::Recebida => 1,
        SituacaoTransferencia::Cancelada => 2,
    }
}

/// Quantidade sem zeros a direita (ate 4 casas).
fn qtd(q: Decimal) -> String {
    decimal_para_texto(q, q.normalize().scale().min(4))
}

fn valor(q: Decimal, custo: Decimal) -> Decimal {
    (q * custo).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

fn valor_enviado(t: &TransferenciaSaida) -> Decimal {
    t.itens
        .iter()
        .map(|i| valor(i.quantidade, i.custo_unitario))
        .sum()
}

#[must_use]
pub fn linha_da_transferencia(t: &TransferenciaSaida, filial_ativa: Uuid) -> LinhaTransferencia {
    let itens: Vec<String> = t
        .itens
        .iter()
        .map(|i| format!("{} ({})", i.produto_descricao, qtd(i.quantidade)))
        .collect();
    LinhaTransferencia {
        id: t.id.to_string().into(),
        codigo: curto(t.id).into(),
        data: data_hora(t.criado_em).into(),
        filial: if t.origem_id == filial_ativa {
            &t.destino_nome
        } else {
            &t.origem_nome
        }
        .as_str()
        .into(),
        itens: itens.join(", ").into(),
        situacao: situacao(t.situacao),
        valor: moeda(valor_enviado(t)).into(),
    }
}

fn lote_ou_series(i: &ItemTransferenciaSaida) -> String {
    i.lote_codigo.clone().unwrap_or_else(|| i.series.join(", "))
}

fn detalhe_da_transferencia(
    t: &TransferenciaSaida,
) -> (DetalheTransferencia, Vec<LinhaItemTransferencia>) {
    let d = DetalheTransferencia {
        codigo: curto(t.id).into(),
        origem: t.origem_nome.as_str().into(),
        destino: t.destino_nome.as_str().into(),
        enviada_em: data_hora(t.criado_em).into(),
        recebida_em: t.recebido_em.map(data_hora).unwrap_or_default().into(),
        situacao: situacao(t.situacao),
        valor: moeda(valor_enviado(t)).into(),
    };
    let itens = t
        .itens
        .iter()
        .map(|i| LinhaItemTransferencia {
            produto: i.produto_descricao.as_str().into(),
            lote: lote_ou_series(i).into(),
            enviada: qtd(i.quantidade).into(),
            recebida: i.quantidade_recebida.map_or_else(|| "—".into(), qtd).into(),
            valor: moeda(valor(i.quantidade, i.custo_unitario)).into(),
            perda: i.quantidade_recebida.is_some_and(|r| r < i.quantidade),
        })
        .collect();
    (d, itens)
}

/// Linha do recebimento pre-preenchida com o que foi enviado (series todas marcadas).
fn item_de_recebimento(i: &ItemTransferenciaSaida) -> ItemRecebimentoUi {
    ItemRecebimentoUi {
        produto: i.produto_descricao.as_str().into(),
        lote: i.lote_codigo.as_deref().unwrap_or_default().into(),
        enviada: qtd(i.quantidade).into(),
        // Campo editavel: sem milhar, senao "1.000" seria lido como 1.
        recebida: decimal_para_campo(i.quantidade).into(),
        serie: !i.series.is_empty(),
        series: modelo(
            i.series
                .iter()
                .map(|n| ItemSerie {
                    numero: n.as_str().into(),
                    marcada: true,
                })
                .collect(),
        ),
    }
}

/// O que chegou do item: as series marcadas, ou a quantidade digitada (de 0 ao enviado).
fn recebido(
    i: &ItemTransferenciaSaida,
    ui: &ItemRecebimentoUi,
    unidade: Option<Unidade>,
) -> Result<(Decimal, Vec<String>), (&'static str, &'static str)> {
    if !i.series.is_empty() {
        let series: Vec<String> = ui
            .series
            .iter()
            .filter(|s| s.marcada)
            .map(|s| s.numero.into())
            .collect();
        return Ok((Decimal::from(series.len()), series));
    }
    let campo = "quantidade_recebida";
    if ui.recebida.trim().is_empty() {
        return Err((campo, "OBRIGATORIO"));
    }
    let q = decimal_de_texto(&ui.recebida)
        .filter(|q| !q.is_sign_negative())
        .ok_or((campo, "DADOS_INVALIDOS"))?;
    if q > i.quantidade {
        return Err((campo, "RECEBIDA_MAIOR"));
    }
    // Zero vale em qualquer unidade (nada chegou), como na API.
    match unidade
        .filter(|_| !q.is_zero())
        .map(|u| validar_quantidade(q, u))
    {
        Some(Err(ErroQuantidade::Fracionada)) => Err((campo, "QUANTIDADE_INTEIRA")),
        Some(Err(_)) => Err((campo, "DADOS_INVALIDOS")),
        _ => Ok((q, Vec::new())),
    }
}

/// Valor do que faltou, pelo custo do envio (como a perda em transito da API); `None` se
/// nada faltou ou se algum item ainda esta invalido.
fn perda(
    t: &TransferenciaSaida,
    ui: &[ItemRecebimentoUi],
    unidades: &[Unidade],
) -> Option<Decimal> {
    let mut total = Decimal::ZERO;
    let mut falta = false;
    for (k, (i, r)) in t.itens.iter().zip(ui).enumerate() {
        let (q, _) = recebido(i, r, unidades.get(k).copied()).ok()?;
        falta |= q < i.quantidade;
        total += valor(i.quantidade - q, i.custo_unitario);
    }
    falta.then_some(total)
}

/// Recebimento a partir do dialogo (itens na ordem de `t.itens`). Justificativa exigida se
/// algo faltou e omitida se nada faltou (a API recusa as duas coisas). `Err((campo, chave))`
/// na primeira validacao que falha, com o campo como a API o apontaria. `unidades` (uma por
/// item; vazia = desconhecidas) barra fracao em unidade inteira.
pub fn recebimento_da_ui(
    t: &TransferenciaSaida,
    ui: &[ItemRecebimentoUi],
    unidades: &[Unidade],
    justificativa: &str,
) -> Result<RecebimentoEntrada, (String, &'static str)> {
    let mut itens = Vec::with_capacity(t.itens.len());
    let mut falta = false;
    for (k, (i, r)) in t.itens.iter().zip(ui).enumerate() {
        let (q, series) = recebido(i, r, unidades.get(k).copied())
            .map_err(|(c, chave)| (format!("itens[{k}].{c}"), chave))?;
        falta |= q < i.quantidade;
        itens.push(ItemRecebimento {
            item_id: i.item_id,
            quantidade_recebida: q,
            series_recebidas: series,
        });
    }
    let justificativa = justificativa.trim();
    if falta && justificativa.is_empty() {
        return Err(("justificativa_perda".into(), "OBRIGATORIO"));
    }
    Ok(RecebimentoEntrada {
        itens,
        justificativa_perda: falta.then(|| justificativa.to_owned()),
    })
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<TransferenciasUi>();
    let filtro = s.com(|s, j, ()| filtrar(s, j));
    g.on_filtrar(move || filtro(()));
    let abrir = s.com(|s, j, ()| abrir_detalhe(s, j));
    g.on_abrir_detalhe(move || abrir(()));
    let nova = s.com(|s, j, ()| nova(s, j));
    g.on_nova(move || nova(()));
    let enviar = s.com(|s, j, ()| enviar(s, j));
    g.on_enviar(move || enviar(()));
    let abrir = s.com(|s, _, ()| abrir_recebimento(s));
    g.on_abrir_recebimento(move || abrir(()));
    let editado = s.com(|s, j, ()| recebimento_editado(s, j));
    g.on_recebimento_editado(move || editado(()));
    let receber = s.com(|s, j, ()| receber(s, j));
    g.on_receber(move || receber(()));
    let cancelar = s.com(|s, _, ()| cancelar(s));
    g.on_cancelar(move || cancelar(()));
}

/// Filial ativa e se pode transferir nela.
fn filial_e_permissao(s: &Shell) -> Option<(Option<Uuid>, bool)> {
    let e = s.estado.borrow();
    let sessao = e.sessao.as_ref()?;
    Some((
        sessao.filial_ativa,
        sessao.permissoes().contains(&Permissao::EstoqueTransferir),
    ))
}

/// Permissao e lista da filial ativa; volta do editor para a lista.
pub(crate) fn carregar(s: &Shell, j: &AppWindow) {
    let g = j.global::<TransferenciasUi>();
    let Some((filial, pode)) = filial_e_permissao(s) else {
        return;
    };
    g.set_sem_filial(filial.is_none());
    g.set_pode_transferir(pode && filial.is_some());
    g.set_editando(false);
    if filial.is_some() {
        filtrar(s, j);
    } else {
        let mut e = s.estado.borrow_mut();
        e.transferencias.seq += 1;
        e.transferencias.lista.clear();
        g.set_linhas(modelo(Vec::new()));
        g.set_selecionada(-1);
    }
}

/// Lista da aba (enviadas/recebidas) com o filtro de situacao.
pub(crate) fn filtrar(s: &Shell, j: &AppWindow) {
    let g = j.global::<TransferenciasUi>();
    let (cliente, filial, seq) = {
        let mut e = s.estado.borrow_mut();
        let (Some(cliente), Some(filial)) = (
            e.cliente_sessao(),
            e.sessao.as_ref().and_then(|s| s.filial_ativa),
        ) else {
            return;
        };
        e.transferencias.seq += 1;
        (cliente, filial, e.transferencias.seq)
    };
    let filtro = FiltroTransferencias {
        direcao: Some(if g.get_aba() == 1 {
            Direcao::Recebidas
        } else {
            Direcao::Enviadas
        }),
        situacao: match g.get_situacao() {
            1 => Some(SituacaoTransferencia::Pendente),
            2 => Some(SituacaoTransferencia::Recebida),
            3 => Some(SituacaoTransferencia::Cancelada),
            _ => None,
        },
    };
    s.carregar(
        async move { cliente.transferencias(&filtro).await },
        move |s, j, lista| {
            let mut e = s.estado.borrow_mut();
            if e.transferencias.seq != seq {
                return;
            }
            let g = j.global::<TransferenciasUi>();
            // Mantem selecionada a mesma transferencia (ex.: depois de receber).
            let antes = usize::try_from(g.get_selecionada())
                .ok()
                .and_then(|i| e.transferencias.lista.get(i))
                .map(|t| t.id);
            let selecionada = lista
                .iter()
                .position(|t| Some(t.id) == antes)
                .and_then(|i| i32::try_from(i).ok())
                .unwrap_or(-1);
            let linhas = lista
                .iter()
                .map(|t| linha_da_transferencia(t, filial))
                .collect();
            g.set_linhas(modelo(linhas));
            g.set_selecionada(selecionada);
            e.transferencias.lista = lista;
        },
    );
}

/// Mostra a transferencia no detalhe com as acoes que a filial ativa pode fazer.
fn mostrar_detalhe(s: &Shell, j: &AppWindow, t: TransferenciaSaida) {
    let g = j.global::<TransferenciasUi>();
    let Some((Some(filial), pode)) = filial_e_permissao(s) else {
        return;
    };
    let acoes = acoes_disponiveis(&t, filial);
    let (detalhe, itens) = detalhe_da_transferencia(&t);
    g.set_detalhe(detalhe);
    g.set_detalhe_itens(modelo(itens));
    g.set_pode_receber(pode && acoes.receber);
    g.set_pode_cancelar(pode && acoes.cancelar);
    s.estado.borrow_mut().transferencias.detalhe = Some(t);
}

/// Detalhe da selecionada, com os dados ja carregados na lista.
fn abrir_detalhe(s: &Shell, j: &AppWindow) {
    let g = j.global::<TransferenciasUi>();
    let t = usize::try_from(g.get_selecionada())
        .ok()
        .and_then(|i| s.estado.borrow().transferencias.lista.get(i).cloned());
    if let Some(t) = t {
        mostrar_detalhe(s, j, t);
        g.set_detalhe_aberto(true);
    }
}

/// Abre o editor e carrega as filiais ativas, menos a ativa, como destino.
fn nova(s: &Shell, j: &AppWindow) {
    let g = j.global::<TransferenciasUi>();
    let (cliente, origem, seq) = {
        let mut e = s.estado.borrow_mut();
        let (Some(cliente), Some(origem)) = (
            e.cliente_sessao(),
            e.sessao.as_ref().and_then(|s| s.filial_ativa),
        ) else {
            return;
        };
        e.transferencias.seq_destinos += 1;
        e.transferencias.destinos.clear();
        (cliente, origem, e.transferencias.seq_destinos)
    };
    j.global::<ErroCampo>().set_campo(SharedString::new());
    j.set_aviso(SharedString::new());
    g.set_opcoes_destino(modelo(Vec::new()));
    g.set_destino(-1);
    g.set_editando(true);
    s.carregar(
        async move { cliente.filiais().await },
        move |s, j, filiais| {
            let mut e = s.estado.borrow_mut();
            if e.transferencias.seq_destinos != seq {
                return;
            }
            let destinos: Vec<_> = filiais
                .into_iter()
                .filter(|f| f.ativa && f.id != origem)
                .collect();
            let g = j.global::<TransferenciasUi>();
            g.set_opcoes_destino(modelo(
                destinos.iter().map(|f| f.nome.as_str().into()).collect(),
            ));
            // Com um destino so, ja vem escolhido.
            g.set_destino(if destinos.len() == 1 { 0 } else { -1 });
            e.transferencias.destinos = destinos.into_iter().map(|f| f.id).collect();
        },
    );
    itens::abrir(s, j, false, false);
}

/// Transferencia a partir do editor; `Err((campo, chave))` na primeira validacao local.
fn transferencia_da_ui(
    s: &Shell,
    j: &AppWindow,
) -> Result<TransferenciaEntrada, (String, &'static str)> {
    let e = s.estado.borrow();
    let destino_id = usize::try_from(j.global::<TransferenciasUi>().get_destino())
        .ok()
        .and_then(|i| e.transferencias.destinos.get(i).copied())
        .ok_or(("destino_id".to_owned(), "OBRIGATORIO"))?;
    let linhas: Vec<ItemNotaUi> = j.global::<ItensUi>().get_itens().iter().collect();
    if linhas.is_empty() {
        return Err(("itens".to_owned(), "OBRIGATORIO"));
    }
    let itens = itens::itens_da_ui(&linhas, &e.itens.produtos, false)
        .map_err(|(i, c, k)| (format!("itens[{i}].{c}"), k))?
        .into_iter()
        .map(|i| ItemTransferenciaEntrada {
            produto_id: i.produto_id,
            quantidade: i.quantidade,
            lote_id: i.lote_id,
            series: i.series,
        })
        .collect();
    Ok(TransferenciaEntrada {
        destino_id,
        itens,
        observacao: None,
    })
}

fn enviar(s: &Shell, j: &AppWindow) {
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    let entrada = match transferencia_da_ui(s, j) {
        Ok(v) => v,
        Err((campo, chave)) => return itens::destacar(j, &campo, chave),
    };
    s.enviar(
        &[],
        // Erro volta como valor: campos `itens[i].x` nao cabem na lista fixa do shell.
        async move { Ok(cliente.criar_transferencia(&entrada).await) },
        |s, j, r| match r {
            Ok(_) => {
                let g = j.global::<TransferenciasUi>();
                g.set_editando(false);
                g.set_aba(0);
                g.set_selecionada(-1);
                j.set_aviso("TRANSFERENCIA_ENVIADA".into());
                filtrar(s, j);
            }
            Err(erro) => match tratar_erro(&erro) {
                (chave, Some(c), _)
                    if CAMPOS.contains(&c.as_str()) || itens::item_do_campo(&c).is_some() =>
                {
                    itens::destacar(j, &c, &chave);
                }
                _ => s.aviso_de_erro(j, &erro),
            },
        },
    );
}

/// Busca a unidade de cada produto (para barrar fracao em unidade inteira) e abre o dialogo
/// pre-preenchido com o que foi enviado.
fn abrir_recebimento(s: &Shell) {
    let (Some(cliente), Some(t)) = ({
        let e = s.estado.borrow();
        (e.cliente_sessao(), e.transferencias.detalhe.clone())
    }) else {
        return;
    };
    let ids: Vec<Uuid> = t.itens.iter().map(|i| i.produto_id).collect();
    s.carregar(
        async move {
            let mut unidades = Vec::with_capacity(ids.len());
            for id in ids {
                unidades.push(cliente.produto(id).await?.unidade);
            }
            Ok(unidades)
        },
        move |s, j, unidades| {
            let mut estado = s.estado.borrow_mut();
            // Outra transferencia aberta no meio: descarta.
            if estado.transferencias.detalhe.as_ref().map(|d| d.id) != Some(t.id) {
                return;
            }
            estado.transferencias.unidades = unidades;
            drop(estado);
            let g = j.global::<TransferenciasUi>();
            j.global::<ErroCampo>().set_campo(SharedString::new());
            g.set_recebimento_itens(modelo(t.itens.iter().map(item_de_recebimento).collect()));
            g.set_justificativa(SharedString::new());
            g.set_com_falta(false);
            g.set_perda(SharedString::new());
            g.set_recebimento_aberto(true);
        },
    );
}

/// Falta e valor da perda ao vivo (a justificativa aparece quando algo falta).
fn recebimento_editado(s: &Shell, j: &AppWindow) {
    let g = j.global::<TransferenciasUi>();
    let ui: Vec<ItemRecebimentoUi> = g.get_recebimento_itens().iter().collect();
    let estado = s.estado.borrow();
    let Some(t) = estado.transferencias.detalhe.as_ref() else {
        return;
    };
    let valor = perda(t, &ui, &estado.transferencias.unidades);
    g.set_com_falta(valor.is_some());
    g.set_perda(valor.map(moeda).unwrap_or_default().into());
}

/// Erro de receber/cancelar: ja recebida ou cancelada por outra pessoa vira um aviso claro e
/// a lista e recarregada; campos do recebimento sao destacados; o resto vai para o aviso.
fn erro_de_acao(s: &Shell, j: &AppWindow, erro: &ErroCliente) {
    let g = j.global::<TransferenciasUi>();
    match tratar_erro(erro) {
        (chave, _, _) if chave == "CONFLITO" => {
            g.set_recebimento_aberto(false);
            g.set_cancelamento_aberto(false);
            g.set_detalhe_aberto(false);
            j.set_aviso("TRANSFERENCIA_NAO_PENDENTE".into());
            filtrar(s, j);
        }
        (chave, Some(c), _) if c == "justificativa_perda" || c.starts_with("itens[") => {
            erro_campo(j, &c, &chave);
        }
        _ => s.aviso_de_erro(j, erro),
    }
}

fn receber(s: &Shell, j: &AppWindow) {
    let g = j.global::<TransferenciasUi>();
    let montado = {
        let estado = s.estado.borrow();
        let (Some(cliente), Some(t)) = (
            estado.cliente_sessao(),
            estado.transferencias.detalhe.as_ref(),
        ) else {
            return;
        };
        let ui: Vec<ItemRecebimentoUi> = g.get_recebimento_itens().iter().collect();
        recebimento_da_ui(
            t,
            &ui,
            &estado.transferencias.unidades,
            &g.get_justificativa(),
        )
        .map(|r| (cliente, t.id, r))
    };
    let (cliente, id, recebimento) = match montado {
        Ok(v) => v,
        Err((campo, chave)) => return erro_campo(j, &campo, chave),
    };
    s.enviar(
        &[],
        async move { Ok(cliente.receber_transferencia(id, &recebimento).await) },
        |s, j, r| match r {
            Ok(t) => {
                j.global::<TransferenciasUi>().set_recebimento_aberto(false);
                mostrar_detalhe(s, j, t);
                j.set_aviso("TRANSFERENCIA_RECEBIDA".into());
                filtrar(s, j);
            }
            Err(erro) => erro_de_acao(s, j, &erro),
        },
    );
}

fn cancelar(s: &Shell) {
    let (Some(cliente), Some(id)) = ({
        let e = s.estado.borrow();
        (
            e.cliente_sessao(),
            e.transferencias.detalhe.as_ref().map(|t| t.id),
        )
    }) else {
        return;
    };
    s.enviar(
        &[],
        async move { Ok(cliente.cancelar_transferencia(id).await) },
        |s, j, r| match r {
            Ok(t) => {
                j.global::<TransferenciasUi>()
                    .set_cancelamento_aberto(false);
                mostrar_detalhe(s, j, t);
                j.set_aviso("TRANSFERENCIA_CANCELADA".into());
                filtrar(s, j);
            }
            Err(erro) => erro_de_acao(s, j, &erro),
        },
    );
}

/// Esquece dados e filtros e fecha editor e dialogos (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<TransferenciasUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_aba(0);
    g.set_situacao(0);
    g.set_editando(false);
    g.set_opcoes_destino(modelo(Vec::new()));
    g.set_detalhe_aberto(false);
    g.set_detalhe_itens(modelo(Vec::new()));
    g.set_recebimento_aberto(false);
    g.set_recebimento_itens(modelo(Vec::new()));
    g.set_justificativa(SharedString::new());
    g.set_cancelamento_aberto(false);
}

#[cfg(test)]
mod testes {
    use super::*;
    use chrono::Utc;
    use rust_decimal_macros::dec;

    fn item(id: u128, quantidade: Decimal, series: &[&str]) -> ItemTransferenciaSaida {
        ItemTransferenciaSaida {
            item_id: Uuid::from_u128(id),
            produto_id: Uuid::from_u128(id + 100),
            produto_descricao: format!("Produto {id}"),
            quantidade,
            quantidade_recebida: None,
            custo_unitario: dec!(2.5),
            lote_codigo: None,
            series: series.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    fn transferencia(situacao: SituacaoTransferencia) -> TransferenciaSaida {
        TransferenciaSaida {
            id: Uuid::from_u128(1),
            origem_id: Uuid::from_u128(10),
            origem_nome: "Matriz".into(),
            destino_id: Uuid::from_u128(20),
            destino_nome: "Loja Norte".into(),
            situacao,
            criado_em: Utc::now(),
            recebido_em: None,
            itens: vec![item(1, dec!(4), &[]), item(2, dec!(2), &["S1", "S2"])],
        }
    }

    #[test]
    fn acoes_por_filial_e_situacao() {
        let (origem, destino, outra) = (Uuid::from_u128(10), Uuid::from_u128(20), Uuid::nil());
        let pendente = transferencia(SituacaoTransferencia::Pendente);
        let nenhuma = Acoes {
            receber: false,
            cancelar: false,
        };
        assert_eq!(
            acoes_disponiveis(&pendente, origem),
            Acoes {
                receber: false,
                cancelar: true
            }
        );
        assert_eq!(
            acoes_disponiveis(&pendente, destino),
            Acoes {
                receber: true,
                cancelar: false
            }
        );
        let recebida = transferencia(SituacaoTransferencia::Recebida);
        assert_eq!(acoes_disponiveis(&recebida, destino), nenhuma);
        let cancelada = transferencia(SituacaoTransferencia::Cancelada);
        assert_eq!(acoes_disponiveis(&cancelada, origem), nenhuma);
        assert_eq!(acoes_disponiveis(&pendente, outra), nenhuma);
    }

    #[test]
    fn recebimento_parcial_exige_justificativa() {
        let t = transferencia(SituacaoTransferencia::Pendente);
        let mut ui: Vec<_> = t.itens.iter().map(item_de_recebimento).collect();
        // Pre-preenchido: tudo chegou, sem justificativa (mesmo se digitada).
        let r = recebimento_da_ui(&t, &ui, &[], "sobrou texto").unwrap();
        assert_eq!(r.justificativa_perda, None);
        assert_eq!(r.itens[0].quantidade_recebida, dec!(4));
        assert_eq!(r.itens[1].series_recebidas, ["S1", "S2"]);
        assert_eq!(perda(&t, &ui, &[]), None);
        // Milhar pre-preenchido volta igual (sem perda fantasma).
        let mil = TransferenciaSaida {
            itens: vec![item(1, dec!(1000), &[])],
            ..transferencia(SituacaoTransferencia::Pendente)
        };
        let ui_mil: Vec<_> = mil.itens.iter().map(item_de_recebimento).collect();
        assert_eq!(perda(&mil, &ui_mil, &[]), None);
        // Faltou 1,5 do item 0 e a serie S2: justificativa obrigatoria; perda pelo custo.
        ui[0].recebida = "2,5".into();
        ui[1].series.set_row_data(
            1,
            ItemSerie {
                numero: "S2".into(),
                marcada: false,
            },
        );
        assert_eq!(perda(&t, &ui, &[]), Some(dec!(6.25)));
        assert_eq!(
            recebimento_da_ui(&t, &ui, &[], "  ").unwrap_err(),
            ("justificativa_perda".into(), "OBRIGATORIO")
        );
        let r = recebimento_da_ui(&t, &ui, &[], " Avaria ").unwrap();
        assert_eq!(r.justificativa_perda.as_deref(), Some("Avaria"));
        assert_eq!(
            (
                r.itens[0].quantidade_recebida,
                r.itens[1].quantidade_recebida
            ),
            (dec!(2.5), dec!(1))
        );
        assert_eq!(r.itens[1].item_id, Uuid::from_u128(2));
        // Mais que o enviado, negativo ou vazio: apontado na linha.
        for (texto, chave) in [
            ("5", "RECEBIDA_MAIOR"),
            ("-1", "DADOS_INVALIDOS"),
            ("", "OBRIGATORIO"),
        ] {
            ui[0].recebida = texto.into();
            assert_eq!(
                recebimento_da_ui(&t, &ui, &[], "x").unwrap_err(),
                ("itens[0].quantidade_recebida".into(), chave)
            );
            assert_eq!(perda(&t, &ui, &[]), None);
        }
        // Fracao em UN barrada com a unidade conhecida; em KG vale; zero vale em UN.
        ui[0].recebida = "2,5".into();
        let un = [Unidade::Un, Unidade::Un];
        assert_eq!(
            recebimento_da_ui(&t, &ui, &un, "x").unwrap_err(),
            ("itens[0].quantidade_recebida".into(), "QUANTIDADE_INTEIRA")
        );
        assert!(recebimento_da_ui(&t, &ui, &[Unidade::Kg, Unidade::Un], "x").is_ok());
        ui[0].recebida = "0".into();
        assert!(recebimento_da_ui(&t, &ui, &un, "x").is_ok());
    }

    #[test]
    fn linha_mostra_a_outra_ponta() {
        let t = transferencia(SituacaoTransferencia::Recebida);
        let enviada = linha_da_transferencia(&t, t.origem_id);
        assert_eq!(enviada.filial, "Loja Norte");
        assert_eq!(enviada.situacao, 1);
        assert_eq!(enviada.itens, "Produto 1 (4), Produto 2 (2)");
        assert_eq!(enviada.valor, "R$ 15,00");
        assert_eq!(linha_da_transferencia(&t, t.destino_id).filial, "Matriz");
    }
}
