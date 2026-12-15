//! Tela Notas: lista da filial ativa (`GET /notas`, cursor `antes_de_id`, filtros tipo e
//! periodo de emissao), nota nova (`POST /notas`, em `editor`), detalhe (`GET /notas/{id}`) e
//! estorno da nota inteira (`POST /notas/{id}/estornar`).
mod editor;

use super::documentos;
use super::estoque::{curto, data_hora};
use super::shell::{Shell, erro_campo, modelo};
use crate::formato::{data_de_texto, decimal_para_texto, moeda};
use crate::{AppWindow, DetalheNota, ErroCampo, LinhaItemNota, LinhaNota, NotasUi};
use chrono::NaiveDate;
use dominio::{
    documentos::ChaveNfe,
    estoque::{EstornoEntrada, FiltroNotas, NotaResumo, NotaSaida, TipoNota},
    fornecedores::TipoEntidadeDocumento,
    permissoes::Permissao,
};
use rust_decimal::RoundingStrategy;
use slint::{ComponentHandle, Model, SharedString, VecModel};
use uuid::Uuid;

/// Filtro aplicado (com o cursor da proxima pagina), nota do detalhe e estado do editor.
/// Cada carga tem seu numero de sequencia: so a resposta mais recente e aceita.
#[derive(Default)]
pub(crate) struct Consulta {
    filtro: FiltroNotas,
    seq: u64,
    seq_detalhe: u64,
    detalhe: Option<Uuid>,
    editor: editor::Editor,
}

/// Chave de acesso em blocos de 4 digitos se valida; senao o texto como veio.
#[must_use]
pub fn formatar_chave(s: &str) -> String {
    ChaveNfe::parse(s).map_or_else(
        |_| s.to_owned(),
        |c| {
            let d = c.digitos();
            (0..d.len())
                .step_by(4)
                .map(|i| &d[i..(i + 4).min(d.len())])
                .collect::<Vec<_>>()
                .join(" ")
        },
    )
}

pub(crate) fn data(d: NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
}

#[must_use]
pub fn linha_da_nota(n: &NotaResumo) -> LinhaNota {
    LinhaNota {
        id: n.id.to_string().into(),
        entrada: n.tipo == TipoNota::Entrada,
        numero: format!("{} / {}", n.numero, n.serie).into(),
        emissao: data(n.emissao).into(),
        parceiro: n.parceiro_nome.as_str().into(),
        total: moeda(n.total).into(),
        estornada: n.estornada,
    }
}

fn detalhe_da_nota(n: &NotaSaida) -> (DetalheNota, Vec<LinhaItemNota>) {
    let d = DetalheNota {
        id: curto(n.id).into(),
        entrada: n.tipo == TipoNota::Entrada,
        numero: format!("{} / {}", n.numero, n.serie).into(),
        parceiro: n.parceiro_nome.as_str().into(),
        emissao: data(n.emissao).into(),
        registrada: data_hora(n.criado_em).into(),
        chave: n
            .chave
            .as_deref()
            .map(formatar_chave)
            .unwrap_or_default()
            .into(),
        total: moeda(n.total).into(),
        estornada: n.estornada,
        ..DetalheNota::default()
    };
    let d = match &n.conferencia {
        Some(c) => DetalheNota {
            com_conferencia: true,
            conf_prevista: data(c.data_prevista).into(),
            conf_recebida: data(c.data_recebida).into(),
            conf_conforme: c.quantidade_conforme,
            conf_sem_avaria: c.sem_avaria,
            conf_no_prazo: c.no_prazo,
            conf_nota: decimal_para_texto(c.nota, 2).into(),
            conf_observacao: c.observacao.as_deref().unwrap_or_default().into(),
            ..d
        },
        None => d,
    };
    let itens = n
        .itens
        .iter()
        .map(|i| {
            let lote = i.lote_codigo.as_deref().map_or_else(String::new, |c| {
                i.validade
                    .map_or_else(|| c.to_owned(), |v| format!("{c} · {}", data(v)))
            });
            let subtotal = (i.quantidade * i.valor_unitario)
                .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
            LinhaItemNota {
                produto: i.produto_descricao.as_str().into(),
                quantidade: decimal_para_texto(
                    i.quantidade,
                    i.quantidade.normalize().scale().min(4),
                )
                .into(),
                valor_unitario: moeda(i.valor_unitario).into(),
                subtotal: moeda(subtotal).into(),
                lote: lote.into(),
                series: i.series.join(", ").into(),
            }
        })
        .collect();
    (d, itens)
}

fn mostrar_detalhe(j: &AppWindow, n: &NotaSaida) {
    let g = j.global::<NotasUi>();
    let (d, itens) = detalhe_da_nota(n);
    g.set_detalhe(d);
    g.set_detalhe_itens(modelo(itens));
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    let filtro = s.com(|s, j, ()| filtrar(s, j));
    g.on_filtrar(move || filtro(()));
    let mais = s.com(|s, _, ()| {
        let filtro = s.estado.borrow().notas.filtro.clone();
        if filtro.antes_de_id.is_some() {
            buscar(s, filtro);
        }
    });
    g.on_carregar_mais(move || mais(()));
    let abrir = s.com(|s, j, ()| abrir_detalhe(s, j));
    g.on_abrir_detalhe(move || abrir(()));
    let estorno = s.com(|s, j, ()| estornar(s, j));
    g.on_estornar(move || estorno(()));
    editor::conectar(s, j);
}

/// Permissoes e lista da filial ativa; volta do editor para a lista.
pub(crate) fn carregar(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    let (filial, p) = {
        let e = s.estado.borrow();
        let Some(sessao) = &e.sessao else { return };
        (sessao.filial_ativa, sessao.permissoes())
    };
    let com_filial = filial.is_some();
    g.set_sem_filial(!com_filial);
    g.set_pode_entrada(com_filial && p.contains(&Permissao::EstoqueEntrada));
    g.set_pode_saida(com_filial && p.contains(&Permissao::EstoqueSaida));
    g.set_pode_estornar(com_filial && p.contains(&Permissao::EstoqueAjustar));
    // Recarregar fecha o editor; com itens, sair da tela ou trocar de filial ja pediu confirmacao.
    g.set_editando(false);
    if com_filial {
        filtrar(s, j);
    } else {
        s.estado.borrow_mut().notas.seq += 1;
        g.set_linhas(modelo(Vec::new()));
        g.set_selecionada(-1);
        g.set_tem_mais(false);
    }
}

/// Aplica os filtros da tela e recomeca da nota mais recente.
pub(crate) fn filtrar(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    j.global::<ErroCampo>().set_campo(SharedString::new());
    let dia = |campo: &str, texto: SharedString| match texto.trim() {
        "" => Ok(None),
        t => data_de_texto(t).map(Some).ok_or_else(|| {
            erro_campo(j, campo, "DATA_INVALIDA");
        }),
    };
    let Ok(de) = dia("de", g.get_de()) else {
        return;
    };
    let Ok(ate) = dia("ate", g.get_ate()) else {
        return;
    };
    if de.zip(ate).is_some_and(|(de, ate)| de > ate) {
        return erro_campo(j, "ate", "PERIODO_INVALIDO");
    }
    let tipo = match g.get_tipo() {
        1 => Some(TipoNota::Entrada),
        2 => Some(TipoNota::Saida),
        _ => None,
    };
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_tem_mais(false);
    buscar(
        s,
        FiltroNotas {
            tipo,
            de,
            ate,
            ..FiltroNotas::default()
        },
    );
}

/// Busca uma pagina e acrescenta as linhas; respostas de consultas superadas sao descartadas.
fn buscar(s: &Shell, filtro: FiltroNotas) {
    let (cliente, seq) = {
        let mut e = s.estado.borrow_mut();
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.notas.seq += 1;
        e.notas.filtro = filtro.clone();
        (cliente, e.notas.seq)
    };
    s.carregar(
        async move { cliente.notas(&filtro).await },
        move |s, j, pagina| {
            let mut e = s.estado.borrow_mut();
            if e.notas.seq != seq {
                return;
            }
            e.notas.filtro.antes_de_id = pagina.proximo;
            let g = j.global::<NotasUi>();
            g.set_tem_mais(pagina.proximo.is_some());
            let novas = pagina.itens.iter().map(linha_da_nota);
            let atual = g.get_linhas();
            match atual.as_any().downcast_ref::<VecModel<LinhaNota>>() {
                Some(v) => v.extend(novas),
                None => g.set_linhas(modelo(atual.iter().chain(novas).collect())),
            }
        },
    );
}

/// Abre o detalhe da nota selecionada: cabecalho da lista na hora, itens quando chegarem.
fn abrir_detalhe(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    let Some(linha) = usize::try_from(g.get_selecionada())
        .ok()
        .and_then(|i| g.get_linhas().row_data(i))
    else {
        return;
    };
    let Ok(id) = Uuid::parse_str(&linha.id) else {
        return;
    };
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    // `id` vazio: o botao Estornar so aparece com a nota carregada.
    g.set_detalhe(DetalheNota {
        entrada: linha.entrada,
        numero: linha.numero,
        parceiro: linha.parceiro,
        emissao: linha.emissao,
        total: linha.total,
        estornada: linha.estornada,
        ..DetalheNota::default()
    });
    g.set_detalhe_itens(modelo(Vec::new()));
    g.set_detalhe_carregando(true);
    g.set_detalhe_aba(0);
    g.set_detalhe_aberto(true);
    // Anexos: ver com `produto.ver`; enviar e remover com a permissao do tipo da nota, na filial
    // ativa (a da nota).
    let (ver, escrever) = s
        .estado
        .borrow()
        .sessao
        .as_ref()
        .map_or((false, false), |x| {
            let p = x.permissoes();
            let escrita = if linha.entrada {
                Permissao::EstoqueEntrada
            } else {
                Permissao::EstoqueSaida
            };
            (p.contains(&Permissao::ProdutoVer), p.contains(&escrita))
        });
    documentos::abrir(s, j, TipoEntidadeDocumento::Nota, id, ver, escrever);
    let seq = {
        let mut e = s.estado.borrow_mut();
        e.notas.seq_detalhe += 1;
        e.notas.detalhe = Some(id);
        e.notas.seq_detalhe
    };
    s.carregar(
        // Erro volta como valor: o dialogo precisa sair do estado "carregando".
        async move { Ok(cliente.nota(id).await) },
        move |s, j, r| {
            let g = j.global::<NotasUi>();
            if s.estado.borrow().notas.seq_detalhe != seq || !g.get_detalhe_aberto() {
                return;
            }
            g.set_detalhe_carregando(false);
            match r {
                Ok(n) => mostrar_detalhe(j, &n),
                Err(erro) => {
                    g.set_detalhe_aberto(false);
                    s.aviso_de_erro(j, &erro);
                }
            }
        },
    );
}

fn estornar(s: &Shell, j: &AppWindow) {
    let g = j.global::<NotasUi>();
    let justificativa = g.get_justificativa().trim().to_owned();
    if justificativa.is_empty() {
        return erro_campo(j, "justificativa", "OBRIGATORIO");
    }
    let (Some(cliente), Some(id)) = ({
        let e = s.estado.borrow();
        (e.cliente_sessao(), e.notas.detalhe)
    }) else {
        return;
    };
    s.enviar(
        &["justificativa"],
        async move {
            cliente
                .estornar_nota(id, &EstornoEntrada { justificativa })
                .await
        },
        |s, j, nota| {
            j.global::<NotasUi>().set_estorno_aberto(false);
            mostrar_detalhe(j, &nota);
            j.set_aviso("NOTA_ESTORNADA".into());
            filtrar(s, j);
        },
    );
}

/// Esquece dados e filtros e fecha editor e dialogos (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<NotasUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_tem_mais(false);
    g.set_tipo(0);
    g.set_de(SharedString::new());
    g.set_ate(SharedString::new());
    g.set_editando(false);
    g.set_detalhe_aberto(false);
    g.set_detalhe_carregando(false);
    g.set_detalhe_itens(modelo(Vec::new()));
    g.set_estorno_aberto(false);
    g.set_justificativa(SharedString::new());
}

#[cfg(test)]
mod testes {
    use super::*;
    use chrono::Utc;
    use dominio::estoque::ItemNotaSaida;
    use rust_decimal_macros::dec;

    #[test]
    fn chave_em_blocos_de_4() {
        let c = "35200714200166000187550010000000071000000077";
        let f = "3520 0714 2001 6600 0187 5500 1000 0000 0710 0000 0077";
        assert_eq!(formatar_chave(c), f);
        assert_eq!(formatar_chave(f), f);
        // Invalida: fica como veio (o envio aponta o erro).
        assert_eq!(formatar_chave("123 4"), "123 4");
    }

    #[test]
    fn detalhe_formata_itens() {
        let n = NotaSaida {
            id: Uuid::parse_str("1a2b3c4d-0000-0000-0000-000000000000").unwrap(),
            tipo: TipoNota::Saida,
            numero: "7".into(),
            serie: "2".into(),
            chave: None,
            emissao: NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
            parceiro_id: Uuid::nil(),
            parceiro_nome: "Cliente B".into(),
            filial_id: Uuid::nil(),
            total: dec!(1234.5),
            estornada: true,
            criado_em: Utc::now(),
            conferencia: None,
            itens: vec![ItemNotaSaida {
                produto_id: Uuid::nil(),
                produto_descricao: "Farinha".into(),
                quantidade: dec!(2.5000),
                valor_unitario: dec!(3.333333),
                custo_unitario: dec!(1),
                lote_codigo: Some("A".into()),
                validade: NaiveDate::from_ymd_opt(2027, 3, 1),
                series: Vec::new(),
            }],
        };
        let (d, itens) = detalhe_da_nota(&n);
        assert_eq!(
            (d.id.as_str(), d.numero.as_str(), d.chave.as_str()),
            ("1a2b3c4d", "7 / 2", "")
        );
        assert_eq!((d.total.as_str(), d.estornada), ("R$ 1.234,50", true));
        assert_eq!(itens[0].quantidade, "2,5");
        assert_eq!(itens[0].subtotal, "R$ 8,33");
        assert_eq!(itens[0].lote, "A · 01/03/2027");
        assert!(!d.com_conferencia);
    }

    #[test]
    fn detalhe_mostra_a_conferencia() {
        let n = NotaSaida {
            id: Uuid::nil(),
            tipo: TipoNota::Entrada,
            numero: "1".into(),
            serie: "1".into(),
            chave: None,
            emissao: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            parceiro_id: Uuid::nil(),
            parceiro_nome: "Fornecedor".into(),
            filial_id: Uuid::nil(),
            total: dec!(0),
            estornada: false,
            criado_em: Utc::now(),
            conferencia: Some(dominio::fornecedores::ConferenciaSaida {
                data_prevista: NaiveDate::from_ymd_opt(2026, 12, 6).unwrap(),
                data_recebida: NaiveDate::from_ymd_opt(2026, 12, 8).unwrap(),
                quantidade_conforme: true,
                sem_avaria: false,
                no_prazo: false,
                nota: dec!(33.33),
                observacao: Some("Caixa amassada".into()),
            }),
            itens: Vec::new(),
        };
        let (d, _) = detalhe_da_nota(&n);
        assert!(d.com_conferencia);
        assert_eq!(
            (d.conf_prevista.as_str(), d.conf_recebida.as_str()),
            ("06/12/2026", "08/12/2026")
        );
        assert!(d.conf_conforme && !d.conf_sem_avaria && !d.conf_no_prazo);
        assert_eq!(
            (d.conf_nota.as_str(), d.conf_observacao.as_str()),
            ("33,33", "Caixa amassada")
        );
    }
}
