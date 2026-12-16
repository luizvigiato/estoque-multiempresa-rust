//! Itens do editor aberto (nota nova ou transferencia), compartilhados pelas duas telas:
//! produto por busca, lote e series conforme o rastreio, erros por linha e total ao vivo.
use super::{
    busca_com_pausa, colaboradores,
    estoque::{opcao_lote, series_de_texto},
    parceiros,
    produtos::{RASTREIOS, indice, sigla},
    shell::{Shell, erro_campo, modelo},
};
use crate::formato::{
    data_de_texto, decimal_de_texto, decimal_para_campo, decimal_positivo_de_texto, moeda,
};
use crate::{
    AppWindow, ErroCampo, ItemNotaUi, ItemSerie, ItensUi, NotasUi, ParceirosUi, Tela,
    TransferenciasUi,
};
use dominio::{
    estoque::{ItemNotaEntrada, LoteEntrada},
    produtos::{ErroQuantidade, FiltroProdutos, ProdutoSaida, Rastreio, validar_quantidade},
};
use rust_decimal::{Decimal, RoundingStrategy};
use slint::{ComponentHandle, Model, SharedString, VecModel};
use uuid::Uuid;

/// `ItemNotaUi.rastreio` de produto com numero de serie (indice em `RASTREIOS`).
const SERIE: i32 = 2;

/// Resultados da busca de produto mostrados no combo.
const LIMITE_BUSCA: i64 = 20;

/// Acao adiada ate o descarte do rascunho ser confirmado.
#[derive(Clone, Copy)]
pub(crate) enum Pendente {
    Fechar,
    Navegar(Tela),
    Filial(i32),
    Sair,
}

/// Estado dos itens do editor aberto. `geracao` muda a cada editor novo: respostas de um
/// editor anterior sao descartadas.
#[derive(Default)]
pub(crate) struct Editor {
    entrada: bool,
    geracao: u64,
    seq_busca: u64,
    /// Um "Adicionar" por vez (duplo clique nao duplica a linha).
    adicionando: bool,
    /// Opcoes do combo de produto (tambem as da aba Produtos do fornecedor).
    pub(crate) resultados: Vec<ProdutoSaida>,
    /// Produtos das linhas (unidade e rastreio para validar).
    pub(crate) produtos: Vec<ProdutoSaida>,
    pub(crate) pendente: Option<Pendente>,
}

/// O editor da tela atual esta aberto.
fn aberto(j: &AppWindow) -> bool {
    match j.get_tela_atual() {
        Tela::Notas => j.global::<NotasUi>().get_editando(),
        Tela::Transferencias => j.global::<TransferenciasUi>().get_editando(),
        _ => false,
    }
}

/// Fecha o editor das telas e o detalhe do parceiro (o rascunho e descartado).
pub(crate) fn fechar(j: &AppWindow) {
    j.global::<NotasUi>().set_editando(false);
    j.global::<ParceirosUi>().set_detalhe_aberto(false);
    j.global::<TransferenciasUi>().set_editando(false);
    j.global::<ErroCampo>().set_campo(SharedString::new());
}

/// Com um rascunho (editor aberto com itens ou detalhe do parceiro alterado), guarda `acao`
/// e pede confirmacao antes de descarta-lo; devolve se pediu. Sem rascunho a acao segue direto.
pub(crate) fn confirmar_descarte(s: &Shell, j: &AppWindow, acao: Pendente) -> bool {
    let itens = aberto(j) && j.global::<ItensUi>().get_itens().row_count() > 0;
    if !itens && !parceiros::alterado(s, j) && !colaboradores::alterado(s, j) {
        return false;
    }
    s.estado.borrow_mut().itens.pendente = Some(acao);
    j.set_confirmar_descarte(true);
    true
}

/// Series do item: digitadas (entrada) ou marcadas (saida); `Err` com a chave da mensagem.
fn series_do_item(it: &ItemNotaUi) -> Result<Vec<String>, &'static str> {
    if it.entrada {
        series_de_texto(&it.series_texto)
    } else {
        Ok(it
            .series
            .iter()
            .filter(|s| s.marcada)
            .map(|s| s.numero.into())
            .collect())
    }
}

/// Valor unitario: zero vale (bonificacao), negativo nao.
fn valor_de_texto(t: &str) -> Option<Decimal> {
    decimal_de_texto(t).filter(|v| !v.is_sign_negative())
}

/// Quantidade do item: o numero de series, ou a digitada.
fn quantidade_do_item(it: &ItemNotaUi) -> Option<Decimal> {
    if it.rastreio == SERIE {
        series_do_item(it)
            .ok()
            .filter(|s| !s.is_empty())
            .map(|s| Decimal::from(s.len()))
    } else {
        decimal_positivo_de_texto(&it.quantidade)
    }
}

/// `round(quantidade * valor, 2)`, como a API; `None` se o item esta incompleto.
fn subtotal(it: &ItemNotaUi) -> Option<Decimal> {
    quantidade_do_item(it)?
        .checked_mul(valor_de_texto(&it.valor)?)
        .map(|v| v.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero))
}

/// Soma dos subtotais; `None` se algum item esta incompleto.
#[must_use]
pub fn total_da_nota(itens: &[ItemNotaUi]) -> Option<Decimal> {
    itens
        .iter()
        .try_fold(Decimal::ZERO, |t, it| t.checked_add(subtotal(it)?))
}

fn item_da_ui(
    it: &ItemNotaUi,
    produtos: &[ProdutoSaida],
    com_valor: bool,
) -> Result<ItemNotaEntrada, (&'static str, &'static str)> {
    let p = Uuid::parse_str(&it.produto_id)
        .ok()
        .and_then(|id| produtos.iter().find(|p| p.id == id))
        .ok_or(("produto_id", "DADOS_INVALIDOS"))?;
    let (quantidade, series) = if p.rastreio == Rastreio::Serie {
        let series = series_do_item(it).map_err(|k| ("series", k))?;
        if series.is_empty() {
            return Err(("series", "SERIE_OBRIGATORIA"));
        }
        (Decimal::from(series.len()), series)
    } else {
        let q =
            decimal_positivo_de_texto(&it.quantidade).ok_or(("quantidade", "DADOS_INVALIDOS"))?;
        match validar_quantidade(q, p.unidade) {
            Ok(()) => (q, Vec::new()),
            Err(ErroQuantidade::Fracionada) => return Err(("quantidade", "QUANTIDADE_INTEIRA")),
            Err(_) => return Err(("quantidade", "DADOS_INVALIDOS")),
        }
    };
    let valor_unitario = if com_valor {
        valor_de_texto(&it.valor).ok_or(("valor_unitario", "DADOS_INVALIDOS"))?
    } else {
        Decimal::ZERO
    };
    let (lote, lote_id) = match (p.rastreio, it.entrada) {
        (Rastreio::Lote, true) => {
            let codigo = it.lote_codigo.trim().to_owned();
            if codigo.is_empty() {
                return Err(("lote", "OBRIGATORIO"));
            }
            let validade = match it.validade.trim() {
                "" => None,
                v => Some(data_de_texto(v).ok_or(("validade", "DATA_INVALIDA"))?),
            };
            (Some(LoteEntrada { codigo, validade }), None)
        }
        (Rastreio::Lote, false) => {
            let id = usize::try_from(it.lote)
                .ok()
                .and_then(|i| it.lote_ids.row_data(i))
                .and_then(|id| Uuid::parse_str(&id).ok())
                .ok_or(("lote_id", "DADOS_INVALIDOS"))?;
            (None, Some(id))
        }
        _ => (None, None),
    };
    Ok(ItemNotaEntrada {
        produto_id: p.id,
        quantidade,
        valor_unitario,
        lote,
        lote_id,
        series,
    })
}

/// Itens a partir do editor (`com_valor` false: transferencia, valor zero). `Err((indice,
/// campo, chave))` na primeira validacao local que falha: o campo e o de `itens[indice].campo`
/// na API e a chave, a mensagem.
pub fn itens_da_ui(
    itens: &[ItemNotaUi],
    produtos: &[ProdutoSaida],
    com_valor: bool,
) -> Result<Vec<ItemNotaEntrada>, (usize, &'static str, &'static str)> {
    itens
        .iter()
        .enumerate()
        .map(|(i, it)| item_da_ui(it, produtos, com_valor).map_err(|(c, k)| (i, c, k)))
        .collect()
}

/// `itens[2].quantidade` -> `(2, "quantidade")`.
pub(crate) fn item_do_campo(c: &str) -> Option<(usize, &str)> {
    let (i, campo) = c.strip_prefix("itens[")?.split_once("].")?;
    Some((i.parse().ok()?, campo))
}

/// Destaca o campo e, se for de um item, a linha inteira.
pub(crate) fn destacar(j: &AppWindow, campo: &str, chave: &str) {
    erro_campo(j, campo, chave);
    let g = j.global::<ItensUi>();
    let (i, c) =
        item_do_campo(campo).map_or((-1, ""), |(i, c)| (i32::try_from(i).unwrap_or(-1), c));
    g.set_item_erro(i);
    g.set_item_erro_campo(c.into());
}

pub(super) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ItensUi>();
    let (agora, pausada) = busca_com_pausa(
        s,
        &[
            Tela::Notas,
            Tela::Transferencias,
            Tela::Parceiros,
            Tela::Relatorios,
        ],
        buscar_produtos,
    );
    g.on_buscar_produto(agora);
    g.on_busca_produto_editada(pausada);
    let adicionar = s.com(|s, j, ()| adicionar(s, j));
    g.on_adicionar_item(move || adicionar(()));
    g.on_remover_item(s.com(|_, j, i: i32| remover(j, i)));
    let editado = s.com(|_, j, ()| recalcular(j));
    g.on_item_editado(move || editado(()));
    let cancelar = s.com(|s, j, ()| {
        if !confirmar_descarte(s, j, Pendente::Fechar) {
            fechar(j);
        }
    });
    g.on_cancelar(move || cancelar(()));
}

/// Limpa os itens para um editor novo (`entrada`: lote por codigo e series digitadas;
/// senao lote do combo e series marcadas) e busca os primeiros produtos.
pub(crate) fn abrir(s: &Shell, j: &AppWindow, entrada: bool, com_valor: bool) {
    let g = j.global::<ItensUi>();
    g.set_com_valor(com_valor);
    g.set_itens(modelo(Vec::new()));
    g.set_item_erro(-1);
    g.set_item_erro_campo(SharedString::new());
    g.set_adicionando(false);
    recalcular(j);
    {
        let mut e = s.estado.borrow_mut();
        let ed = &mut e.itens;
        ed.entrada = entrada;
        ed.geracao += 1;
        ed.adicionando = false;
        ed.produtos.clear();
    }
    nova_busca(s, j);
}

/// Busca de produto limpa, com os primeiros produtos.
pub(crate) fn nova_busca(s: &Shell, j: &AppWindow) {
    let g = j.global::<ItensUi>();
    g.set_busca_produto(SharedString::new());
    g.set_opcoes_produto(modelo(Vec::new()));
    g.set_produto(0);
    s.estado.borrow_mut().itens.resultados.clear();
    buscar_produtos(s, j);
}

/// Produtos que casam com a busca (vazia = os primeiros por codigo): so ativos, menos nos
/// relatorios (o historico de um produto inativo continua consultavel).
fn buscar_produtos(s: &Shell, j: &AppWindow) {
    let g = j.global::<ItensUi>();
    let (cliente, seq) = {
        let mut e = s.estado.borrow_mut();
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.itens.seq_busca += 1;
        (cliente, e.itens.seq_busca)
    };
    let busca = g.get_busca_produto().trim().to_owned();
    let filtro = FiltroProdutos {
        busca: (!busca.is_empty()).then_some(busca),
        ativos: (j.get_tela_atual() != Tela::Relatorios).then_some(true),
        apos_codigo: None,
        limite: Some(LIMITE_BUSCA),
    };
    s.carregar(
        async move { cliente.produtos(&filtro).await },
        move |s, j, produtos| {
            let mut e = s.estado.borrow_mut();
            if e.itens.seq_busca != seq {
                return;
            }
            let g = j.global::<ItensUi>();
            let opcoes = produtos
                .iter()
                .map(|p| format!("{} · {} ({})", p.codigo, p.descricao, sigla(p.unidade)).into())
                .collect();
            g.set_opcoes_produto(modelo(opcoes));
            g.set_produto(0);
            e.itens.resultados = produtos;
        },
    );
}

/// Acrescenta o produto do combo; na saida busca antes os lotes (FEFO) ou as series em estoque.
fn adicionar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ItensUi>();
    let (cliente, produto, entrada, geracao) = {
        let mut e = s.estado.borrow_mut();
        let cliente = e.cliente_sessao();
        let ed = &mut e.itens;
        let (false, Some(cliente), Some(produto)) = (
            ed.adicionando,
            cliente,
            usize::try_from(g.get_produto())
                .ok()
                .and_then(|pos| ed.resultados.get(pos)),
        ) else {
            return;
        };
        let produto = produto.clone();
        ed.adicionando = true;
        (cliente, produto, ed.entrada, ed.geracao)
    };
    g.set_adicionando(true);
    let (id, rastreio) = (produto.id, produto.rastreio);
    s.carregar(
        // Erro volta como valor: o "Adicionar" precisa ser liberado de qualquer jeito.
        async move {
            Ok(async {
                Ok(match (entrada, rastreio) {
                    (false, Rastreio::Lote) => (cliente.lotes(id).await?, Vec::new()),
                    (false, Rastreio::Serie) => (Vec::new(), cliente.series(id).await?),
                    _ => (Vec::new(), Vec::new()),
                })
            }
            .await)
        },
        move |s, j, r| {
            let g = j.global::<ItensUi>();
            let mut estado = s.estado.borrow_mut();
            if estado.itens.geracao != geracao {
                return;
            }
            estado.itens.adicionando = false;
            g.set_adicionando(false);
            let (lotes, series) = match r {
                Ok(v) => v,
                Err(erro) => {
                    drop(estado);
                    return s.aviso_de_erro(j, &erro);
                }
            };
            if !aberto(j) {
                return;
            }
            let item = ItemNotaUi {
                produto_id: produto.id.to_string().into(),
                produto: format!("{} · {}", produto.codigo, produto.descricao).into(),
                sigla: sigla(produto.unidade).into(),
                rastreio: indice(&RASTREIOS, &produto.rastreio),
                entrada,
                opcoes_lote: modelo(
                    lotes
                        .iter()
                        .map(|lote| opcao_lote(j, lote, produto.unidade))
                        .collect(),
                ),
                lote_ids: modelo(lotes.iter().map(|l| l.lote_id.to_string().into()).collect()),
                // Saida: o primeiro lote e o que vence primeiro (FEFO).
                lote: 0,
                series: modelo(
                    series
                        .into_iter()
                        .map(|n| ItemSerie {
                            numero: n.into(),
                            marcada: false,
                        })
                        .collect(),
                ),
                ..ItemNotaUi::default()
            };
            estado.itens.produtos.push(produto);
            drop(estado);
            let itens = g.get_itens();
            match itens.as_any().downcast_ref::<VecModel<ItemNotaUi>>() {
                Some(v) => v.push(item),
                None => g.set_itens(modelo(itens.iter().chain([item]).collect())),
            }
            recalcular(j);
        },
    );
}

fn remover(j: &AppWindow, i: i32) {
    let g = j.global::<ItensUi>();
    let itens = g.get_itens();
    let (Ok(i), Some(v)) = (
        usize::try_from(i),
        itens.as_any().downcast_ref::<VecModel<ItemNotaUi>>(),
    ) else {
        return;
    };
    if i < v.row_count() {
        v.remove(i);
    }
    // Os indices das linhas seguintes mudam: o destaque deixaria de valer.
    if item_do_campo(&j.global::<ErroCampo>().get_campo()).is_some() {
        j.global::<ErroCampo>().set_campo(SharedString::new());
    }
    g.set_item_erro(-1);
    recalcular(j);
}

/// Subtotais e total ao vivo; com serie, a quantidade da linha e o numero de series.
fn recalcular(j: &AppWindow) {
    let g = j.global::<ItensUi>();
    let modelo_itens = g.get_itens();
    let itens: Vec<ItemNotaUi> = modelo_itens.iter().collect();
    for (i, it) in itens.iter().enumerate() {
        if it.rastreio != SERIE {
            continue;
        }
        let q: SharedString = quantidade_do_item(it)
            .map(decimal_para_campo)
            .unwrap_or_default()
            .into();
        if it.quantidade != q {
            modelo_itens.set_row_data(
                i,
                ItemNotaUi {
                    quantidade: q,
                    ..it.clone()
                },
            );
        }
    }
    let texto = |v: Option<Decimal>| -> SharedString {
        v.map_or_else(|| "—".into(), |v| moeda(v).into())
    };
    g.set_subtotais(modelo(itens.iter().map(|it| texto(subtotal(it))).collect()));
    g.set_total(texto(total_da_nota(&itens)));
}

/// Esquece os itens (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<ItensUi>();
    g.set_itens(modelo(Vec::new()));
    g.set_opcoes_produto(modelo(Vec::new()));
    g.set_busca_produto(SharedString::new());
    g.set_adicionando(false);
    g.set_item_erro(-1);
}

#[cfg(test)]
mod testes {
    use super::*;
    use dominio::produtos::Unidade;

    fn produto(id: u128, unidade: Unidade, rastreio: Rastreio) -> ProdutoSaida {
        ProdutoSaida {
            id: Uuid::from_u128(id),
            codigo: format!("P-{id}"),
            ean: None,
            descricao: "Produto".into(),
            unidade,
            ncm: None,
            categoria: None,
            fornecedor_principal_id: None,
            rastreio,
            ativo: true,
            criado_em: chrono::Utc::now(),
        }
    }

    fn item(id: u128, quantidade: &str, valor: &str) -> ItemNotaUi {
        ItemNotaUi {
            produto_id: Uuid::from_u128(id).to_string().into(),
            entrada: true,
            quantidade: quantidade.into(),
            valor: valor.into(),
            ..ItemNotaUi::default()
        }
    }

    #[test]
    fn itens_da_ui_aponta_item_invalido() {
        let produtos = [
            produto(1, Unidade::Kg, Rastreio::Nenhum),
            produto(2, Unidade::Un, Rastreio::Nenhum),
        ];
        let ok = itens_da_ui(&[item(1, "1,5", "2"), item(2, "3", "0")], &produtos, true).unwrap();
        assert_eq!(ok[0].quantidade, Decimal::new(15, 1));
        assert_eq!(ok[1].valor_unitario, Decimal::ZERO, "valor zero vale");
        assert_eq!(
            itens_da_ui(&[item(1, "2", "1"), item(2, "1,5", "1")], &produtos, true).unwrap_err(),
            (1, "quantidade", "QUANTIDADE_INTEIRA")
        );
        assert_eq!(
            itens_da_ui(&[item(1, "abc", "1")], &produtos, true).unwrap_err(),
            (0, "quantidade", "DADOS_INVALIDOS")
        );
        assert_eq!(
            itens_da_ui(&[item(1, "1", "-1")], &produtos, true).unwrap_err(),
            (0, "valor_unitario", "DADOS_INVALIDOS")
        );
        // Sem valor (transferencia): o campo e ignorado.
        let sem = itens_da_ui(&[item(1, "1", "")], &produtos, false).unwrap();
        assert_eq!(sem[0].valor_unitario, Decimal::ZERO);
        assert_eq!(
            itens_da_ui(&[item(9, "1", "1")], &produtos, true).unwrap_err(),
            (0, "produto_id", "DADOS_INVALIDOS")
        );
    }

    #[test]
    fn itens_da_ui_lote_e_serie() {
        let produtos = [
            produto(1, Unidade::Kg, Rastreio::Lote),
            produto(2, Unidade::Un, Rastreio::Serie),
        ];
        // Entrada de lote: codigo obrigatorio, validade opcional mas valida.
        let mut lote = item(1, "1", "1");
        assert_eq!(
            itens_da_ui(&[lote.clone()], &produtos, true).unwrap_err(),
            (0, "lote", "OBRIGATORIO")
        );
        lote.lote_codigo = " A ".into();
        lote.validade = "31/02/2027".into();
        assert_eq!(
            itens_da_ui(&[lote.clone()], &produtos, true).unwrap_err(),
            (0, "validade", "DATA_INVALIDA")
        );
        lote.validade = String::new().into();
        let l = itens_da_ui(&[lote.clone()], &produtos, true).unwrap();
        assert_eq!(l[0].lote.as_ref().map(|l| l.codigo.as_str()), Some("A"));
        // Saida de lote: o id do combo.
        let lote_id = Uuid::from_u128(77);
        lote.entrada = false;
        lote.lote_ids = modelo(vec![lote_id.to_string().into()]);
        let l = itens_da_ui(&[lote], &produtos, true).unwrap();
        assert_eq!((l[0].lote_id, l[0].lote.is_none()), (Some(lote_id), true));
        // Serie: a quantidade e o numero de series; repetida e vazia barradas.
        let mut serie = item(2, "", "10");
        serie.series_texto = "S1, S2".into();
        let s = itens_da_ui(&[serie.clone()], &produtos, true).unwrap();
        assert_eq!((s[0].quantidade, s[0].series.len()), (Decimal::from(2), 2));
        serie.series_texto = "S1, S1".into();
        assert_eq!(
            itens_da_ui(&[serie.clone()], &produtos, true).unwrap_err(),
            (0, "series", "SERIE_REPETIDA")
        );
        serie.entrada = false;
        serie.series = modelo(vec![ItemSerie {
            numero: "S9".into(),
            marcada: false,
        }]);
        assert_eq!(
            itens_da_ui(&[serie], &produtos, true).unwrap_err(),
            (0, "series", "SERIE_OBRIGATORIA")
        );
    }

    #[test]
    fn total_ao_vivo() {
        let itens = [item(1, "2", "10,00"), item(2, "1", "5,50")];
        assert_eq!(total_da_nota(&itens), Some(Decimal::new(2550, 2)));
        assert_eq!(total_da_nota(&[]), Some(Decimal::ZERO));
        // Incompleto: sem total.
        assert_eq!(total_da_nota(&[item(1, "2", "")]), None);
        // Arredonda cada item como a API: 3 * 0,3333 = 0,9999 -> 1,00.
        assert_eq!(
            total_da_nota(&[item(1, "3", "0,3333")]),
            Some(Decimal::new(100, 2))
        );
        let mut serie = item(2, "", "4");
        serie.rastreio = SERIE;
        serie.series_texto = "A, B, C".into();
        assert_eq!(total_da_nota(&[serie]), Some(Decimal::from(12)));
    }

    #[test]
    fn campo_de_item() {
        assert_eq!(
            item_do_campo("itens[12].quantidade"),
            Some((12, "quantidade"))
        );
        assert_eq!(item_do_campo("itens"), None);
        assert_eq!(item_do_campo("itens[x].quantidade"), None);
        assert_eq!(item_do_campo("numero"), None);
    }
}
