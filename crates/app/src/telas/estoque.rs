//! Tela Estoque: saldos da filial ativa (`GET /estoque/saldos`), mercadoria em transito
//! (`GET /estoque/em-transito`), ajuste de inventario (`POST /estoque/ajustes`, com lotes FEFO e
//! series) e linha do tempo do produto (`GET /produtos/{id}/linha-do-tempo`).
use super::{
    busca_com_pausa,
    produtos::{RASTREIOS, indice, sigla},
    shell::{Shell, erro_campo, modelo},
};
use crate::formato::{data_de_texto, decimal_para_texto, decimal_positivo_de_texto, moeda};
use crate::{
    AppWindow, ErroCampo, EstoqueUi, ItemSerie, LinhaMovimento, LinhaSaldo, LinhaTransito, Tela,
};
use chrono::{DateTime, Local, Utc};
use dominio::{
    estoque::{
        AjusteEntrada, FiltroSaldos, LoteEntrada, LoteSaldo, MovimentacaoSaida, SaldoSaida,
        TipoMovimentacao, TransferenciaSaida,
    },
    permissoes::Permissao,
    produtos::{ErroQuantidade, Rastreio, Unidade, validar_quantidade},
};
use rust_decimal::Decimal;
use slint::{ComponentHandle, Model, SharedString};
use std::collections::HashSet;
use uuid::Uuid;

/// Campos do dialogo de ajuste que a API pode apontar.
const CAMPOS: &[&str] = &[
    "quantidade",
    "custo_unitario",
    "lote_id",
    "lote",
    "series",
    "justificativa",
];

/// Saldos carregados e o produto do dialogo aberto. Cada lista tem seu numero de sequencia:
/// so a resposta mais recente e aceita.
#[derive(Default)]
pub(crate) struct Consulta {
    seq: u64,
    seq_transito: u64,
    seq_tempo: u64,
    saldos: Vec<SaldoSaida>,
    produto: Option<SaldoSaida>,
    /// Rastreio do produto do ajuste; `None` enquanto carrega.
    rastreio: Option<Rastreio>,
    /// Opcoes do combo de lote (saida), em ordem FEFO.
    lotes: Vec<LoteSaldo>,
}

/// Chave do tipo (rotulo traduzido em `EstoqueUi.rotulo-movimentacao`).
#[must_use]
pub fn rotulo_movimentacao(t: TipoMovimentacao) -> &'static str {
    match t {
        TipoMovimentacao::Entrada => "entrada",
        TipoMovimentacao::Saida => "saida",
        TipoMovimentacao::Ajuste => "ajuste",
        TipoMovimentacao::TransferenciaSaida => "transferencia_saida",
        TipoMovimentacao::TransferenciaEntrada => "transferencia_entrada",
        TipoMovimentacao::PerdaTransito => "perda_transito",
        TipoMovimentacao::Estorno => "estorno",
    }
}

/// Quantidade sem zeros a direita: inteira em unidade nao fracionavel, ate 4 casas nas demais.
fn quantidade(q: Decimal, u: Unidade) -> String {
    let casas = if u.fracionavel() {
        q.normalize().scale().min(4)
    } else {
        0
    };
    decimal_para_texto(q, casas)
}

/// Id curto para exibir (8 primeiros caracteres).
pub(crate) fn curto(id: Uuid) -> String {
    id.simple().to_string()[..8].to_owned()
}

pub(crate) fn data_hora(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%d/%m/%Y %H:%M").to_string()
}

#[must_use]
pub fn linha_do_saldo(s: &SaldoSaida) -> LinhaSaldo {
    LinhaSaldo {
        produto_id: s.produto_id.to_string().into(),
        codigo: s.codigo.as_str().into(),
        descricao: s.descricao.as_str().into(),
        sigla: sigla(s.unidade).into(),
        quantidade: quantidade(s.quantidade, s.unidade).into(),
        minimo: s
            .minimo
            .map(|m| quantidade(m, s.unidade))
            .unwrap_or_default()
            .into(),
        custo_medio: moeda(s.custo_medio).into(),
        valor: moeda(s.valor).into(),
        abaixo_minimo: s.abaixo_minimo,
    }
}

fn linha_do_transito(t: &TransferenciaSaida, filial: Option<Uuid>) -> LinhaTransito {
    let itens: Vec<String> = t
        .itens
        .iter()
        .map(|i| {
            let q = decimal_para_texto(i.quantidade, i.quantidade.normalize().scale().min(4));
            format!("{} ({q})", i.produto_descricao)
        })
        .collect();
    let valor: Decimal = t
        .itens
        .iter()
        .map(|i| (i.quantidade * i.custo_unitario).round_dp(2))
        .sum();
    LinhaTransito {
        id: curto(t.id).into(),
        data: data_hora(t.criado_em).into(),
        origem: t.origem_nome.as_str().into(),
        destino: t.destino_nome.as_str().into(),
        chegando: Some(t.destino_id) == filial,
        itens: itens.join(", ").into(),
        valor: moeda(valor).into(),
    }
}

fn linha_do_movimento(m: &MovimentacaoSaida, u: Unidade) -> LinhaMovimento {
    let positiva = m.quantidade > Decimal::ZERO;
    let q = quantidade(m.quantidade, u);
    LinhaMovimento {
        data: data_hora(m.criado_em).into(),
        tipo: rotulo_movimentacao(m.tipo).into(),
        filial: m.filial_nome.as_str().into(),
        quantidade: if positiva { format!("+{q}") } else { q }.into(),
        positiva,
        custo: moeda(m.custo_unitario).into(),
        valor: moeda(m.valor).into(),
        nota: m.nota_id.map(curto).unwrap_or_default().into(),
        transferencia: m.transferencia_id.map(curto).unwrap_or_default().into(),
        justificativa: m.justificativa.as_deref().unwrap_or_default().into(),
        lote: m.lote_codigo.as_deref().unwrap_or_default().into(),
        series: m.series.join(", ").into(),
        usuario: m.usuario_email.as_deref().unwrap_or_default().into(),
    }
}

/// Series digitadas (virgula ou quebra de linha), aparadas e sem vazias; `Err` com a chave da
/// mensagem se houver repetida.
pub(crate) fn series_de_texto(t: &str) -> Result<Vec<String>, &'static str> {
    let series: Vec<String> = t
        .split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let mut vistas = HashSet::new();
    if series.iter().all(|s| vistas.insert(s)) {
        Ok(series)
    } else {
        Err("SERIE_REPETIDA")
    }
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<EstoqueUi>();
    let (agora, pausada) = busca_com_pausa(s, &[Tela::Estoque], buscar_saldos);
    g.on_buscar(agora);
    g.on_busca_editada(pausada);
    let abrir = s.com(|s, j, ()| abrir_ajuste(s, j));
    g.on_abrir_ajuste(move || abrir(()));
    g.on_marcar_serie({
        let fraca = j.as_weak();
        move |i, marcada| {
            let Some(j) = fraca.upgrade() else { return };
            let series = j.global::<EstoqueUi>().get_ajuste_series();
            let Ok(i) = usize::try_from(i) else { return };
            if let Some(mut item) = series.row_data(i) {
                item.marcada = marcada;
                series.set_row_data(i, item);
            }
        }
    });
    let ajustar = s.com(|s, j, ()| ajustar(s, j));
    g.on_ajustar(move || ajustar(()));
    let tempo = s.com(|s, j, ()| abrir_tempo(s, j));
    g.on_abrir_tempo(move || tempo(()));
    let filtrar = s.com(|s, j, ()| buscar_tempo(s, j));
    g.on_filtrar_tempo(move || filtrar(()));
}

/// Permissoes, saldos e transferencias em transito da filial ativa.
pub(crate) fn carregar(s: &Shell, j: &AppWindow) {
    let g = j.global::<EstoqueUi>();
    let (filial, pode) = {
        let e = s.estado.borrow();
        let Some(sessao) = &e.sessao else { return };
        (
            sessao.filial_ativa,
            sessao.permissoes().contains(&Permissao::EstoqueAjustar),
        )
    };
    g.set_sem_filial(filial.is_none());
    g.set_pode_ajustar(pode && filial.is_some());
    if filial.is_none() {
        let mut e = s.estado.borrow_mut();
        e.estoque.seq += 1;
        e.estoque.seq_transito += 1;
        e.estoque.saldos.clear();
        g.set_linhas(modelo(Vec::new()));
        g.set_transito(modelo(Vec::new()));
        g.set_selecionada(-1);
        g.set_total(moeda(Decimal::ZERO).into());
        return;
    }
    buscar_saldos(s, j);
    let (cliente, seq) = {
        let mut e = s.estado.borrow_mut();
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.estoque.seq_transito += 1;
        (cliente, e.estoque.seq_transito)
    };
    s.carregar(
        async move { cliente.em_transito().await },
        move |s, j, v| {
            if s.estado.borrow().estoque.seq_transito != seq {
                return;
            }
            let linhas = v.iter().map(|t| linha_do_transito(t, filial)).collect();
            j.global::<EstoqueUi>().set_transito(modelo(linhas));
        },
    );
}

/// Saldos com o filtro da UI; mantem selecionado o mesmo produto.
fn buscar_saldos(s: &Shell, j: &AppWindow) {
    let g = j.global::<EstoqueUi>();
    let (cliente, seq) = {
        let mut e = s.estado.borrow_mut();
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.estoque.seq += 1;
        (cliente, e.estoque.seq)
    };
    let busca = g.get_busca().trim().to_owned();
    let filtro = FiltroSaldos {
        busca: (!busca.is_empty()).then_some(busca),
        abaixo_minimo: g.get_so_abaixo().then_some(true),
    };
    s.carregar(
        async move { cliente.saldos(&filtro).await },
        move |s, j, saldos| {
            let mut e = s.estado.borrow_mut();
            if e.estoque.seq != seq {
                return;
            }
            let g = j.global::<EstoqueUi>();
            let antes = usize::try_from(g.get_selecionada())
                .ok()
                .and_then(|i| e.estoque.saldos.get(i))
                .map(|l| l.produto_id);
            let selecionada = saldos
                .iter()
                .position(|l| Some(l.produto_id) == antes)
                .and_then(|i| i32::try_from(i).ok())
                .unwrap_or(-1);
            g.set_linhas(modelo(saldos.iter().map(linha_do_saldo).collect()));
            g.set_selecionada(selecionada);
            g.set_total(moeda(saldos.iter().map(|l| l.valor).sum()).into());
            e.estoque.saldos = saldos;
        },
    );
}

fn selecionado(s: &Shell, j: &AppWindow) -> Option<SaldoSaida> {
    let i = usize::try_from(j.global::<EstoqueUi>().get_selecionada()).ok()?;
    s.estado.borrow().estoque.saldos.get(i).cloned()
}

/// Abre o ajuste do produto selecionado e busca rastreio, lotes (FEFO) ou series em estoque.
fn abrir_ajuste(s: &Shell, j: &AppWindow) {
    let g = j.global::<EstoqueUi>();
    let Some(saldo) = selecionado(s, j) else {
        return;
    };
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    j.global::<ErroCampo>().set_campo(SharedString::new());
    g.set_ajuste_produto(format!("{} · {}", saldo.codigo, saldo.descricao).into());
    g.set_ajuste_sigla(sigla(saldo.unidade).into());
    g.set_ajuste_rastreio(0);
    g.set_ajuste_entrada(true);
    g.set_ajuste_quantidade(SharedString::new());
    g.set_ajuste_pede_custo(saldo.custo_medio.is_zero());
    g.set_ajuste_custo(SharedString::new());
    g.set_ajuste_lote_codigo(SharedString::new());
    g.set_ajuste_validade(SharedString::new());
    g.set_ajuste_opcoes_lote(modelo(Vec::new()));
    g.set_ajuste_lote(0);
    g.set_ajuste_series(modelo(Vec::new()));
    g.set_ajuste_series_texto(SharedString::new());
    g.set_ajuste_justificativa(SharedString::new());
    g.set_ajuste_carregando(true);
    g.set_ajuste_aberto(true);
    let id = saldo.produto_id;
    {
        let mut e = s.estado.borrow_mut();
        e.estoque.produto = Some(saldo);
        e.estoque.rastreio = None;
        e.estoque.lotes.clear();
    }
    s.carregar(
        async move {
            // Erro volta como valor: o dialogo precisa sair do estado "carregando".
            let r = async {
                let p = cliente.produto(id).await?;
                let (lotes, series) = match p.rastreio {
                    Rastreio::Lote => (cliente.lotes(id).await?, Vec::new()),
                    Rastreio::Serie => (Vec::new(), cliente.series(id).await?),
                    Rastreio::Nenhum => (Vec::new(), Vec::new()),
                };
                Ok::<_, crate::cliente::ErroCliente>((p.rastreio, lotes, series))
            };
            Ok(r.await)
        },
        move |s, j, r| {
            let g = j.global::<EstoqueUi>();
            let mut e = s.estado.borrow_mut();
            let atual = e.estoque.produto.as_ref().map(|p| p.produto_id);
            if !g.get_ajuste_aberto() || atual != Some(id) {
                return;
            }
            g.set_ajuste_carregando(false);
            let (rastreio, lotes, series) = match r {
                Ok(dados) => dados,
                Err(erro) => {
                    g.set_ajuste_aberto(false);
                    drop(e);
                    return s.aviso_de_erro(j, &erro);
                }
            };
            let opcoes = match e.estoque.produto.as_ref() {
                Some(produto) => lotes
                    .iter()
                    .map(|lote| opcao_lote(j, lote, produto.unidade))
                    .collect(),
                None => Vec::new(),
            };
            g.set_ajuste_rastreio(indice(&RASTREIOS, &rastreio));
            g.set_ajuste_opcoes_lote(modelo(opcoes));
            g.set_ajuste_lote(0);
            g.set_ajuste_series(modelo(
                series
                    .into_iter()
                    .map(|n| ItemSerie {
                        numero: n.into(),
                        marcada: false,
                    })
                    .collect(),
            ));
            e.estoque.rastreio = Some(rastreio);
            e.estoque.lotes = lotes;
        },
    );
}

/// Opcao do combo de lote: `codigo · validade · saldo UN`.
pub(crate) fn opcao_lote(j: &AppWindow, l: &LoteSaldo, u: Unidade) -> SharedString {
    let validade = l.validade.map_or_else(
        || {
            j.global::<EstoqueUi>()
                .get_rotulo_sem_validade()
                .to_string()
        },
        |d| d.format("%d/%m/%Y").to_string(),
    );
    let saldo = quantidade(l.quantidade, u);
    format!("{} · {validade} · {saldo} {}", l.codigo, sigla(u)).into()
}

/// Monta o ajuste a partir do dialogo; `Err((campo, chave))` na primeira validacao local.
fn pedido(
    g: &EstoqueUi<'_>,
    produto: &SaldoSaida,
    rastreio: Rastreio,
    lotes: &[LoteSaldo],
) -> Result<AjusteEntrada, (&'static str, &'static str)> {
    let entrada = g.get_ajuste_entrada();
    let series = match (rastreio, entrada) {
        (Rastreio::Serie, true) => {
            series_de_texto(&g.get_ajuste_series_texto()).map_err(|c| ("series", c))?
        }
        (Rastreio::Serie, false) => g
            .get_ajuste_series()
            .iter()
            .filter(|s| s.marcada)
            .map(|s| s.numero.into())
            .collect(),
        _ => Vec::new(),
    };
    // Com serie, a quantidade e o numero de series.
    let q = if rastreio == Rastreio::Serie {
        if series.is_empty() {
            return Err(("series", "SERIE_OBRIGATORIA"));
        }
        Decimal::from(series.len())
    } else {
        let q = decimal_positivo_de_texto(&g.get_ajuste_quantidade())
            .ok_or(("quantidade", "DADOS_INVALIDOS"))?;
        match validar_quantidade(q, produto.unidade) {
            Ok(()) => q,
            Err(ErroQuantidade::Fracionada) => return Err(("quantidade", "QUANTIDADE_INTEIRA")),
            Err(_) => return Err(("quantidade", "DADOS_INVALIDOS")),
        }
    };
    let custo = g.get_ajuste_custo();
    // A saida sai pelo custo medio: a API recusa custo informado.
    let custo_unitario = if entrada && g.get_ajuste_pede_custo() && !custo.trim().is_empty() {
        Some(decimal_positivo_de_texto(&custo).ok_or(("custo_unitario", "DADOS_INVALIDOS"))?)
    } else {
        None
    };
    let (lote, lote_id) = match (rastreio, entrada) {
        (Rastreio::Lote, true) => {
            let codigo = g.get_ajuste_lote_codigo().trim().to_owned();
            if codigo.is_empty() {
                return Err(("lote", "DADOS_INVALIDOS"));
            }
            let validade = g.get_ajuste_validade();
            let validade = if validade.trim().is_empty() {
                None
            } else {
                Some(data_de_texto(&validade).ok_or(("validade", "DATA_INVALIDA"))?)
            };
            (Some(LoteEntrada { codigo, validade }), None)
        }
        (Rastreio::Lote, false) => {
            let l = usize::try_from(g.get_ajuste_lote())
                .ok()
                .and_then(|i| lotes.get(i))
                .ok_or(("lote_id", "DADOS_INVALIDOS"))?;
            (None, Some(l.lote_id))
        }
        _ => (None, None),
    };
    Ok(AjusteEntrada {
        produto_id: produto.produto_id,
        quantidade: if entrada { q } else { -q },
        custo_unitario,
        lote_id,
        lote,
        series,
        justificativa: g.get_ajuste_justificativa().trim().to_owned(),
    })
}

fn ajustar(s: &Shell, j: &AppWindow) {
    let g = j.global::<EstoqueUi>();
    let montado = {
        let e = s.estado.borrow();
        let (Some(cliente), Some(produto), Some(rastreio)) =
            (e.cliente_sessao(), &e.estoque.produto, e.estoque.rastreio)
        else {
            return;
        };
        pedido(&g, produto, rastreio, &e.estoque.lotes).map(|p| (cliente, p))
    };
    let (cliente, pedido) = match montado {
        Ok(v) => v,
        Err((campo, chave)) => return erro_campo(j, campo, chave),
    };
    s.enviar(
        CAMPOS,
        async move { cliente.ajustar(&pedido).await },
        |s, j, _| {
            j.global::<EstoqueUi>().set_ajuste_aberto(false);
            j.set_aviso("AJUSTE_SALVO".into());
            carregar(s, j);
        },
    );
}

fn abrir_tempo(s: &Shell, j: &AppWindow) {
    let g = j.global::<EstoqueUi>();
    let Some(saldo) = selecionado(s, j) else {
        return;
    };
    g.set_tempo_produto(format!("{} · {}", saldo.codigo, saldo.descricao).into());
    g.set_tempo_serie(SharedString::new());
    g.set_movimentos(modelo(Vec::new()));
    g.set_tempo_aberto(true);
    // Mesmo `produto` do ajuste: seguro, os dialogos sao modais (um aberto por vez).
    s.estado.borrow_mut().estoque.produto = Some(saldo);
    buscar_tempo(s, j);
}

/// Movimentacoes do produto do dialogo, filtradas pela serie digitada.
fn buscar_tempo(s: &Shell, j: &AppWindow) {
    let g = j.global::<EstoqueUi>();
    let (cliente, seq, id, unidade) = {
        let mut e = s.estado.borrow_mut();
        let (Some(cliente), Some(produto)) = (e.cliente_sessao(), e.estoque.produto.as_ref())
        else {
            return;
        };
        let (id, unidade) = (produto.produto_id, produto.unidade);
        e.estoque.seq_tempo += 1;
        (cliente, e.estoque.seq_tempo, id, unidade)
    };
    let serie = g.get_tempo_serie().trim().to_owned();
    s.carregar(
        async move {
            let serie = (!serie.is_empty()).then_some(serie);
            cliente.linha_do_tempo(id, serie.as_deref()).await
        },
        move |s, j, movs| {
            let g = j.global::<EstoqueUi>();
            if s.estado.borrow().estoque.seq_tempo != seq || !g.get_tempo_aberto() {
                return;
            }
            // A API devolve em ordem cronologica; a tela mostra a mais recente primeiro.
            g.set_movimentos(modelo(
                movs.iter()
                    .rev()
                    .map(|m| linha_do_movimento(m, unidade))
                    .collect(),
            ));
        },
    );
}

/// Esquece dados e filtros e fecha os dialogos (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<EstoqueUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_transito(modelo(Vec::new()));
    g.set_movimentos(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_total(SharedString::new());
    g.set_busca(SharedString::new());
    g.set_so_abaixo(false);
    g.set_aba(0);
    g.set_ajuste_aberto(false);
    g.set_ajuste_carregando(false);
    g.set_tempo_aberto(false);
}

#[cfg(test)]
mod testes {
    use super::*;
    use rust_decimal_macros::dec;

    fn saldo(q: Decimal, u: Unidade) -> SaldoSaida {
        SaldoSaida {
            produto_id: Uuid::nil(),
            codigo: "P-1".into(),
            descricao: "Farinha".into(),
            unidade: u,
            quantidade: q,
            custo_medio: dec!(2.123456),
            valor: dec!(1234.5),
            minimo: Some(dec!(12.0000)),
            abaixo_minimo: true,
        }
    }

    #[test]
    fn linha_do_saldo_casas_por_unidade() {
        let l = linha_do_saldo(&saldo(dec!(10.0000), Unidade::Un));
        assert_eq!(
            (l.quantidade.as_str(), l.sigla.as_str(), l.minimo.as_str()),
            ("10", "UN", "12")
        );
        assert_eq!(l.valor, "R$ 1.234,50");
        assert_eq!(l.custo_medio, "R$ 2,12");
        assert!(l.abaixo_minimo);
        assert_eq!(
            linha_do_saldo(&saldo(dec!(1.2500), Unidade::Kg)).quantidade,
            "1,25"
        );
        assert_eq!(
            linha_do_saldo(&saldo(dec!(1234.0001), Unidade::L)).quantidade,
            "1.234,0001"
        );
        assert_eq!(
            linha_do_saldo(&saldo(dec!(3.0000), Unidade::Kg)).quantidade,
            "3"
        );
        let sem_minimo = SaldoSaida {
            minimo: None,
            ..saldo(dec!(1), Unidade::Un)
        };
        assert_eq!(linha_do_saldo(&sem_minimo).minimo, "");
    }

    #[test]
    fn rotulo_movimentacao_cobre_todos() {
        use TipoMovimentacao as T;
        i_slint_backend_testing::init_no_event_loop();
        let j = AppWindow::new().unwrap();
        let g = j.global::<EstoqueUi>();
        slint::select_bundled_translation("").unwrap();
        let todos = [
            T::Entrada,
            T::Saida,
            T::Ajuste,
            T::TransferenciaSaida,
            T::TransferenciaEntrada,
            T::PerdaTransito,
            T::Estorno,
        ];
        let mut rotulos = HashSet::new();
        for t in todos {
            let chave = rotulo_movimentacao(t);
            // A chave e o codigo da API.
            assert_eq!(serde_json::to_value(t).unwrap(), chave);
            let rotulo = g.invoke_rotulo_movimentacao(chave.into());
            assert_ne!(rotulo, chave, "{chave} sem rotulo");
            assert!(rotulos.insert(rotulo.to_string()));
        }
        assert_eq!(
            g.invoke_rotulo_movimentacao("perda_transito".into()),
            "Perda em trânsito"
        );
        slint::select_bundled_translation("en").unwrap();
        assert_eq!(
            g.invoke_rotulo_movimentacao("perda_transito".into()),
            "Loss in transit"
        );
        slint::select_bundled_translation("").unwrap();
    }

    #[test]
    fn series_separadas_por_virgula_ou_linha() {
        assert_eq!(
            series_de_texto(" A1, B2\n\nC3 ,"),
            Ok(vec!["A1".to_owned(), "B2".into(), "C3".into()])
        );
        assert_eq!(series_de_texto(""), Ok(Vec::new()));
        assert_eq!(series_de_texto("A1\nA1"), Err("SERIE_REPETIDA"));
    }

    #[test]
    fn movimento_com_sinal_e_referencias() {
        let m = MovimentacaoSaida {
            id: Uuid::nil(),
            tipo: TipoMovimentacao::Saida,
            filial_id: Uuid::nil(),
            filial_nome: "Matriz".into(),
            quantidade: dec!(-2.5000),
            custo_unitario: dec!(3.333333),
            valor: dec!(-8.33),
            lote_codigo: Some("L1".into()),
            series: vec!["S1".into(), "S2".into()],
            nota_id: Some(Uuid::parse_str("1a2b3c4d-0000-0000-0000-000000000000").unwrap()),
            transferencia_id: None,
            justificativa: None,
            usuario_email: None,
            criado_em: Utc::now(),
        };
        let l = linha_do_movimento(&m, Unidade::Kg);
        assert_eq!((l.quantidade.as_str(), l.positiva), ("-2,5", false));
        assert_eq!((l.tipo.as_str(), l.nota.as_str()), ("saida", "1a2b3c4d"));
        assert_eq!(
            (l.custo.as_str(), l.valor.as_str()),
            ("R$ 3,33", "-R$ 8,33")
        );
        assert_eq!((l.lote.as_str(), l.series.as_str()), ("L1", "S1, S2"));
        let entrada = MovimentacaoSaida {
            quantidade: dec!(4),
            ..m
        };
        assert_eq!(linha_do_movimento(&entrada, Unidade::Un).quantidade, "+4");
    }
}
