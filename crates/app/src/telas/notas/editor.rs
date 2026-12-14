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
use chrono::Local;
use dominio::{
    documentos::ChaveNfe,
    estoque::{NotaEntrada, TipoNota},
    fornecedores::ConferenciaEntrada,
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
    "itens",
];

/// Cabecalho do editor aberto. `geracao` muda a cada nota nova: respostas de um editor
/// anterior sao descartadas.
#[derive(Default)]
pub(super) struct Editor {
    entrada: bool,
    geracao: u64,
    /// Ids das opcoes do combo de parceiro.
    parceiros: Vec<Uuid>,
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
                    situacao: None,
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
        // Task 7: bloco de conferência na tela. Ate la, a entrada vai conferida hoje, sem
        // ocorrencias.
        conferencia: ed.entrada.then(|| ConferenciaEntrada {
            data_prevista: None,
            data_recebida: Local::now().date_naive(),
            quantidade_conforme: true,
            sem_avaria: true,
            observacao: None,
        }),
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
