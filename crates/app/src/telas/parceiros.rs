//! Tela Parceiros: lista com busca, papel, situacao e classe (`GET /parceiros` e o ranking de
//! qualidade), cadastro (`POST`) e detalhe em pagina: Dados (`PUT /parceiros/{id}`, preservando
//! endereco e contatos), Situacao (`POST .../situacao`), Produtos (`GET`/`PUT .../produtos`) e
//! Qualidade (nota, historico de 12 meses e avaliacoes; `POST .../avaliacoes`) e Documentos
//! (painel compartilhado de `documentos`).
use super::{
    busca_com_pausa, documentos,
    estoque::data_hora,
    formatar_documento, itens,
    produtos::sigla,
    shell::{Shell, erro_campo, modelo},
};
use crate::formato::decimal_para_texto;
use crate::{
    AppWindow, BarraMes, ErroCampo, ItensUi, LinhaAvaliacao, LinhaParceiro, LinhaProdutoFornecido,
    ParceirosUi, ResumoQualidade,
};
use dominio::{
    documentos::{Cnpj, Cpf},
    fornecedores::{
        AvaliacaoEntrada, AvaliacaoSaida, Classe, MesQualidade, QualidadeFornecedor,
        SituacaoEntrada, SituacaoFornecedor, TipoEntidadeDocumento, exige_motivo, transicao,
    },
    permissoes::Permissao,
    produtos::{FiltroParceiros, ParceiroEntrada, ParceiroSaida, ProdutoSaida},
};
use rust_decimal::{Decimal, prelude::ToPrimitive};
use serde_json::json;
use slint::{ComponentHandle, SharedString};
use std::{
    collections::{HashMap, HashSet},
    hash::BuildHasher,
};
use uuid::Uuid;

/// Ordem de `ParceirosUi.opcoes-papel` (None = todos).
const PAPEIS: [Option<&str>; 3] = [None, Some("fornecedor"), Some("cliente")];

/// Indices de `ParceirosUi.situacao` (e de `opcoes-situacao`, depois de "Todas").
const SITUACOES: [SituacaoFornecedor; 4] = [
    SituacaoFornecedor::EmHomologacao,
    SituacaoFornecedor::Ativo,
    SituacaoFornecedor::Bloqueado,
    SituacaoFornecedor::Inativo,
];

/// Ordem dos botoes de transicao: a acao de perigo (bloquear) por ultimo.
const ORDEM_TRANSICOES: [SituacaoFornecedor; 4] = [
    SituacaoFornecedor::EmHomologacao,
    SituacaoFornecedor::Ativo,
    SituacaoFornecedor::Inativo,
    SituacaoFornecedor::Bloqueado,
];

/// Teto do motivo de bloqueio/desbloqueio (o mesmo da API), em caracteres.
const MAX_MOTIVO: usize = 500;

/// Teto do comentario da avaliacao (o mesmo da API), em caracteres.
const MAX_COMENTARIO: usize = 1000;

/// Lista carregada e numero de sequencia (so a resposta mais recente e aceita); detalhe aberto.
#[derive(Default)]
pub(crate) struct Consulta {
    seq: u64,
    parceiros: Vec<ParceiroSaida>,
    /// Parceiro do detalhe, como esta salvo.
    detalhe: Option<ParceiroSaida>,
    /// Produtos fornecidos em edicao e os ids salvos.
    produtos: Vec<ProdutoSaida>,
    produtos_salvos: Vec<Uuid>,
    /// `produtos_salvos` veio da API: antes disso (ou se a carga falhou) salvar apagaria os
    /// vinculos existentes.
    produtos_carregados: bool,
    /// Muda a cada detalhe aberto: respostas de um detalhe anterior sao descartadas.
    geracao: u64,
}

fn indice_situacao(s: Option<SituacaoFornecedor>) -> i32 {
    s.and_then(|s| SITUACOES.iter().position(|x| *x == s))
        .and_then(|i| i32::try_from(i).ok())
        .unwrap_or(-1)
}

fn situacao_do_indice(i: i32) -> Option<SituacaoFornecedor> {
    usize::try_from(i)
        .ok()
        .and_then(|i| SITUACOES.get(i))
        .copied()
}

fn texto_classe(c: Option<Classe>) -> &'static str {
    match c {
        Some(Classe::A) => "A",
        Some(Classe::B) => "B",
        Some(Classe::C) => "C",
        None => "",
    }
}

fn nota(d: Option<Decimal>) -> SharedString {
    d.map(|d| decimal_para_texto(d, 2))
        .unwrap_or_default()
        .into()
}

#[must_use]
pub fn resumo_da_qualidade(q: &QualidadeFornecedor) -> ResumoQualidade {
    ResumoQualidade {
        carregada: true,
        nota: nota(q.nota),
        classe: texto_classe(q.classe).into(),
        automatica: nota(q.nota_automatica),
        manual: nota(q.nota_manual),
        conferencias: i32::try_from(q.conferencias).unwrap_or(i32::MAX),
        avaliacoes: i32::try_from(q.avaliacoes).unwrap_or(i32::MAX),
        sugerir_bloqueio: q.sugerir_bloqueio,
    }
}

/// Barras do historico (do mais antigo ao atual): altura = nota / 100; mes sem nota vira
/// barra vazia; o ano aparece na primeira barra e em janeiro.
#[must_use]
pub fn barras_do_historico(meses: &[MesQualidade]) -> Vec<BarraMes> {
    meses
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let (ano, mes) = m.mes.split_once('-').unwrap_or_default();
            let mes: i32 = mes.parse().unwrap_or_default();
            BarraMes {
                mes,
                ano: if i == 0 || mes == 1 { ano } else { "" }.into(),
                valor: nota(m.nota),
                altura: m
                    .nota
                    .and_then(|n| (n / Decimal::from(100)).to_f32())
                    .unwrap_or_default()
                    .clamp(0.0, 1.0),
                classe: texto_classe(m.classe).into(),
                vazia: m.nota.is_none(),
                atual: i + 1 == meses.len(),
            }
        })
        .collect()
}

fn linha_da_avaliacao(a: &AvaliacaoSaida) -> LinhaAvaliacao {
    LinhaAvaliacao {
        quando: data_hora(a.criado_em).into(),
        avaliador: a.avaliado_por_email.as_str().into(),
        preco: a.preco.into(),
        atendimento: a.atendimento.into(),
        documentacao: a.documentacao.into(),
        nota: decimal_para_texto(a.nota, 2).into(),
        comentario: a.comentario.as_deref().unwrap_or_default().into(),
    }
}

#[must_use]
pub fn linha_do_parceiro(p: &ParceiroSaida, classe: Option<Classe>) -> LinhaParceiro {
    LinhaParceiro {
        id: p.id.to_string().into(),
        nome: p.nome.as_str().into(),
        documento: formatar_documento(&p.documento).into(),
        fornecedor: p.fornecedor,
        cliente: p.cliente,
        ativo: p.ativo,
        situacao: indice_situacao(p.situacao),
        classe: texto_classe(classe).into(),
    }
}

/// Situacoes para as quais o usuario pode levar o fornecedor (tabela de `dominio`, permissoes
/// globais), na ordem dos botoes.
#[must_use]
pub fn transicoes<H: BuildHasher>(
    atual: SituacaoFornecedor,
    permissoes: &HashSet<Permissao, H>,
) -> Vec<SituacaoFornecedor> {
    ORDEM_TRANSICOES
        .into_iter()
        .filter(|alvo| transicao(atual, *alvo).is_some_and(|p| permissoes.contains(&p)))
        .collect()
}

/// CPF (11 digitos) ou CNPJ (14) valido, so digitos; `None` = invalido.
fn documento(s: &str) -> Option<String> {
    Cpf::parse(s)
        .map(|c| c.digitos().to_owned())
        .or_else(|_| Cnpj::parse(s).map(|c| c.digitos().to_owned()))
        .ok()
}

/// Prazo em dias: vazio = sem prazo; `Err` fora de 0-365.
fn prazo(t: &str) -> Result<Option<i32>, ()> {
    match t.trim() {
        "" => Ok(None),
        t => t
            .parse()
            .ok()
            .filter(|d| (0..=365).contains(d))
            .map(Some)
            .ok_or(()),
    }
}

fn texto_prazo(p: Option<i32>) -> SharedString {
    p.map(|d| d.to_string()).unwrap_or_default().into()
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ParceirosUi>();
    let (agora, pausada) = busca_com_pausa(s, &[crate::Tela::Parceiros], carregar);
    g.on_buscar(agora);
    g.on_busca_editada(pausada);
    let salvar = s.com(|s, j, ()| salvar(s, j));
    g.on_salvar(move || salvar(()));
    g.on_formatar_documento(|t| formatar_documento(&t).into());
    g.on_abrir_detalhe(s.com(abrir_detalhe));
    let fechar = s.com(|s, j, ()| {
        if !itens::confirmar_descarte(s, j, itens::Pendente::Fechar) {
            itens::fechar(j);
        }
    });
    g.on_fechar_detalhe(move || fechar(()));
    g.on_pedir_situacao(s.com(pedir_situacao));
    let confirmar = s.com(|s, j, ()| confirmar_situacao(s, j));
    g.on_confirmar_situacao(move || confirmar(()));
    let adicionar = s.com(|s, j, ()| adicionar_produto(s, j));
    g.on_adicionar_produto(move || adicionar(()));
    g.on_remover_produto(s.com(|s, j, i: i32| {
        let mut e = s.estado.borrow_mut();
        if let Ok(i) = usize::try_from(i)
            && e.parceiros.produtos_carregados
            && i < e.parceiros.produtos.len()
        {
            e.parceiros.produtos.remove(i);
        }
        mostrar_produtos(j, &e.parceiros);
    }));
    let salvar_produtos = s.com(|s, _, ()| salvar_produtos(s));
    g.on_salvar_produtos(move || salvar_produtos(()));
    let avaliar = s.com(|s, j, ()| avaliar(s, j));
    g.on_avaliar(move || avaliar(()));
}

pub(crate) fn carregar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ParceirosUi>();
    let (cliente, seq) = {
        let mut e = s.estado.borrow_mut();
        let Some(sessao) = &e.sessao else { return };
        let editar = sessao
            .permissoes_globais()
            .contains(&Permissao::FornecedorEditar);
        g.set_pode_editar(editar);
        // A busca de produto da aba Produtos exige `produto.ver`.
        g.set_pode_vincular(editar && sessao.permissoes().contains(&Permissao::ProdutoVer));
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.parceiros.seq += 1;
        (cliente, e.parceiros.seq)
    };
    let busca = g.get_busca().trim().to_owned();
    let filtro = FiltroParceiros {
        busca: (!busca.is_empty()).then_some(busca),
        papel: usize::try_from(g.get_papel())
            .ok()
            .and_then(|i| PAPEIS.get(i).copied().flatten())
            .map(str::to_owned),
        // 0 = todas; depois a ordem de `SITUACOES`.
        situacao: situacao_do_indice(g.get_filtro_situacao() - 1),
    };
    s.carregar(
        async move {
            let (parceiros, ranking) =
                tokio::join!(cliente.parceiros(&filtro), cliente.ranking_qualidade());
            // Sem ranking a lista sai igual, com a classe "—".
            Ok((parceiros?, ranking.unwrap_or_default()))
        },
        move |s, j, (parceiros, ranking)| {
            let mut e = s.estado.borrow_mut();
            if e.parceiros.seq != seq {
                return;
            }
            let classes: HashMap<Uuid, Option<Classe>> = ranking
                .into_iter()
                .map(|q| (q.parceiro_id, q.classe))
                .collect();
            let g = j.global::<ParceirosUi>();
            g.set_linhas(modelo(
                parceiros
                    .iter()
                    .map(|p| linha_do_parceiro(p, classes.get(&p.id).copied().flatten()))
                    .collect(),
            ));
            g.set_selecionada(-1);
            e.parceiros.parceiros = parceiros;
        },
    );
}

/// Cabecalho e situacao do detalhe (o que esta salvo) e as transicoes permitidas.
fn mostrar_situacao(s: &Shell, j: &AppWindow, p: &ParceiroSaida) {
    let g = j.global::<ParceirosUi>();
    let permissoes = s
        .estado
        .borrow()
        .sessao
        .as_ref()
        .map(super::super::estado::sessao::Sessao::permissoes_globais)
        .unwrap_or_default();
    g.set_titulo(p.nome.as_str().into());
    g.set_subtitulo(formatar_documento(&p.documento).into());
    g.set_situacao(indice_situacao(p.situacao));
    g.set_motivo_bloqueio(p.motivo_bloqueio.as_deref().unwrap_or_default().into());
    let alvos = p
        .situacao
        .map(|atual| transicoes(atual, &permissoes))
        .unwrap_or_default();
    g.set_transicoes(modelo(
        alvos
            .into_iter()
            .map(|a| indice_situacao(Some(a)))
            .collect(),
    ));
}

/// Campos da aba Dados com o que esta salvo.
fn mostrar_dados(j: &AppWindow, p: &ParceiroSaida) {
    let g = j.global::<ParceirosUi>();
    g.set_id(p.id.to_string().into());
    g.set_nome(p.nome.as_str().into());
    g.set_documento(formatar_documento(&p.documento).into());
    g.set_fornecedor(p.fornecedor);
    g.set_cliente(p.cliente);
    g.set_ativo(p.ativo);
    g.set_prazo_entrega(texto_prazo(p.prazo_entrega_dias));
    g.set_prazo_pagamento(texto_prazo(p.prazo_pagamento_dias));
}

fn mostrar_produtos(j: &AppWindow, c: &Consulta) {
    let g = j.global::<ParceirosUi>();
    g.set_produtos(modelo(
        c.produtos
            .iter()
            .map(|p| LinhaProdutoFornecido {
                codigo: p.codigo.as_str().into(),
                descricao: p.descricao.as_str().into(),
                sigla: sigla(p.unidade).into(),
            })
            .collect(),
    ));
    g.set_produtos_carregados(c.produtos_carregados);
    g.set_produtos_alterados(pode_salvar_produtos(c));
}

fn ids_ordenados(produtos: &[ProdutoSaida]) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = produtos.iter().map(|p| p.id).collect();
    ids.sort_unstable();
    ids
}

fn produtos_alterados(c: &Consulta) -> bool {
    ids_ordenados(&c.produtos) != c.produtos_salvos
}

fn pode_salvar_produtos(c: &Consulta) -> bool {
    c.produtos_carregados && produtos_alterados(c)
}

/// Abre o detalhe da linha `i` e, se fornecedor, carrega os produtos e a busca de produto.
fn abrir_detalhe(s: &Shell, j: &AppWindow, linha: i32) {
    let Some(p) = usize::try_from(linha)
        .ok()
        .and_then(|i| s.estado.borrow().parceiros.parceiros.get(i).cloned())
    else {
        return;
    };
    let g = j.global::<ParceirosUi>();
    j.set_aviso(SharedString::new());
    j.global::<ErroCampo>().set_campo(SharedString::new());
    mostrar_dados(j, &p);
    mostrar_situacao(s, j, &p);
    g.set_aba(0);
    g.set_situacao_aberta(false);
    g.set_detalhe_aberto(true);
    {
        let mut estado = s.estado.borrow_mut();
        let consulta = &mut estado.parceiros;
        consulta.geracao += 1;
        consulta.produtos.clear();
        consulta.produtos_salvos.clear();
        consulta.produtos_carregados = false;
        mostrar_produtos(j, consulta);
        consulta.detalhe = Some(p.clone());
    }
    g.set_qualidade(ResumoQualidade::default());
    g.set_historico(modelo(Vec::new()));
    g.set_avaliacoes(modelo(Vec::new()));
    if p.fornecedor {
        carregar_produtos(s, j, p.id);
        carregar_qualidade(s, p.id);
    }
    abrir_documentos(s, j, &p);
}

/// Aba Documentos (so de fornecedor): ver com `fornecedor.ver`; enviar e remover com
/// `fornecedor.editar` global.
fn abrir_documentos(s: &Shell, j: &AppWindow, p: &ParceiroSaida) {
    let ver = p.fornecedor
        && s.estado
            .borrow()
            .sessao
            .as_ref()
            .is_some_and(|x| x.permissoes().contains(&Permissao::FornecedorVer));
    let editar = j.global::<ParceirosUi>().get_pode_editar();
    documentos::abrir(s, j, TipoEntidadeDocumento::Parceiro, p.id, ver, editar);
}

/// Nota, historico e avaliacoes da aba Qualidade.
fn carregar_qualidade(s: &Shell, id: Uuid) {
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    let geracao = s.estado.borrow().parceiros.geracao;
    s.carregar(
        async move {
            tokio::try_join!(
                cliente.qualidade(id),
                cliente.historico_qualidade(id),
                cliente.avaliacoes(id)
            )
        },
        move |s, j, (q, historico, avaliacoes)| {
            if s.estado.borrow().parceiros.geracao != geracao {
                return;
            }
            let g = j.global::<ParceirosUi>();
            g.set_qualidade(resumo_da_qualidade(&q));
            g.set_historico(modelo(barras_do_historico(&historico)));
            g.set_avaliacoes(modelo(avaliacoes.iter().map(linha_da_avaliacao).collect()));
        },
    );
}

/// Nota de 1 a 5 do seletor; `None` se nao escolhida.
fn nota_1_a_5(v: i32) -> Option<u8> {
    u8::try_from(v).ok().filter(|n| (1..=5).contains(n))
}

fn avaliar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ParceirosUi>();
    let (Some(cliente), Some(id)) = (
        s.estado.borrow().cliente_sessao(),
        s.estado.borrow().parceiros.detalhe.as_ref().map(|p| p.id),
    ) else {
        return;
    };
    let mut notas = [0u8; 3];
    for (n, (v, campo)) in notas.iter_mut().zip([
        (g.get_av_preco(), "preco"),
        (g.get_av_atendimento(), "atendimento"),
        (g.get_av_documentacao(), "documentacao"),
    ]) {
        let Some(v) = nota_1_a_5(v) else {
            return erro_campo(j, campo, "NOTA_1_A_5");
        };
        *n = v;
    }
    let comentario = g.get_av_comentario().trim().to_owned();
    if comentario.chars().count() > MAX_COMENTARIO {
        return erro_campo(j, "comentario", "TEXTO_LONGO");
    }
    let [preco, atendimento, documentacao] = notas;
    let pedido = AvaliacaoEntrada {
        preco,
        atendimento,
        documentacao,
        comentario: (!comentario.is_empty()).then_some(comentario),
    };
    let geracao = s.estado.borrow().parceiros.geracao;
    s.enviar(
        &["preco", "atendimento", "documentacao", "comentario"],
        async move { cliente.avaliar(id, &pedido).await },
        move |s, j, _| {
            j.global::<ParceirosUi>().set_avaliacao_aberta(false);
            j.set_aviso("SALVO".into());
            if s.estado.borrow().parceiros.geracao == geracao {
                carregar_qualidade(s, id);
            }
            // A classe da lista muda com a nota.
            carregar(s, j);
        },
    );
}

fn carregar_produtos(s: &Shell, j: &AppWindow, id: Uuid) {
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    let geracao = s.estado.borrow().parceiros.geracao;
    s.carregar(
        async move { cliente.produtos_do_fornecedor(id).await },
        move |s, j, produtos| {
            let mut e = s.estado.borrow_mut();
            let c = &mut e.parceiros;
            if c.geracao != geracao {
                return;
            }
            c.produtos_salvos = ids_ordenados(&produtos);
            c.produtos = produtos;
            c.produtos_carregados = true;
            mostrar_produtos(j, c);
        },
    );
    if j.global::<ParceirosUi>().get_pode_vincular() {
        itens::nova_busca(s, j);
    }
}

/// Dados da aba diferentes do que esta salvo.
fn dados_alterados(g: &ParceirosUi, p: &ParceiroSaida) -> bool {
    g.get_nome().trim() != p.nome
        || documento(&g.get_documento()).as_deref() != Some(p.documento.as_str())
        || (g.get_fornecedor(), g.get_cliente(), g.get_ativo())
            != (p.fornecedor, p.cliente, p.ativo)
        || texto_prazo(p.prazo_entrega_dias) != g.get_prazo_entrega().trim()
        || texto_prazo(p.prazo_pagamento_dias) != g.get_prazo_pagamento().trim()
}

/// Detalhe aberto com alteracao nao salva (Dados ou Produtos).
pub(crate) fn alterado(s: &Shell, j: &AppWindow) -> bool {
    let g = j.global::<ParceirosUi>();
    if j.get_tela_atual() != crate::Tela::Parceiros || !g.get_detalhe_aberto() {
        return false;
    }
    let e = s.estado.borrow();
    e.parceiros
        .detalhe
        .as_ref()
        .is_some_and(|p| dados_alterados(&g, p))
        || produtos_alterados(&e.parceiros)
}

/// Novo parceiro (dialogo) ou Dados do detalhe aberto.
fn salvar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ParceirosUi>();
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    let Some(doc) = documento(&g.get_documento()) else {
        return erro_campo(j, "documento", "DADOS_INVALIDOS");
    };
    let Ok(prazo_entrega_dias) = prazo(&g.get_prazo_entrega()) else {
        return erro_campo(j, "prazo_entrega_dias", "DADOS_INVALIDOS");
    };
    let Ok(prazo_pagamento_dias) = prazo(&g.get_prazo_pagamento()) else {
        return erro_campo(j, "prazo_pagamento_dias", "DADOS_INVALIDOS");
    };
    let id = g.get_id();
    let existente = s
        .estado
        .borrow()
        .parceiros
        .detalhe
        .clone()
        .filter(|p| p.id.to_string() == id.as_str());
    if !id.is_empty() && existente.is_none() {
        return j.set_aviso("NAO_ENCONTRADO".into());
    }
    let pedido = ParceiroEntrada {
        documento: doc,
        nome: g.get_nome().trim().to_owned(),
        fornecedor: g.get_fornecedor(),
        cliente: g.get_cliente(),
        endereco: existente
            .as_ref()
            .map_or_else(|| json!({}), |p| p.endereco.clone()),
        contatos: existente
            .as_ref()
            .map_or_else(|| json!({}), |p| p.contatos.clone()),
        ativo: g.get_ativo(),
        prazo_entrega_dias,
        prazo_pagamento_dias,
    };
    let era_fornecedor = existente.as_ref().is_some_and(|p| p.fornecedor);
    let geracao = s.estado.borrow().parceiros.geracao;
    s.enviar(
        &[
            "documento",
            "nome",
            "fornecedor",
            "prazo_entrega_dias",
            "prazo_pagamento_dias",
        ],
        async move {
            match existente {
                Some(atual) => cliente.atualizar_parceiro(atual.id, &pedido).await,
                None => cliente.criar_parceiro(&pedido).await,
            }
        },
        move |s, j, p| {
            let g = j.global::<ParceirosUi>();
            // Outro parceiro aberto no meio: o detalhe atual nao e o que foi salvo.
            let mesmo = s.estado.borrow().parceiros.geracao == geracao;
            if !g.get_detalhe_aberto() {
                g.set_dialogo_aberto(false);
            } else if mesmo {
                mostrar_dados(j, &p);
                mostrar_situacao(s, j, &p);
                s.estado.borrow_mut().parceiros.detalhe = Some(p.clone());
                // Virou fornecedor agora: as abas Situacao e Produtos aparecem.
                if p.fornecedor && !era_fornecedor {
                    carregar_produtos(s, j, p.id);
                    abrir_documentos(s, j, &p);
                }
            }
            j.set_aviso("SALVO".into());
            carregar(s, j);
        },
    );
}

/// Botao de transicao: abre a confirmacao (com motivo, se exigido).
fn pedir_situacao(s: &Shell, j: &AppWindow, alvo: i32) {
    let atual = s
        .estado
        .borrow()
        .parceiros
        .detalhe
        .as_ref()
        .and_then(|p| p.situacao);
    let (Some(atual), Some(para)) = (atual, situacao_do_indice(alvo)) else {
        return;
    };
    let g = j.global::<ParceirosUi>();
    j.global::<ErroCampo>().set_campo(SharedString::new());
    g.set_alvo(alvo);
    g.set_exige_motivo(exige_motivo(atual, para));
    g.set_motivo(SharedString::new());
    g.set_situacao_aberta(true);
}

fn confirmar_situacao(s: &Shell, j: &AppWindow) {
    let g = j.global::<ParceirosUi>();
    let (Some(cliente), Some(id), Some(situacao)) = (
        s.estado.borrow().cliente_sessao(),
        s.estado.borrow().parceiros.detalhe.as_ref().map(|p| p.id),
        situacao_do_indice(g.get_alvo()),
    ) else {
        return;
    };
    let geracao = s.estado.borrow().parceiros.geracao;
    let motivo = g.get_motivo().trim().to_owned();
    let motivo = if g.get_exige_motivo() {
        if motivo.is_empty() {
            return erro_campo(j, "motivo", "OBRIGATORIO");
        }
        if motivo.chars().count() > MAX_MOTIVO {
            return erro_campo(j, "motivo", "MOTIVO_LONGO");
        }
        Some(motivo)
    } else {
        None
    };
    s.enviar(
        &["motivo", "situacao"],
        async move {
            cliente
                .mudar_situacao(id, &SituacaoEntrada { situacao, motivo })
                .await
        },
        move |s, j, p| {
            if s.estado.borrow().parceiros.geracao == geracao {
                mostrar_situacao(s, j, &p);
                s.estado.borrow_mut().parceiros.detalhe = Some(p);
            }
            j.global::<ParceirosUi>().set_situacao_aberta(false);
            j.set_aviso("SALVO".into());
            carregar(s, j);
        },
    );
}

/// Acrescenta o produto do combo da busca (repetido e ignorado).
fn adicionar_produto(s: &Shell, j: &AppWindow) {
    let mut estado = s.estado.borrow_mut();
    let Some(produto) = usize::try_from(j.global::<ItensUi>().get_produto())
        .ok()
        .and_then(|i| estado.itens.resultados.get(i))
        .cloned()
    else {
        return;
    };
    let consulta = &mut estado.parceiros;
    if !consulta.produtos_carregados {
        return;
    }
    if !consulta.produtos.iter().any(|x| x.id == produto.id) {
        consulta.produtos.push(produto);
    }
    j.global::<ErroCampo>().set_campo(SharedString::new());
    mostrar_produtos(j, consulta);
}

fn salvar_produtos(s: &Shell) {
    let (cliente, id, ids) = {
        let e = s.estado.borrow();
        let (Some(cliente), Some(p), true) = (
            e.cliente_sessao(),
            &e.parceiros.detalhe,
            pode_salvar_produtos(&e.parceiros),
        ) else {
            return;
        };
        (cliente, p.id, ids_ordenados(&e.parceiros.produtos))
    };
    let geracao = s.estado.borrow().parceiros.geracao;
    let salvos = ids.clone();
    s.enviar(
        &["produtos"],
        async move { cliente.definir_produtos_do_fornecedor(id, &ids).await },
        move |s, j, ()| {
            let mut e = s.estado.borrow_mut();
            if e.parceiros.geracao != geracao {
                return;
            }
            e.parceiros.produtos_salvos = salvos;
            mostrar_produtos(j, &e.parceiros);
            j.set_aviso("SALVO".into());
        },
    );
}

/// Esquece dados e filtros e fecha o dialogo (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<ParceirosUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_busca(SharedString::new());
    g.set_papel(0);
    g.set_filtro_situacao(0);
    g.set_dialogo_aberto(false);
    g.set_detalhe_aberto(false);
    g.set_situacao_aberta(false);
    g.set_avaliacao_aberta(false);
    g.set_produtos(modelo(Vec::new()));
    g.set_qualidade(ResumoQualidade::default());
    g.set_historico(modelo(Vec::new()));
    g.set_avaliacoes(modelo(Vec::new()));
}

#[cfg(test)]
mod testes {
    use super::*;
    use uuid::Uuid;

    fn parceiro(documento: &str) -> ParceiroSaida {
        ParceiroSaida {
            id: Uuid::nil(),
            documento: documento.into(),
            tipo_documento: if documento.len() == 11 { "cpf" } else { "cnpj" }.into(),
            nome: "Ana".into(),
            fornecedor: false,
            cliente: true,
            endereco: json!({}),
            contatos: json!({}),
            ativo: true,
            prazo_entrega_dias: None,
            prazo_pagamento_dias: None,
            situacao: None,
            motivo_bloqueio: None,
        }
    }

    #[test]
    fn linha_do_parceiro_mascara_documento() {
        let l = linha_do_parceiro(&parceiro("52998224725"), None);
        assert_eq!(l.documento, "529.982.247-25");
        assert!(l.cliente && !l.fornecedor && l.ativo);
        assert_eq!(
            linha_do_parceiro(&parceiro("11444777000161"), None).documento,
            "11.444.777/0001-61"
        );
        // Dado inesperado da API: mostra como veio.
        assert_eq!(linha_do_parceiro(&parceiro("123"), None).documento, "123");
    }

    #[test]
    fn linha_com_situacao_e_classe() {
        let p = ParceiroSaida {
            fornecedor: true,
            situacao: Some(SituacaoFornecedor::Bloqueado),
            ..parceiro("11444777000161")
        };
        let l = linha_do_parceiro(&p, Some(Classe::B));
        assert_eq!((l.situacao, l.classe.as_str()), (2, "B"));
        let l = linha_do_parceiro(&parceiro("52998224725"), None);
        assert_eq!((l.situacao, l.classe.as_str()), (-1, ""));
    }

    #[test]
    fn botoes_por_situacao_e_permissao() {
        use SituacaoFornecedor::{Ativo, Bloqueado, EmHomologacao, Inativo};
        let estoquista = HashSet::from([Permissao::FornecedorVer, Permissao::ProdutoVer]);
        for s in SITUACOES {
            assert_eq!(transicoes(s, &estoquista), [], "{s:?}");
        }
        let editar = HashSet::from([Permissao::FornecedorVer, Permissao::FornecedorEditar]);
        assert_eq!(transicoes(EmHomologacao, &editar), [Ativo]);
        assert_eq!(transicoes(Ativo, &editar), [Inativo]);
        assert_eq!(transicoes(Inativo, &editar), [Ativo]);
        // Sair do bloqueio nunca so com editar.
        assert_eq!(transicoes(Bloqueado, &editar), []);
        let todas = HashSet::from([Permissao::FornecedorEditar, Permissao::FornecedorBloquear]);
        assert_eq!(transicoes(EmHomologacao, &todas), [Ativo, Bloqueado]);
        assert_eq!(transicoes(Ativo, &todas), [Inativo, Bloqueado]);
        assert_eq!(transicoes(Bloqueado, &todas), [Ativo, Inativo]);
        assert!(transicoes(Inativo, &todas).contains(&Ativo));
    }

    #[test]
    fn produtos_so_salvam_depois_de_carregados() {
        let produto = ProdutoSaida {
            id: Uuid::from_u128(1),
            codigo: "P-1".into(),
            ean: None,
            descricao: "Produto".into(),
            unidade: dominio::produtos::Unidade::Un,
            ncm: None,
            categoria: None,
            fornecedor_principal_id: None,
            rastreio: dominio::produtos::Rastreio::Nenhum,
            ativo: true,
            criado_em: chrono::Utc::now(),
        };
        // Carga falhou: a lista vazia nao e o conjunto salvo; salvar apagaria os vinculos.
        let mut c = Consulta {
            produtos: vec![produto],
            ..Consulta::default()
        };
        assert!(produtos_alterados(&c) && !pode_salvar_produtos(&c));
        c.produtos_carregados = true;
        assert!(pode_salvar_produtos(&c));
        c.produtos_salvos = ids_ordenados(&c.produtos);
        assert!(!pode_salvar_produtos(&c));
    }

    #[test]
    fn barras_do_historico_proporcionais_e_vazias() {
        use rust_decimal_macros::dec;
        let mes = |mes: &str, nota: Option<Decimal>, classe| MesQualidade {
            mes: mes.into(),
            nota,
            classe,
        };
        let b = barras_do_historico(&[
            mes("2025-12", None, None),
            mes("2026-01", Some(dec!(100)), Some(Classe::A)),
            mes("2026-02", Some(dec!(33.33)), Some(Classe::C)),
            mes("2026-03", Some(dec!(0)), Some(Classe::C)),
        ]);
        assert_eq!(b.len(), 4);
        // Mes sem nota: barra vazia, sem valor nem classe.
        assert!(b[0].vazia && b[0].valor.is_empty() && b[0].classe.is_empty());
        assert!(b[0].altura.abs() < f32::EPSILON);
        assert_eq!((b[0].mes, b[0].ano.as_str()), (12, "2025"));
        // Altura proporcional a nota.
        assert!((b[1].altura - 1.0).abs() < 1e-6);
        assert!((b[2].altura - 0.3333).abs() < 1e-4);
        assert!(!b[3].vazia && b[3].altura.abs() < f32::EPSILON);
        assert_eq!((b[2].valor.as_str(), b[2].classe.as_str()), ("33,33", "C"));
        // Ano so na primeira barra e em janeiro; a ultima e o mes atual.
        assert_eq!((b[1].mes, b[1].ano.as_str()), (1, "2026"));
        assert_eq!(b[2].ano, "");
        assert!(b[3].atual && !b[2].atual);
    }

    #[test]
    fn nota_do_seletor_de_1_a_5() {
        assert_eq!(nota_1_a_5(0), None);
        assert_eq!(nota_1_a_5(1), Some(1));
        assert_eq!(nota_1_a_5(5), Some(5));
        assert_eq!(nota_1_a_5(6), None);
        assert_eq!(nota_1_a_5(-1), None);
    }

    #[test]
    fn prazo_de_0_a_365_ou_vazio() {
        assert_eq!(prazo(" "), Ok(None));
        assert_eq!(prazo("0"), Ok(Some(0)));
        assert_eq!(prazo(" 365 "), Ok(Some(365)));
        assert_eq!(prazo("366"), Err(()));
        assert_eq!(prazo("-1"), Err(()));
        assert_eq!(prazo("5,5"), Err(()));
    }

    #[test]
    fn documento_aceita_cpf_ou_cnpj_validos() {
        assert_eq!(documento("529.982.247-25").as_deref(), Some("52998224725"));
        assert_eq!(
            documento("11.444.777/0001-61").as_deref(),
            Some("11444777000161")
        );
        assert_eq!(documento("529.982.247-26"), None);
        assert_eq!(documento("11444777000162"), None);
        assert_eq!(documento(""), None);
    }
}
