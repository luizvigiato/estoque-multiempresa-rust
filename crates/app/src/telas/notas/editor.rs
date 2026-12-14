//! Editor da nota nova: cabecalho (parceiro pelo papel, numero, serie, emissao, chave), itens
//! (produto por busca; lote e series conforme o rastreio) e total ao vivo.
use super::super::{
    busca_com_pausa,
    estoque::{opcao_lote, series_de_texto},
    formatar_documento,
    produtos::{RASTREIOS, indice, sigla},
    shell::{Shell, erro_campo, modelo},
};
use super::{filtrar, formatar_chave};
use crate::estado::erros::tratar_erro;
use crate::formato::{data_de_texto, decimal_de_texto, decimal_positivo_de_texto, moeda};
use crate::{AppWindow, ErroCampo, ItemNotaUi, ItemSerie, NotasUi, Tela};
use chrono::Local;
use dominio::{
    documentos::ChaveNfe,
    estoque::{ItemNotaEntrada, LoteEntrada, NotaEntrada, TipoNota},
    produtos::{
        ErroQuantidade, FiltroParceiros, FiltroProdutos, ProdutoSaida, Rastreio, validar_quantidade,
    },
};
use rust_decimal::{Decimal, RoundingStrategy};
use slint::{ComponentHandle, Model, SharedString, VecModel};
use uuid::Uuid;

/// `ItemNotaUi.rastreio` de produto com numero de serie (indice em `RASTREIOS`).
const SERIE: i32 = 2;

/// Campos do cabecalho que a API (ou a validacao local) pode apontar.
const CAMPOS: &[&str] = &[
    "parceiro_id",
    "numero",
    "serie",
    "emissao",
    "chave",
    "itens",
];

/// Resultados da busca de produto mostrados no combo.
const LIMITE_BUSCA: i64 = 20;

/// Estado do editor aberto. `geracao` muda a cada nota nova: respostas de um editor anterior
/// sao descartadas.
#[derive(Default)]
pub(super) struct Editor {
    entrada: bool,
    geracao: u64,
    seq_busca: u64,
    /// Ids das opcoes do combo de parceiro.
    parceiros: Vec<Uuid>,
    /// Opcoes do combo de produto.
    resultados: Vec<ProdutoSaida>,
    /// Produtos das linhas (unidade e rastreio para validar).
    produtos: Vec<ProdutoSaida>,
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
    let valor_unitario = valor_de_texto(&it.valor).ok_or(("valor_unitario", "DADOS_INVALIDOS"))?;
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

/// Itens da nota a partir do editor. `Err((indice, campo, chave))` na primeira validacao local
/// que falha: o campo e o de `itens[indice].campo` na API e a chave, a mensagem.
pub fn itens_da_ui(
    itens: &[ItemNotaUi],
    produtos: &[ProdutoSaida],
) -> Result<Vec<ItemNotaEntrada>, (usize, &'static str, &'static str)> {
    itens
        .iter()
        .enumerate()
        .map(|(i, it)| item_da_ui(it, produtos).map_err(|(c, k)| (i, c, k)))
        .collect()
}

/// `itens[2].quantidade` -> `(2, "quantidade")`.
fn item_do_campo(c: &str) -> Option<(usize, &str)> {
    let (i, campo) = c.strip_prefix("itens[")?.split_once("].")?;
    Some((i.parse().ok()?, campo))
}

/// Destaca o campo e, se for de um item, a linha inteira.
fn destacar(j: &AppWindow, campo: &str, chave: &str) {
    erro_campo(j, campo, chave);
    let g = j.global::<NotasUi>();
    let (i, c) =
        item_do_campo(campo).map_or((-1, ""), |(i, c)| (i32::try_from(i).unwrap_or(-1), c));
    g.set_item_erro(i);
    g.set_item_erro_campo(c.into());
}

pub(super) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    g.on_nova(s.com(nova));
    let (agora, pausada) = busca_com_pausa(s, Tela::Notas, buscar_produtos);
    g.on_buscar_produto(agora);
    g.on_busca_produto_editada(pausada);
    let adicionar = s.com(|s, j, ()| adicionar(s, j));
    g.on_adicionar_item(move || adicionar(()));
    g.on_remover_item(s.com(|_, j, i: i32| remover(j, i)));
    let editado = s.com(|_, j, ()| recalcular(j));
    g.on_item_editado(move || editado(()));
    let chave = s.com(|_, j, ()| {
        let g = j.global::<NotasUi>();
        g.set_chave(formatar_chave(g.get_chave().trim()).into());
    });
    g.on_formatar_chave(move || chave(()));
    let registrar = s.com(|s, j, ()| registrar(s, j));
    g.on_registrar(move || registrar(()));
}

/// Abre o editor vazio e carrega parceiros do papel (fornecedor na entrada, cliente na saida)
/// e os primeiros produtos.
fn nova(s: &Shell, j: &AppWindow, entrada: bool) {
    let g = j.global::<NotasUi>();
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    j.global::<ErroCampo>().set_campo(SharedString::new());
    j.set_aviso(SharedString::new());
    g.set_editor_entrada(entrada);
    g.set_opcoes_parceiro(modelo(Vec::new()));
    g.set_parceiro(-1);
    g.set_numero(SharedString::new());
    g.set_serie(SharedString::new());
    g.set_emissao(Local::now().format("%d/%m/%Y").to_string().into());
    g.set_chave(SharedString::new());
    g.set_busca_produto(SharedString::new());
    g.set_opcoes_produto(modelo(Vec::new()));
    g.set_produto(0);
    g.set_itens(modelo(Vec::new()));
    g.set_item_erro(-1);
    g.set_item_erro_campo(SharedString::new());
    recalcular(j);
    g.set_editando(true);
    let geracao = {
        let mut e = s.estado.borrow_mut();
        let ed = &mut e.notas.editor;
        ed.entrada = entrada;
        ed.geracao += 1;
        ed.parceiros.clear();
        ed.resultados.clear();
        ed.produtos.clear();
        ed.geracao
    };
    let papel = if entrada { "fornecedor" } else { "cliente" };
    s.carregar(
        async move {
            cliente
                .parceiros(&FiltroParceiros {
                    busca: None,
                    papel: Some(papel.into()),
                })
                .await
        },
        move |s, j, parceiros| {
            let mut e = s.estado.borrow_mut();
            if e.notas.editor.geracao != geracao {
                return;
            }
            let ativos: Vec<_> = parceiros.into_iter().filter(|p| p.ativo).collect();
            let opcoes = ativos
                .iter()
                .map(|p| format!("{} · {}", p.nome, formatar_documento(&p.documento)).into())
                .collect();
            j.global::<NotasUi>().set_opcoes_parceiro(modelo(opcoes));
            e.notas.editor.parceiros = ativos.into_iter().map(|p| p.id).collect();
        },
    );
    buscar_produtos(s, j);
}

/// Produtos ativos que casam com a busca (vazia = os primeiros por codigo).
fn buscar_produtos(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    let (cliente, seq) = {
        let mut e = s.estado.borrow_mut();
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.notas.editor.seq_busca += 1;
        (cliente, e.notas.editor.seq_busca)
    };
    let busca = g.get_busca_produto().trim().to_owned();
    let filtro = FiltroProdutos {
        busca: (!busca.is_empty()).then_some(busca),
        ativos: Some(true),
        apos_codigo: None,
        limite: Some(LIMITE_BUSCA),
    };
    s.carregar(
        async move { cliente.produtos(&filtro).await },
        move |s, j, produtos| {
            let mut e = s.estado.borrow_mut();
            if e.notas.editor.seq_busca != seq {
                return;
            }
            let g = j.global::<NotasUi>();
            let opcoes = produtos
                .iter()
                .map(|p| format!("{} · {} ({})", p.codigo, p.descricao, sigla(p.unidade)).into())
                .collect();
            g.set_opcoes_produto(modelo(opcoes));
            g.set_produto(0);
            e.notas.editor.resultados = produtos;
        },
    );
}

/// Acrescenta o produto do combo; na saida busca antes os lotes (FEFO) ou as series em estoque.
fn adicionar(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    let (cliente, produto, entrada, geracao) = {
        let e = s.estado.borrow();
        let ed = &e.notas.editor;
        let (Some(cliente), Some(produto)) = (
            e.cliente_sessao(),
            usize::try_from(g.get_produto())
                .ok()
                .and_then(|pos| ed.resultados.get(pos)),
        ) else {
            return;
        };
        (cliente, produto.clone(), ed.entrada, ed.geracao)
    };
    let (id, rastreio) = (produto.id, produto.rastreio);
    s.carregar(
        async move {
            Ok(match (entrada, rastreio) {
                (false, Rastreio::Lote) => (cliente.lotes(id).await?, Vec::new()),
                (false, Rastreio::Serie) => (Vec::new(), cliente.series(id).await?),
                _ => (Vec::new(), Vec::new()),
            })
        },
        move |s, j, (lotes, series)| {
            let g = j.global::<NotasUi>();
            let mut estado = s.estado.borrow_mut();
            if estado.notas.editor.geracao != geracao || !g.get_editando() {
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
            estado.notas.editor.produtos.push(produto);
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
    let g = j.global::<NotasUi>();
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
    let g = j.global::<NotasUi>();
    let modelo_itens = g.get_itens();
    let itens: Vec<ItemNotaUi> = modelo_itens.iter().collect();
    for (i, it) in itens.iter().enumerate() {
        if it.rastreio != SERIE {
            continue;
        }
        let q: SharedString = quantidade_do_item(it)
            .map(|q| q.to_string())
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

/// Nota a partir do editor; `Err((campo, chave))` na primeira validacao local.
fn nota_da_ui(g: &NotasUi<'_>, ed: &Editor) -> Result<NotaEntrada, (String, &'static str)> {
    let obrigatorio = |campo: &str, v: SharedString| {
        let v = v.trim().to_owned();
        if v.is_empty() {
            Err((campo.to_owned(), "OBRIGATORIO"))
        } else {
            Ok(v)
        }
    };
    let parceiro_id = usize::try_from(g.get_parceiro())
        .ok()
        .and_then(|i| ed.parceiros.get(i).copied())
        .ok_or(("parceiro_id".to_owned(), "OBRIGATORIO"))?;
    let numero = obrigatorio("numero", g.get_numero())?;
    let serie = obrigatorio("serie", g.get_serie())?;
    let emissao = data_de_texto(&g.get_emissao()).ok_or(("emissao".to_owned(), "DATA_INVALIDA"))?;
    let chave = match g.get_chave().trim() {
        "" => None,
        c => Some(
            ChaveNfe::parse(c)
                .map_err(|_| ("chave".to_owned(), "DADOS_INVALIDOS"))?
                .digitos()
                .to_owned(),
        ),
    };
    let itens: Vec<ItemNotaUi> = g.get_itens().iter().collect();
    if itens.is_empty() {
        return Err(("itens".to_owned(), "OBRIGATORIO"));
    }
    let itens =
        itens_da_ui(&itens, &ed.produtos).map_err(|(i, c, k)| (format!("itens[{i}].{c}"), k))?;
    Ok(NotaEntrada {
        tipo: if ed.entrada {
            TipoNota::Entrada
        } else {
            TipoNota::Saida
        },
        numero,
        serie,
        chave,
        emissao,
        parceiro_id,
        observacao: None,
        itens,
    })
}

fn registrar(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    let montado = {
        let e = s.estado.borrow();
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        nota_da_ui(&g, &e.notas.editor).map(|n| (cliente, n))
    };
    let (cliente, nota) = match montado {
        Ok(v) => v,
        Err((campo, chave)) => return destacar(j, &campo, chave),
    };
    s.enviar(
        &[],
        // Erro volta como valor: campos `itens[i].x` nao cabem na lista fixa do shell.
        async move { Ok(cliente.criar_nota(&nota).await) },
        |s, j, r| match r {
            Ok(_) => {
                j.global::<NotasUi>().set_editando(false);
                j.set_aviso("NOTA_REGISTRADA".into());
                filtrar(s, j);
            }
            Err(erro) => match tratar_erro(&erro) {
                (chave, Some(c), _)
                    if CAMPOS.contains(&c.as_str()) || item_do_campo(&c).is_some() =>
                {
                    destacar(j, &c, &chave);
                }
                _ => s.aviso_de_erro(j, &erro),
            },
        },
    );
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
        let ok = itens_da_ui(&[item(1, "1,5", "2"), item(2, "3", "0")], &produtos).unwrap();
        assert_eq!(ok[0].quantidade, Decimal::new(15, 1));
        assert_eq!(ok[1].valor_unitario, Decimal::ZERO, "valor zero vale");
        assert_eq!(
            itens_da_ui(&[item(1, "2", "1"), item(2, "1,5", "1")], &produtos).unwrap_err(),
            (1, "quantidade", "QUANTIDADE_INTEIRA")
        );
        assert_eq!(
            itens_da_ui(&[item(1, "abc", "1")], &produtos).unwrap_err(),
            (0, "quantidade", "DADOS_INVALIDOS")
        );
        assert_eq!(
            itens_da_ui(&[item(1, "1", "-1")], &produtos).unwrap_err(),
            (0, "valor_unitario", "DADOS_INVALIDOS")
        );
        assert_eq!(
            itens_da_ui(&[item(9, "1", "1")], &produtos).unwrap_err(),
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
            itens_da_ui(&[lote.clone()], &produtos).unwrap_err(),
            (0, "lote", "OBRIGATORIO")
        );
        lote.lote_codigo = " A ".into();
        lote.validade = "31/02/2027".into();
        assert_eq!(
            itens_da_ui(&[lote.clone()], &produtos).unwrap_err(),
            (0, "validade", "DATA_INVALIDA")
        );
        lote.validade = String::new().into();
        let l = itens_da_ui(&[lote.clone()], &produtos).unwrap();
        assert_eq!(l[0].lote.as_ref().map(|l| l.codigo.as_str()), Some("A"));
        // Saida de lote: o id do combo.
        let lote_id = Uuid::from_u128(77);
        lote.entrada = false;
        lote.lote_ids = modelo(vec![lote_id.to_string().into()]);
        let l = itens_da_ui(&[lote], &produtos).unwrap();
        assert_eq!((l[0].lote_id, l[0].lote.is_none()), (Some(lote_id), true));
        // Serie: a quantidade e o numero de series; repetida e vazia barradas.
        let mut serie = item(2, "", "10");
        serie.series_texto = "S1, S2".into();
        let s = itens_da_ui(&[serie.clone()], &produtos).unwrap();
        assert_eq!((s[0].quantidade, s[0].series.len()), (Decimal::from(2), 2));
        serie.series_texto = "S1, S1".into();
        assert_eq!(
            itens_da_ui(&[serie.clone()], &produtos).unwrap_err(),
            (0, "series", "SERIE_REPETIDA")
        );
        serie.entrada = false;
        serie.series = modelo(vec![ItemSerie {
            numero: "S9".into(),
            marcada: false,
        }]);
        assert_eq!(
            itens_da_ui(&[serie], &produtos).unwrap_err(),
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
