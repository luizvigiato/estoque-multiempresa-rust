//! Editor da nota nova: cabecalho (parceiro pelo papel, numero, serie, emissao, chave) e
//! envio; os itens ficam em `telas::itens`.
use super::super::{
    formatar_documento, itens,
    shell::{Shell, modelo},
};
use super::{filtrar, formatar_chave};
use crate::estado::erros::tratar_erro;
use crate::formato::data_de_texto;
use crate::{AppWindow, ErroCampo, ItemNotaUi, ItensUi, NotasUi};
use chrono::{Days, Local, NaiveDate};
use dominio::{
    documentos::ChaveNfe,
    estoque::{NotaEntrada, TipoNota},
    fornecedores::{ConferenciaEntrada, SituacaoFornecedor},
    produtos::{FiltroParceiros, ProdutoSaida},
};
use slint::{ComponentHandle, Model, SharedString};
use uuid::Uuid;

/// Campos do cabecalho que a API (ou a validacao local) pode apontar.
const CAMPOS: &[&str] = &[
    "parceiro_id",
    "numero",
    "serie",
    "emissao",
    "chave",
    "conferencia",
    "conferencia.data_prevista",
    "conferencia.data_recebida",
    "conferencia.observacao",
    "itens",
];

/// Teto da observacao da conferencia (o mesmo da API), em caracteres.
const MAX_OBSERVACAO: usize = 1000;

/// Cabecalho do editor aberto. `geracao` muda a cada nota nova: respostas de um editor
/// anterior sao descartadas.
#[derive(Default)]
pub(super) struct Editor {
    entrada: bool,
    geracao: u64,
    /// Id e prazo de entrega das opcoes do combo de parceiro.
    parceiros: Vec<(Uuid, Option<i32>)>,
}

pub(super) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    g.on_nova(s.com(nova));
    let chave = s.com(|_, j, ()| {
        let g = j.global::<NotasUi>();
        g.set_chave(formatar_chave(g.get_chave().trim()).into());
    });
    g.on_formatar_chave(move || chave(()));
    let registrar = s.com(|s, j, ()| registrar(s, j));
    g.on_registrar(move || registrar(()));
    let sugerir = s.com(|s, j, ()| sugerir_prevista(s, j));
    g.on_sugerir_prevista(move || sugerir(()));
}

fn data(d: NaiveDate) -> SharedString {
    d.format("%d/%m/%Y").to_string().into()
}

/// Entrega prevista: emissao + prazo de entrega do fornecedor (sem prazo, a propria emissao).
fn prevista(emissao: NaiveDate, prazo: Option<i32>) -> NaiveDate {
    emissao + Days::new(prazo.and_then(|d| u64::try_from(d).ok()).unwrap_or(0))
}

/// Recalcula a prevista com o fornecedor e a emissao atuais, se o usuario nao a editou.
fn sugerir_prevista(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    let Some(emissao) = data_de_texto(&g.get_emissao()) else {
        return;
    };
    if g.get_conf_prevista_editada() {
        return;
    }
    let prazo = usize::try_from(g.get_parceiro())
        .ok()
        .and_then(|i| s.estado.borrow().notas.editor.parceiros.get(i).copied())
        .and_then(|(_, p)| p);
    g.set_conf_prevista(data(prevista(emissao, prazo)));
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
    let hoje = data(Local::now().date_naive());
    g.set_emissao(hoje.clone());
    g.set_chave(SharedString::new());
    g.set_conf_prevista(hoje.clone());
    g.set_conf_prevista_editada(false);
    g.set_conf_recebida(hoje);
    g.set_conf_conforme(true);
    g.set_conf_sem_avaria(true);
    g.set_conf_observacao(SharedString::new());
    g.set_editando(true);
    let geracao = {
        let mut e = s.estado.borrow_mut();
        let ed = &mut e.notas.editor;
        ed.entrada = entrada;
        ed.geracao += 1;
        ed.parceiros.clear();
        ed.geracao
    };
    let papel = if entrada { "fornecedor" } else { "cliente" };
    s.carregar(
        async move {
            cliente
                .parceiros(&FiltroParceiros {
                    busca: None,
                    papel: Some(papel.into()),
                    // Nota de entrada so de fornecedor ativo (a API recusa os outros).
                    situacao: entrada.then_some(SituacaoFornecedor::Ativo),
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
            e.notas.editor.parceiros = ativos
                .into_iter()
                .map(|p| (p.id, p.prazo_entrega_dias))
                .collect();
        },
    );
    itens::abrir(s, j, entrada, true);
}

/// Nota a partir do editor; `Err((campo, chave))` na primeira validacao local.
fn nota_da_ui(
    g: &NotasUi<'_>,
    ed: &Editor,
    itens: &[ItemNotaUi],
    produtos: &[ProdutoSaida],
) -> Result<NotaEntrada, (String, &'static str)> {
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
        .and_then(|i| ed.parceiros.get(i))
        .map(|(id, _)| *id)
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
    let conferencia = if ed.entrada {
        Some(conferencia_da_ui(g, emissao, Local::now().date_naive())?)
    } else {
        None
    };
    if itens.is_empty() {
        return Err(("itens".to_owned(), "OBRIGATORIO"));
    }
    let itens = itens::itens_da_ui(itens, produtos, true)
        .map_err(|(i, c, k)| (format!("itens[{i}].{c}"), k))?;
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
        conferencia,
        itens,
    })
}

/// Bloco Conferencia com as regras da API: recebida entre a emissao e hoje, prevista (vazia =
/// a API usa a emissao) nao antes da emissao, observacao ate 1000 caracteres.
fn conferencia_da_ui(
    g: &NotasUi<'_>,
    emissao: NaiveDate,
    hoje: NaiveDate,
) -> Result<ConferenciaEntrada, (String, &'static str)> {
    let erro = |campo: &str, chave| (format!("conferencia.{campo}"), chave);
    let data_prevista = match g.get_conf_prevista().trim() {
        "" => None,
        t => Some(data_de_texto(t).ok_or_else(|| erro("data_prevista", "DATA_INVALIDA"))?),
    };
    if data_prevista.is_some_and(|d| d < emissao) {
        return Err(erro("data_prevista", "ANTES_DA_EMISSAO"));
    }
    let data_recebida = match g.get_conf_recebida().trim() {
        "" => return Err(erro("data_recebida", "OBRIGATORIO")),
        t => data_de_texto(t).ok_or_else(|| erro("data_recebida", "DATA_INVALIDA"))?,
    };
    if data_recebida < emissao {
        return Err(erro("data_recebida", "ANTES_DA_EMISSAO"));
    }
    if data_recebida > hoje {
        return Err(erro("data_recebida", "DATA_FUTURA"));
    }
    let observacao = g.get_conf_observacao().trim().to_owned();
    if observacao.chars().count() > MAX_OBSERVACAO {
        return Err(erro("observacao", "TEXTO_LONGO"));
    }
    Ok(ConferenciaEntrada {
        data_prevista,
        data_recebida,
        quantidade_conforme: g.get_conf_conforme(),
        sem_avaria: g.get_conf_sem_avaria(),
        observacao: (!observacao.is_empty()).then_some(observacao),
    })
}

fn registrar(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    let montado = {
        let e = s.estado.borrow();
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        let linhas: Vec<ItemNotaUi> = j.global::<ItensUi>().get_itens().iter().collect();
        nota_da_ui(&g, &e.notas.editor, &linhas, &e.itens.produtos).map(|n| (cliente, n))
    };
    let (cliente, nota) = match montado {
        Ok(v) => v,
        Err((campo, chave)) => return itens::destacar(j, &campo, chave),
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
                    if CAMPOS.contains(&c.as_str()) || itens::item_do_campo(&c).is_some() =>
                {
                    itens::destacar(j, &c, &chave);
                }
                _ => s.aviso_de_erro(j, &erro),
            },
        },
    );
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn prevista_soma_o_prazo_a_emissao() {
        let emissao = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        assert_eq!(
            prevista(emissao, Some(5)),
            NaiveDate::from_ymd_opt(2027, 1, 2).unwrap()
        );
        assert_eq!(prevista(emissao, None), emissao);
        assert_eq!(prevista(emissao, Some(-1)), emissao);
    }
}
