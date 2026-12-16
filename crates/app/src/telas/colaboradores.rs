//! Tela Colaboradores: lista (`GET /colaboradores`) com busca, situacao e lotacao; detalhe em
//! pagina para cadastrar (`POST`) e editar (`PUT`), mudar a situacao (`POST .../situacao`) e,
//! com `rh.dados_sensiveis` global, ver (`GET .../sensiveis`, auditado a cada vez) e alterar
//! (`PUT .../sensiveis`) os dados sensiveis; ferias (`GET`/`POST .../ferias`,
//! `POST /ferias/{id}/cancelar`) e, com `rh.dados_sensiveis` global, documentos.
//!
//! Os valores sensiveis so ficam em memoria enquanto o card esta aberto: trocar de
//! colaborador, de tela ou de filial e sair da sessao os apagam (`esquecer_sensiveis`).
//! Os documentos somem ao sair da aba ou do detalhe.
use super::{
    busca_com_pausa, documentos,
    estoque::data_hora,
    itens,
    notas::data,
    shell::{Shell, erro_campo, modelo},
};
use crate::cliente::ErroCliente;
use crate::estado::sessao::Sessao;
use crate::formato::{data_de_texto, decimal_para_campo, decimal_positivo_de_texto, moeda};
use crate::{AppWindow, ColaboradoresUi, ErroCampo, LinhaColaborador, LinhaFerias};
use chrono::{Local, NaiveDate};
use dominio::{
    cadastros::FilialSaida,
    documentos::Cpf,
    erros::CodigoErro,
    fornecedores::TipoEntidadeDocumento,
    permissoes::Permissao,
    rh::{
        CancelamentoEntrada, ColaboradorEntrada, ColaboradorSaida, Endereco, FeriasEntrada,
        FeriasSaida, FiltroColaboradores, SensiveisEntrada, SensiveisSaida, SituacaoColaborador,
        SituacaoColaboradorEntrada, TipoContrato, TipoFerias,
    },
};
use slint::{ComponentHandle, SharedString};
use uuid::Uuid;

/// Indices de `ColaboradoresUi.situacao` (e do filtro, depois de "Todas").
const SITUACOES: [SituacaoColaborador; 4] = [
    SituacaoColaborador::Ativo,
    SituacaoColaborador::Afastado,
    SituacaoColaborador::Ferias,
    SituacaoColaborador::Desligado,
];

/// Ordem de `ColaboradoresUi.opcoes-contrato`.
const CONTRATOS: [TipoContrato; 4] = [
    TipoContrato::Clt,
    TipoContrato::Pj,
    TipoContrato::Estagio,
    TipoContrato::Temporario,
];

/// Ordem de `ColaboradoresUi.opcoes-tipo-ferias`.
const TIPOS_FERIAS: [TipoFerias; 4] = [
    TipoFerias::Integral,
    TipoFerias::Fracionada,
    TipoFerias::Coletiva,
    TipoFerias::AbonoPecuniario,
];

/// Abas do detalhe (`ColaboradoresUi.aba`).
const ABA_SENSIVEIS: i32 = 2;
const ABA_FERIAS: i32 = 3;
const ABA_DOCUMENTOS: i32 = 4;

const CAMPOS_FERIAS: &[&str] = &["tipo", "inicio", "fim"];

/// Campos do editor cujo erro da API destaca o campo.
const CAMPOS: &[&str] = &[
    "nome",
    "cpf",
    "nascimento",
    "email",
    "telefone",
    "endereco.cep",
    "endereco.logradouro",
    "endereco.numero",
    "endereco.bairro",
    "endereco.cidade",
    "endereco.uf",
    "cargo",
    "setor",
    "admissao",
    "filial_id",
];

const CAMPOS_SITUACAO: &[&str] = &["situacao", "data_desligamento"];

const CAMPOS_SENSIVEIS: &[&str] = &["rg", "salario", "banco", "agencia", "conta", "pix"];

/// Lista carregada, detalhe aberto e opcoes dos combos.
#[derive(Default)]
pub(crate) struct Consulta {
    /// So a resposta mais recente da lista e aceita.
    seq: u64,
    colaboradores: Vec<ColaboradorSaida>,
    /// Colaborador do detalhe, como esta salvo (None = cadastro novo).
    detalhe: Option<ColaboradorSaida>,
    /// Campos como estavam ao abrir (ou salvar): diferenca = rascunho.
    salvo: Campos,
    /// Filiais da empresa (so para quem tem `rh.ver` ou `rh.editar` global).
    filiais: Vec<FilialSaida>,
    /// Filial de cada opcao do filtro, depois de "Todas".
    filtro_filiais: Vec<Uuid>,
    /// Lotacao de cada opcao do combo do editor.
    lotacoes: Vec<Option<Uuid>>,
    /// Lidos com "Mostrar"; apagados ao sair do colaborador.
    sensiveis: Option<SensiveisSaida>,
    /// Muda a cada `esquecer_sensiveis`: leitura que chega depois (troca de filial, aba,
    /// detalhe) e descartada.
    seq_sensiveis: u64,
    /// Muda a cada detalhe aberto: respostas de um detalhe anterior sao descartadas.
    geracao: u64,
}

/// Texto dos campos do editor (o que a UI mostra).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Campos {
    pub nome: String,
    pub cpf: String,
    pub nascimento: String,
    pub email: String,
    pub telefone: String,
    pub cep: String,
    pub logradouro: String,
    pub numero: String,
    pub complemento: String,
    pub bairro: String,
    pub cidade: String,
    pub uf: String,
    pub cargo: String,
    pub setor: String,
    /// Indice em `CONTRATOS`; -1 = nao escolhido.
    pub tipo_contrato: i32,
    pub admissao: String,
    /// Indice nas opcoes de lotacao; -1 = nao escolhida.
    pub lotacao: i32,
}

fn indice_situacao(s: SituacaoColaborador) -> i32 {
    SITUACOES
        .iter()
        .position(|x| *x == s)
        .and_then(|i| i32::try_from(i).ok())
        .unwrap_or(0)
}

fn indice<T>(v: &[T], f: impl Fn(&T) -> bool) -> i32 {
    v.iter()
        .position(f)
        .and_then(|i| i32::try_from(i).ok())
        .unwrap_or(-1)
}

fn opcional(t: &str) -> Option<String> {
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// Sem cargo, tipo de contrato ou admissao: colaborador minimo, criado com o usuario.
#[must_use]
pub fn incompleto(c: &ColaboradorSaida) -> bool {
    c.cargo.is_none() || c.tipo_contrato.is_none() || c.admissao.is_none()
}

#[must_use]
pub fn linha_do_colaborador(c: &ColaboradorSaida) -> LinhaColaborador {
    LinhaColaborador {
        id: c.id.to_string().into(),
        nome: c.nome.as_str().into(),
        cpf: c.cpf_mascarado.as_str().into(),
        cargo: c.cargo.as_deref().unwrap_or_default().into(),
        lotacao: c.filial_nome.as_deref().unwrap_or_default().into(),
        situacao: indice_situacao(c.situacao),
        incompleto: incompleto(c),
    }
}

/// Filiais (id, nome) em que `p` vale por atribuicao de filial, por nome, sem repetir.
fn filiais_com(s: &Sessao, p: Permissao) -> Vec<(Uuid, String)> {
    let mut v: Vec<(Uuid, String)> =
        s.eu.atribuicoes
            .iter()
            .filter(|a| a.permissoes.contains(&p))
            .filter_map(|a| Some((a.filial_id?, a.filial_nome.clone()?)))
            .collect();
    v.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    v.dedup_by_key(|f| f.0);
    v
}

/// `rh.editar` alcanca a lotacao (global alcanca todas, inclusive sem lotacao). Mesma regra
/// da API.
#[must_use]
pub fn pode_editar_em(s: &Sessao, lotacao: Option<Uuid>) -> bool {
    s.permissoes_globais().contains(&Permissao::RhEditar)
        || lotacao.is_some_and(|f| {
            filiais_com(s, Permissao::RhEditar)
                .iter()
                .any(|(id, _)| *id == f)
        })
}

/// Opcoes de lotacao do editor: com `rh.editar` global, sem lotacao (nome vazio) e as
/// filiais ativas; senao so as filiais com `rh.editar`. A `atual` entra se faltar (so leitura).
#[must_use]
pub fn opcoes_lotacao(
    s: &Sessao,
    filiais: &[FilialSaida],
    atual: Option<(Option<Uuid>, String)>,
) -> Vec<(Option<Uuid>, String)> {
    let mut v: Vec<(Option<Uuid>, String)> =
        if s.permissoes_globais().contains(&Permissao::RhEditar) {
            std::iter::once((None, String::new()))
                .chain(
                    filiais
                        .iter()
                        .filter(|f| f.ativa)
                        .map(|f| (Some(f.id), f.nome.clone())),
                )
                .collect()
        } else {
            filiais_com(s, Permissao::RhEditar)
                .into_iter()
                .map(|(id, n)| (Some(id), n))
                .collect()
        };
    if let Some(a) = atual
        && !v.iter().any(|(id, _)| *id == a.0)
    {
        v.insert(0, a);
    }
    v
}

/// Situacoes para as quais o colaborador pode ir: desligado so volta a ativo (readmissao);
/// ferias e derivada (gravada `ativo`).
#[must_use]
pub fn transicoes(atual: SituacaoColaborador) -> Vec<SituacaoColaborador> {
    use SituacaoColaborador::{Afastado, Ativo, Desligado, Ferias};
    match atual {
        Ativo | Ferias => vec![Afastado, Desligado],
        Afastado => vec![Ativo, Desligado],
        Desligado => vec![Ativo],
    }
}

/// Campos do editor com o que esta salvo; `lotacoes` = opcoes do combo.
#[must_use]
pub fn campos_do_colaborador(c: &ColaboradorSaida, lotacoes: &[Option<Uuid>]) -> Campos {
    let e = c.endereco.as_ref();
    let texto = |f: fn(&Endereco) -> &str| e.map(f).unwrap_or_default().to_owned();
    Campos {
        nome: c.nome.clone(),
        cpf: c.cpf_mascarado.clone(),
        nascimento: c.nascimento.map(data).unwrap_or_default(),
        email: c.email.clone().unwrap_or_default(),
        telefone: c.telefone.clone().unwrap_or_default(),
        cep: e
            .map(|e| match (e.cep.get(..5), e.cep.get(5..)) {
                (Some(a), Some(b)) if e.cep.len() == 8 => format!("{a}-{b}"),
                _ => e.cep.clone(),
            })
            .unwrap_or_default(),
        logradouro: texto(|e| &e.logradouro),
        numero: texto(|e| &e.numero),
        complemento: texto(|e| e.complemento.as_deref().unwrap_or_default()),
        bairro: texto(|e| &e.bairro),
        cidade: texto(|e| &e.cidade),
        uf: texto(|e| &e.uf),
        cargo: c.cargo.clone().unwrap_or_default(),
        setor: c.setor.clone().unwrap_or_default(),
        tipo_contrato: c
            .tipo_contrato
            .map_or(-1, |t| indice(&CONTRATOS, |x| *x == t)),
        admissao: c.admissao.map(data).unwrap_or_default(),
        lotacao: indice(lotacoes, |l| *l == c.filial_id),
    }
}

/// Erro de validacao local: `(campo, chave da mensagem)`.
type ErroLocal = (&'static str, &'static str);

fn data_opcional(t: &str, campo: &'static str) -> Result<Option<NaiveDate>, ErroLocal> {
    match t.trim() {
        "" => Ok(None),
        t => data_de_texto(t).map(Some).ok_or((campo, "DATA_INVALIDA")),
    }
}

/// Endereco: tudo vazio = sem endereco; CEP so digitos e UF maiuscula.
fn endereco(c: &Campos) -> Option<Endereco> {
    let textos = [
        &c.cep,
        &c.logradouro,
        &c.numero,
        &c.complemento,
        &c.bairro,
        &c.cidade,
        &c.uf,
    ];
    if textos.iter().all(|t| t.trim().is_empty()) {
        return None;
    }
    Some(Endereco {
        logradouro: c.logradouro.trim().to_owned(),
        numero: c.numero.trim().to_owned(),
        complemento: opcional(&c.complemento),
        bairro: c.bairro.trim().to_owned(),
        cidade: c.cidade.trim().to_owned(),
        uf: c.uf.trim().to_uppercase(),
        cep: c.cep.chars().filter(char::is_ascii_digit).collect(),
    })
}

/// Monta o pedido (validado com `dominio::rh`). `cpf_atual`: mascara do salvo (None = novo);
/// o campo igual a ela mantem o CPF (nao envia). `lotacoes` = opcoes do combo.
pub fn entrada(
    c: &Campos,
    cpf_atual: Option<&str>,
    lotacoes: &[Option<Uuid>],
    hoje: NaiveDate,
) -> Result<ColaboradorEntrada, ErroLocal> {
    if c.nome.trim().is_empty() {
        return Err(("nome", "OBRIGATORIO"));
    }
    let cpf = match (c.cpf.trim(), cpf_atual) {
        ("", None) => return Err(("cpf", "OBRIGATORIO")),
        (t, Some(atual)) if t == atual => None,
        (t, _) => Some(
            Cpf::parse(t)
                .map_err(|_| ("cpf", "DADOS_INVALIDOS"))?
                .digitos()
                .to_owned(),
        ),
    };
    let nascimento = data_opcional(&c.nascimento, "nascimento")?;
    let endereco = endereco(c);
    if c.cargo.trim().is_empty() {
        return Err(("cargo", "OBRIGATORIO"));
    }
    let tipo_contrato = usize::try_from(c.tipo_contrato)
        .ok()
        .and_then(|i| CONTRATOS.get(i))
        .copied()
        .ok_or(("tipo_contrato", "OBRIGATORIO"))?;
    let admissao = data_opcional(&c.admissao, "admissao")?.ok_or(("admissao", "OBRIGATORIO"))?;
    let filial_id = usize::try_from(c.lotacao)
        .ok()
        .and_then(|i| lotacoes.get(i))
        .copied()
        .ok_or(("filial_id", "OBRIGATORIO"))?;
    let e = ColaboradorEntrada {
        nome: c.nome.trim().to_owned(),
        cpf,
        nascimento,
        email: opcional(&c.email),
        telefone: opcional(&c.telefone),
        endereco,
        cargo: c.cargo.trim().to_owned(),
        setor: opcional(&c.setor),
        filial_id,
        tipo_contrato,
        admissao,
    };
    e.validar(hoje).map_err(|campo| {
        let chave = match campo {
            "nascimento" => "NASCIMENTO_APOS_ADMISSAO",
            "admissao" => "ADMISSAO_DISTANTE",
            // Endereco parcial: o que falta e obrigatorio.
            "endereco.logradouro" if c.logradouro.trim().is_empty() => "OBRIGATORIO",
            "endereco.numero" if c.numero.trim().is_empty() => "OBRIGATORIO",
            "endereco.bairro" if c.bairro.trim().is_empty() => "OBRIGATORIO",
            "endereco.cidade" if c.cidade.trim().is_empty() => "OBRIGATORIO",
            "endereco.uf" if c.uf.trim().is_empty() => "OBRIGATORIO",
            _ => "DADOS_INVALIDOS",
        };
        (campo, chave)
    })?;
    Ok(e)
}

/// Salario do formulario: vazio = sem salario; senao positivo com ate 2 casas.
fn salario(t: &str) -> Result<Option<rust_decimal::Decimal>, ()> {
    match t.trim() {
        "" => Ok(None),
        t => decimal_positivo_de_texto(t)
            .filter(|d| d.normalize().scale() <= 2)
            .map(Some)
            .ok_or(()),
    }
}

/// Erros da mudanca de situacao com mensagem propria: `(campo, chave)`.
#[must_use]
pub fn erro_situacao(e: &ErroCliente, desligar: bool) -> Option<ErroLocal> {
    let ErroCliente::Api { codigo, campo } = e else {
        return None;
    };
    match (codigo, campo.as_deref()) {
        // O colaborador administra usuarios e o chamador nao (rh.editar ja foi conferido).
        (CodigoErro::PermissaoNegada, _) if desligar => Some(("situacao", "DESLIGAR_ADMIN")),
        (CodigoErro::DadosInvalidos, Some("id")) => Some(("situacao", "DESLIGAR_A_SI")),
        (CodigoErro::DadosInvalidos, Some("data_desligamento")) => {
            Some(("data_desligamento", "ANTES_DA_ADMISSAO"))
        }
        _ => None,
    }
}

/// Pedido de ferias do dialogo e os dias (`FeriasEntrada::validar`), ou o erro local.
pub fn ferias_entrada(
    tipo: i32,
    inicio: &str,
    fim: &str,
) -> Result<(FeriasEntrada, i32), ErroLocal> {
    let tipo = usize::try_from(tipo)
        .ok()
        .and_then(|i| TIPOS_FERIAS.get(i))
        .copied()
        .ok_or(("tipo", "OBRIGATORIO"))?;
    let inicio = data_opcional(inicio, "inicio")?.ok_or(("inicio", "OBRIGATORIO"))?;
    let fim = data_opcional(fim, "fim")?.ok_or(("fim", "OBRIGATORIO"))?;
    let e = FeriasEntrada {
        tipo,
        inicio,
        fim,
        observacao: None,
    };
    let dias = e.validar().map_err(|campo| match campo {
        "fim" if fim < inicio => ("fim", "PERIODO_INVALIDO"),
        "fim" => ("fim", "FERIAS_LONGAS"),
        c => (c, "DADOS_INVALIDOS"),
    })?;
    Ok((e, dias))
}

/// Dias mostrados no dialogo: > 0 valido; 0 datas incompletas ou invalidas; -1 fim antes do
/// inicio; -2 longo demais para o tipo.
#[must_use]
pub fn dias_ferias(tipo: i32, inicio: &str, fim: &str) -> i32 {
    match ferias_entrada(tipo, inicio, fim) {
        Ok((_, dias)) => dias,
        Err((_, "PERIODO_INVALIDO")) => -1,
        Err((_, "FERIAS_LONGAS")) => -2,
        Err(_) => 0,
    }
}

/// Motivo do cancelamento: 1 a 500 caracteres (mesma regra da API).
fn motivo(t: &str) -> Result<String, ErroLocal> {
    match t.trim() {
        "" => Err(("motivo", "OBRIGATORIO")),
        t if t.chars().count() > 500 => Err(("motivo", "MOTIVO_LONGO")),
        t => Ok(t.to_owned()),
    }
}

/// Sobreposicao com outro periodo: mensagem propria no inicio.
#[must_use]
pub fn erro_ferias(e: &ErroCliente) -> Option<ErroLocal> {
    match e {
        ErroCliente::Api {
            codigo: CodigoErro::Conflito,
            campo: Some(c),
        } if c == "inicio" => Some(("inicio", "FERIAS_SOBREPOSTAS")),
        _ => None,
    }
}

#[must_use]
pub fn linha_ferias(f: &FeriasSaida) -> LinhaFerias {
    LinhaFerias {
        id: f.id.to_string().into(),
        periodo: format!("{} – {}", data(f.inicio), data(f.fim)).into(),
        dias: f.dias,
        tipo: indice(&TIPOS_FERIAS, |t| *t == f.tipo),
        cancelada: f.cancelada_em.is_some(),
        motivo: f.motivo_cancelamento.as_deref().unwrap_or_default().into(),
        registrado_por: f.registrado_por_email.as_str().into(),
        registrado_em: data_hora(f.criado_em).into(),
    }
}

fn hoje() -> NaiveDate {
    Local::now().date_naive()
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    let (agora, pausada) = busca_com_pausa(s, &[crate::Tela::Colaboradores], carregar);
    g.on_buscar(agora);
    g.on_busca_editada(pausada);
    g.on_formatar_cpf(|t| {
        Cpf::parse(&t)
            .map_or_else(|_| t.to_string(), |c| c.to_string())
            .into()
    });
    let novo = s.com(|s, j, ()| novo(s, j));
    g.on_novo(move || novo(()));
    g.on_abrir_detalhe(s.com(abrir_detalhe));
    let fechar_ = s.com(|s, j, ()| {
        if !itens::confirmar_descarte(s, j, itens::Pendente::Fechar) {
            fechar(s, j);
        }
    });
    g.on_fechar_detalhe(move || fechar_(()));
    let salvar = s.com(|s, j, ()| salvar(s, j));
    g.on_salvar(move || salvar(()));
    g.on_validar_campo(s.com(|s, j, campo: SharedString| validar_campo(s, j, &campo)));
    g.on_ir_para_aba(s.com(|s, j, aba: i32| {
        // Fechado por padrao: ver de novo exige outra leitura auditada.
        if aba != ABA_SENSIVEIS {
            esquecer_sensiveis(s, j);
        }
        if aba != ABA_DOCUMENTOS {
            documentos::esquecer(s, j, TipoEntidadeDocumento::Colaborador);
        }
        j.global::<ColaboradoresUi>().set_aba(aba);
        match aba {
            ABA_FERIAS => carregar_ferias(s),
            ABA_DOCUMENTOS => abrir_documentos(s, j),
            _ => {}
        }
    }));
    g.on_dias_ferias(|tipo, inicio, fim| dias_ferias(tipo, &inicio, &fim));
    let registrar = s.com(|_, j, ()| abrir_registro_ferias(j));
    g.on_registrar_ferias(move || registrar(()));
    let confirmar_ferias = s.com(|s, j, ()| confirmar_ferias(s, j));
    g.on_confirmar_ferias(move || confirmar_ferias(()));
    let cancelar_ferias = s.com(|s, j, ()| cancelar_ferias(s, j));
    g.on_cancelar_ferias(move || cancelar_ferias(()));
    g.on_pedir_situacao(s.com(pedir_situacao));
    let confirmar = s.com(|s, j, ()| confirmar_situacao(s, j));
    g.on_confirmar_situacao(move || confirmar(()));
    let mostrar = s.com(|s, _, ()| mostrar_sensiveis(s));
    g.on_mostrar_sensiveis(move || mostrar(()));
    let ocultar = s.com(|s, j, ()| esquecer_sensiveis(s, j));
    g.on_ocultar_sensiveis(move || ocultar(()));
    let editar = s.com(|s, j, ()| editar_sensiveis(s, j));
    g.on_editar_sensiveis(move || editar(()));
    let salvar_sensiveis = s.com(|s, j, ()| salvar_sensiveis(s, j));
    g.on_salvar_sensiveis(move || salvar_sensiveis(()));
}

pub(crate) fn carregar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    let (cliente, seq, com_filiais, filtro) = {
        let mut e = s.estado.borrow_mut();
        let Some(sessao) = &e.sessao else { return };
        let globais = sessao.permissoes_globais();
        g.set_pode_criar(
            globais.contains(&Permissao::RhEditar)
                || !filiais_com(sessao, Permissao::RhEditar).is_empty(),
        );
        g.set_pode_sensiveis(globais.contains(&Permissao::RhDadosSensiveis));
        let com_filiais =
            globais.contains(&Permissao::RhVer) || globais.contains(&Permissao::RhEditar);
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        let busca = g.get_busca().trim().to_owned();
        let filtro = FiltroColaboradores {
            busca: (!busca.is_empty()).then_some(busca),
            situacao: usize::try_from(g.get_filtro_situacao() - 1)
                .ok()
                .and_then(|i| SITUACOES.get(i))
                .copied(),
            filial_id: usize::try_from(g.get_filtro_filial() - 1)
                .ok()
                .and_then(|i| e.colaboradores.filtro_filiais.get(i))
                .copied(),
        };
        e.colaboradores.seq += 1;
        (cliente, e.colaboradores.seq, com_filiais, filtro)
    };
    let filial = filtro.filial_id;
    s.carregar(
        async move {
            let filiais = async {
                if com_filiais {
                    cliente.filiais().await
                } else {
                    Ok(Vec::new())
                }
            };
            tokio::try_join!(cliente.colaboradores(&filtro), filiais)
        },
        move |s, j, (colaboradores, filiais)| {
            let mut e = s.estado.borrow_mut();
            if e.colaboradores.seq != seq {
                return;
            }
            let g = j.global::<ColaboradoresUi>();
            g.set_linhas(modelo(
                colaboradores.iter().map(linha_do_colaborador).collect(),
            ));
            g.set_selecionada(-1);
            // Filtro de lotacao: todas as filiais (global) ou as com `rh.ver`.
            let opcoes: Vec<(Uuid, String)> = if com_filiais {
                filiais.iter().map(|f| (f.id, f.nome.clone())).collect()
            } else {
                e.sessao
                    .as_ref()
                    .map(|x| filiais_com(x, Permissao::RhVer))
                    .unwrap_or_default()
            };
            g.set_opcoes_filial(modelo(
                std::iter::once(g.get_rotulo_todas())
                    .chain(opcoes.iter().map(|(_, n)| n.as_str().into()))
                    .collect(),
            ));
            g.set_filtro_filial(filial.map_or(0, |f| indice(&opcoes, |(id, _)| *id == f) + 1));
            e.colaboradores.filtro_filiais = opcoes.into_iter().map(|(id, _)| id).collect();
            e.colaboradores.filiais = filiais;
            e.colaboradores.colaboradores = colaboradores;
        },
    );
}

/// Campos do editor lidos da UI.
fn ler(g: &ColaboradoresUi) -> Campos {
    Campos {
        nome: g.get_nome().into(),
        cpf: g.get_cpf().into(),
        nascimento: g.get_nascimento().into(),
        email: g.get_email().into(),
        telefone: g.get_telefone().into(),
        cep: g.get_cep().into(),
        logradouro: g.get_logradouro().into(),
        numero: g.get_numero().into(),
        complemento: g.get_complemento().into(),
        bairro: g.get_bairro().into(),
        cidade: g.get_cidade().into(),
        uf: g.get_uf().into(),
        cargo: g.get_cargo().into(),
        setor: g.get_setor().into(),
        tipo_contrato: g.get_tipo_contrato(),
        admissao: g.get_admissao().into(),
        lotacao: g.get_lotacao(),
    }
}

fn escrever(g: &ColaboradoresUi, c: &Campos) {
    g.set_nome(c.nome.as_str().into());
    g.set_cpf(c.cpf.as_str().into());
    g.set_nascimento(c.nascimento.as_str().into());
    g.set_email(c.email.as_str().into());
    g.set_telefone(c.telefone.as_str().into());
    g.set_cep(c.cep.as_str().into());
    g.set_logradouro(c.logradouro.as_str().into());
    g.set_numero(c.numero.as_str().into());
    g.set_complemento(c.complemento.as_str().into());
    g.set_bairro(c.bairro.as_str().into());
    g.set_cidade(c.cidade.as_str().into());
    g.set_uf(c.uf.as_str().into());
    g.set_cargo(c.cargo.as_str().into());
    g.set_setor(c.setor.as_str().into());
    g.set_tipo_contrato(c.tipo_contrato);
    g.set_admissao(c.admissao.as_str().into());
    g.set_lotacao(c.lotacao);
}

/// Mostra `c` (ou um cadastro novo) no editor: campos, opcoes de lotacao, permissoes,
/// cabecalho e situacao.
fn mostrar(s: &Shell, j: &AppWindow, c: Option<&ColaboradorSaida>) {
    let g = j.global::<ColaboradoresUi>();
    let mut est = s.estado.borrow_mut();
    let Some(sessao) = est.sessao.clone() else {
        return;
    };
    let atual = c.map(|c| (c.filial_id, c.filial_nome.clone().unwrap_or_default()));
    let opcoes = opcoes_lotacao(&sessao, &est.colaboradores.filiais, atual);
    let lotacoes: Vec<Option<Uuid>> = opcoes.iter().map(|(id, _)| *id).collect();
    let sem = g.get_rotulo_sem_lotacao();
    g.set_opcoes_lotacao(modelo(
        opcoes
            .iter()
            .map(|(id, n)| if id.is_none() { sem.clone() } else { n.into() })
            .collect(),
    ));
    let campos = match c {
        Some(c) => campos_do_colaborador(c, &lotacoes),
        None => Campos {
            tipo_contrato: -1,
            // A filial ativa, se estiver nas opcoes; senao a primeira.
            lotacao: indice(&lotacoes, |l| l.is_some() && *l == sessao.filial_ativa).max(0),
            ..Campos::default()
        },
    };
    escrever(&g, &campos);
    let editar = c.map_or_else(
        || g.get_pode_criar(),
        |c| pode_editar_em(&sessao, c.filial_id),
    );
    let sensiveis = sessao
        .permissoes_globais()
        .contains(&Permissao::RhDadosSensiveis);
    g.set_pode_editar(editar);
    g.set_pode_registrar_ferias(
        c.is_some_and(|c| editar && c.situacao != SituacaoColaborador::Desligado),
    );
    g.set_cpf_editavel(c.is_none() || sensiveis);
    g.set_id(c.map(|c| c.id.to_string()).unwrap_or_default().into());
    g.set_incompleto(c.is_some_and(incompleto));
    if let Some(c) = c {
        g.set_titulo(c.nome.as_str().into());
        g.set_subtitulo(
            match &c.cargo {
                Some(cargo) => format!("{} · {cargo}", c.cpf_mascarado),
                None => c.cpf_mascarado.clone(),
            }
            .into(),
        );
        g.set_situacao(indice_situacao(c.situacao));
        g.set_desligamento(c.desligamento.map(data).unwrap_or_default().into());
        g.set_com_usuario(c.usuario_id.is_some());
        g.set_transicoes(modelo(if editar {
            transicoes(c.situacao)
                .into_iter()
                .map(indice_situacao)
                .collect()
        } else {
            Vec::new()
        }));
    }
    est.colaboradores.lotacoes = lotacoes;
    est.colaboradores.salvo = campos;
    est.colaboradores.detalhe = c.cloned();
}

/// Mostra o colaborador atualizado sem perder o rascunho do cadastro.
fn reapresentar(s: &Shell, j: &AppWindow, c: &ColaboradorSaida) {
    let rascunho = ler(&j.global::<ColaboradoresUi>());
    let salvo = s.estado.borrow().colaboradores.salvo.clone();
    mostrar(s, j, Some(c));
    if rascunho != salvo {
        escrever(&j.global::<ColaboradoresUi>(), &rascunho);
    }
}

/// Esquece ferias e documentos do detalhe (e fecha os dialogos de ferias).
fn esquecer_abas(s: &Shell, j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    g.set_ferias(modelo(Vec::new()));
    g.set_registro_ferias_aberto(false);
    g.set_cancelamento_ferias_aberto(false);
    documentos::esquecer(s, j, TipoEntidadeDocumento::Colaborador);
}

/// Abre um detalhe novo: esquece os sensiveis, as abas e o rascunho do anterior.
fn abrir(s: &Shell, j: &AppWindow, c: Option<&ColaboradorSaida>) {
    esquecer_sensiveis(s, j);
    esquecer_abas(s, j);
    s.estado.borrow_mut().colaboradores.geracao += 1;
    j.set_aviso(SharedString::new());
    j.global::<ErroCampo>().set_campo(SharedString::new());
    mostrar(s, j, c);
    let g = j.global::<ColaboradoresUi>();
    g.set_aba(0);
    g.set_situacao_aberta(false);
    g.set_detalhe_aberto(true);
}

fn novo(s: &Shell, j: &AppWindow) {
    abrir(s, j, None);
}

fn abrir_detalhe(s: &Shell, j: &AppWindow, linha: i32) {
    let c = usize::try_from(linha).ok().and_then(|i| {
        s.estado
            .borrow()
            .colaboradores
            .colaboradores
            .get(i)
            .cloned()
    });
    if let Some(c) = c {
        abrir(s, j, Some(&c));
    }
}

/// Fecha o detalhe e os dialogos dele (sem perguntar) e esquece os sensiveis.
pub(crate) fn fechar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    g.set_detalhe_aberto(false);
    g.set_situacao_aberta(false);
    esquecer_sensiveis(s, j);
    esquecer_abas(s, j);
    let mut e = s.estado.borrow_mut();
    e.colaboradores.detalhe = None;
    e.colaboradores.geracao += 1;
}

/// Detalhe aberto com alteracao nao salva.
pub(crate) fn alterado(s: &Shell, j: &AppWindow) -> bool {
    let g = j.global::<ColaboradoresUi>();
    j.get_tela_atual() == crate::Tela::Colaboradores
        && g.get_detalhe_aberto()
        && g.get_pode_editar()
        && ler(&g) != s.estado.borrow().colaboradores.salvo
}

/// Pedido do editor ou o erro local.
fn pedido(s: &Shell, j: &AppWindow) -> Result<ColaboradorEntrada, ErroLocal> {
    let g = j.global::<ColaboradoresUi>();
    let e = s.estado.borrow();
    entrada(
        &ler(&g),
        e.colaboradores
            .detalhe
            .as_ref()
            .map(|c| c.cpf_mascarado.as_str()),
        &e.colaboradores.lotacoes,
        hoje(),
    )
}

/// Ao sair de um campo: mostra o erro de validacao se for desse campo.
fn validar_campo(s: &Shell, j: &AppWindow, campo: &str) {
    if let Err((c, chave)) = pedido(s, j)
        && c == campo
    {
        erro_campo(j, c, chave);
    }
}

fn salvar(s: &Shell, j: &AppWindow) {
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    let entrada = match pedido(s, j) {
        Ok(e) => e,
        Err((campo, chave)) => return erro_campo(j, campo, chave),
    };
    // CPF novo: o card aberto mostraria o antigo.
    let cpf_novo = entrada.cpf.is_some();
    let (id, geracao) = {
        let e = s.estado.borrow();
        (
            e.colaboradores.detalhe.as_ref().map(|c| c.id),
            e.colaboradores.geracao,
        )
    };
    s.enviar(
        CAMPOS,
        async move {
            match id {
                Some(id) => cliente.atualizar_colaborador(id, &entrada).await,
                None => cliente.criar_colaborador(&entrada).await,
            }
        },
        move |s, j, c| {
            // Outro detalhe aberto no meio: o atual nao e o que foi salvo.
            if j.global::<ColaboradoresUi>().get_detalhe_aberto()
                && s.estado.borrow().colaboradores.geracao == geracao
            {
                mostrar(s, j, Some(&c));
                if cpf_novo {
                    esquecer_sensiveis(s, j);
                }
            }
            j.set_aviso("SALVO".into());
            carregar(s, j);
        },
    );
}

fn pedir_situacao(s: &Shell, j: &AppWindow, alvo: i32) {
    if s.estado.borrow().colaboradores.detalhe.is_none() {
        return;
    }
    let g = j.global::<ColaboradoresUi>();
    j.global::<ErroCampo>().set_campo(SharedString::new());
    g.set_alvo(alvo);
    let desligar = alvo == indice_situacao(SituacaoColaborador::Desligado);
    g.set_data_desligamento(
        if desligar {
            data(hoje())
        } else {
            String::new()
        }
        .into(),
    );
    g.set_situacao_aberta(true);
}

fn confirmar_situacao(s: &Shell, j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    let (Some(cliente), Some(atual), Some(situacao)) = (
        s.estado.borrow().cliente_sessao(),
        s.estado.borrow().colaboradores.detalhe.clone(),
        usize::try_from(g.get_alvo())
            .ok()
            .and_then(|i| SITUACOES.get(i))
            .copied(),
    ) else {
        return;
    };
    let desligar = situacao == SituacaoColaborador::Desligado;
    let data_desligamento = if desligar {
        match data_opcional(&g.get_data_desligamento(), "data_desligamento") {
            Ok(Some(dia)) if atual.admissao.is_some_and(|a| dia < a) => {
                return erro_campo(j, "data_desligamento", "ANTES_DA_ADMISSAO");
            }
            Ok(Some(dia)) => Some(dia),
            Ok(None) => return erro_campo(j, "data_desligamento", "OBRIGATORIO"),
            Err((campo, chave)) => return erro_campo(j, campo, chave),
        }
    } else {
        None
    };
    let pedido = SituacaoColaboradorEntrada {
        situacao,
        data_desligamento,
    };
    let geracao = s.estado.borrow().colaboradores.geracao;
    s.enviar(
        CAMPOS_SITUACAO,
        // O erro volta como valor: alguns tem mensagem propria (ver `erro_situacao`).
        async move { Ok(cliente.situacao_colaborador(atual.id, &pedido).await) },
        move |s, j, r| match r {
            Ok(atualizado) => {
                if s.estado.borrow().colaboradores.geracao == geracao {
                    reapresentar(s, j, &atualizado);
                }
                j.global::<ColaboradoresUi>().set_situacao_aberta(false);
                j.set_aviso("SALVO".into());
                carregar(s, j);
            }
            Err(erro) => match erro_situacao(&erro, desligar) {
                Some((campo, chave)) => erro_campo(j, campo, chave),
                None => s.erro_de_envio(j, &erro, CAMPOS_SITUACAO),
            },
        },
    );
}

/// Colaborador do detalhe aberto, o cliente e a geracao (para descartar respostas atrasadas).
fn alvo(s: &Shell) -> Option<(crate::cliente::Cliente, Uuid, u64)> {
    let e = s.estado.borrow();
    Some((
        e.cliente_sessao()?,
        e.colaboradores.detalhe.as_ref()?.id,
        e.colaboradores.geracao,
    ))
}

fn carregar_ferias(s: &Shell) {
    let Some((cliente, id, geracao)) = alvo(s) else {
        return;
    };
    s.carregar(async move { cliente.ferias(id).await }, move |s, j, v| {
        if s.estado.borrow().colaboradores.geracao == geracao {
            mostrar_ferias(j, &v);
        }
    });
}

fn mostrar_ferias(j: &AppWindow, v: &[FeriasSaida]) {
    j.global::<ColaboradoresUi>()
        .set_ferias(modelo(v.iter().map(linha_ferias).collect()));
}

/// Depois de registrar ou cancelar: periodos e situacao (o selo Ferias pode mudar) e a lista.
fn depois_de_ferias(s: &Shell, id: Uuid, geracao: u64) {
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    s.carregar(
        async move { tokio::try_join!(cliente.ferias(id), cliente.colaborador(id)) },
        move |s, j, (ferias, c)| {
            if s.estado.borrow().colaboradores.geracao == geracao {
                mostrar_ferias(j, &ferias);
                reapresentar(s, j, &c);
            }
            carregar(s, j);
        },
    );
}

fn abrir_registro_ferias(j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    j.global::<ErroCampo>().set_campo(SharedString::new());
    g.set_f_tipo(0);
    g.set_f_inicio(SharedString::new());
    g.set_f_fim(SharedString::new());
    g.set_registro_ferias_aberto(true);
}

fn confirmar_ferias(s: &Shell, j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    let pedido = match ferias_entrada(g.get_f_tipo(), &g.get_f_inicio(), &g.get_f_fim()) {
        Ok((e, _)) => e,
        Err((campo, chave)) => return erro_campo(j, campo, chave),
    };
    let Some((cliente, id, geracao)) = alvo(s) else {
        return;
    };
    s.enviar(
        CAMPOS_FERIAS,
        // O erro volta como valor: a sobreposicao tem mensagem propria.
        async move { Ok(cliente.registrar_ferias(id, &pedido).await) },
        move |s, j, r| match r {
            Ok(_) => {
                j.global::<ColaboradoresUi>()
                    .set_registro_ferias_aberto(false);
                j.set_aviso("SALVO".into());
                depois_de_ferias(s, id, geracao);
            }
            Err(erro) => {
                recarregar_se_obsoleta(s, &erro);
                match erro_ferias(&erro) {
                    Some((campo, chave)) => erro_campo(j, campo, chave),
                    None => s.erro_de_envio(j, &erro, CAMPOS_FERIAS),
                }
            }
        },
    );
}

/// 409/404: outra pessoa mudou os periodos; a lista na tela esta velha.
fn recarregar_se_obsoleta(s: &Shell, erro: &ErroCliente) {
    if matches!(
        erro,
        ErroCliente::Api {
            codigo: CodigoErro::Conflito | CodigoErro::NaoEncontrado,
            ..
        }
    ) {
        carregar_ferias(s);
    }
}

fn cancelar_ferias(s: &Shell, j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    let motivo = match motivo(&g.get_motivo_cancelamento()) {
        Ok(m) => m,
        Err((campo, chave)) => return erro_campo(j, campo, chave),
    };
    let (Some((cliente, id, geracao)), Ok(ferias)) = (alvo(s), g.get_alvo_ferias().parse()) else {
        return;
    };
    s.enviar(
        &["motivo"],
        async move {
            Ok(cliente
                .cancelar_ferias(ferias, &CancelamentoEntrada { motivo })
                .await)
        },
        move |s, j, r| match r {
            Ok(_) => {
                j.global::<ColaboradoresUi>()
                    .set_cancelamento_ferias_aberto(false);
                j.set_aviso("SALVO".into());
                depois_de_ferias(s, id, geracao);
            }
            Err(erro) => {
                recarregar_se_obsoleta(s, &erro);
                s.erro_de_envio(j, &erro, &["motivo"]);
            }
        },
    );
}

/// Documentos: ver com `rh.dados_sensiveis` global; enviar e remover tambem com `rh.editar`
/// na lotacao.
fn abrir_documentos(s: &Shell, j: &AppWindow) {
    let (id, ver, editar) = {
        let e = s.estado.borrow();
        let (Some(sessao), Some(c)) = (&e.sessao, &e.colaboradores.detalhe) else {
            return;
        };
        (
            c.id,
            sessao
                .permissoes_globais()
                .contains(&Permissao::RhDadosSensiveis),
            pode_editar_em(sessao, c.filial_id),
        )
    };
    documentos::abrir(s, j, TipoEntidadeDocumento::Colaborador, id, ver, editar);
}

/// Valores sensiveis no card (salario como moeda, CPF com mascara de digitos).
fn mostrar_valores(j: &AppWindow, v: &SensiveisSaida) {
    let g = j.global::<ColaboradoresUi>();
    let t = |o: &Option<String>| SharedString::from(o.as_deref().unwrap_or_default());
    g.set_s_cpf(
        Cpf::parse(&v.cpf)
            .map_or_else(|_| v.cpf.clone(), |c| c.to_string())
            .into(),
    );
    g.set_s_rg(t(&v.rg));
    g.set_s_salario(v.salario.map(moeda).unwrap_or_default().into());
    g.set_s_banco(t(&v.banco));
    g.set_s_agencia(t(&v.agencia));
    g.set_s_conta(t(&v.conta));
    g.set_s_pix(t(&v.pix));
    g.set_sensiveis_abertos(true);
}

/// "Mostrar": uma leitura auditada (`ver_sensivel`) por clique.
fn mostrar_sensiveis(s: &Shell) {
    let (Some(cliente), Some(id), seq) = (
        s.estado.borrow().cliente_sessao(),
        s.estado
            .borrow()
            .colaboradores
            .detalhe
            .as_ref()
            .map(|c| c.id),
        s.estado.borrow().colaboradores.seq_sensiveis,
    ) else {
        return;
    };
    s.enviar(
        &[],
        async move { cliente.sensiveis(id).await },
        move |s, j, v| {
            if s.estado.borrow().colaboradores.seq_sensiveis != seq
                || !j.global::<ColaboradoresUi>().get_detalhe_aberto()
            {
                return; // ocultados no meio (colaborador, aba, tela ou filial): nao mostra
            }
            mostrar_valores(j, &v);
            s.estado.borrow_mut().colaboradores.sensiveis = Some(v);
        },
    );
}

/// Apaga os valores sensiveis da UI e da memoria e fecha o card e a edicao.
pub(crate) fn esquecer_sensiveis(s: &Shell, j: &AppWindow) {
    let mut e = s.estado.borrow_mut();
    e.colaboradores.sensiveis = None;
    e.colaboradores.seq_sensiveis += 1;
    drop(e);
    limpar_sensiveis(j);
}

fn limpar_sensiveis(j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    g.set_sensiveis_abertos(false);
    g.set_edicao_sensiveis(false);
    for set in [
        ColaboradoresUi::set_s_cpf,
        ColaboradoresUi::set_s_rg,
        ColaboradoresUi::set_s_salario,
        ColaboradoresUi::set_s_banco,
        ColaboradoresUi::set_s_agencia,
        ColaboradoresUi::set_s_conta,
        ColaboradoresUi::set_s_pix,
    ] {
        set(&g, SharedString::new());
    }
    limpar_edicao(&g);
}

fn limpar_edicao(g: &ColaboradoresUi) {
    for set in [
        ColaboradoresUi::set_e_rg,
        ColaboradoresUi::set_e_salario,
        ColaboradoresUi::set_e_banco,
        ColaboradoresUi::set_e_agencia,
        ColaboradoresUi::set_e_conta,
        ColaboradoresUi::set_e_pix,
    ] {
        set(g, SharedString::new());
    }
}

/// Formulario de edicao com os valores lidos (o PUT substitui todos).
fn editar_sensiveis(s: &Shell, j: &AppWindow) {
    let est = s.estado.borrow();
    let Some(v) = &est.colaboradores.sensiveis else {
        return;
    };
    let g = j.global::<ColaboradoresUi>();
    let texto = |o: &Option<String>| SharedString::from(o.as_deref().unwrap_or_default());
    g.set_e_rg(texto(&v.rg));
    g.set_e_salario(v.salario.map(decimal_para_campo).unwrap_or_default().into());
    g.set_e_banco(texto(&v.banco));
    g.set_e_agencia(texto(&v.agencia));
    g.set_e_conta(texto(&v.conta));
    g.set_e_pix(texto(&v.pix));
    j.global::<ErroCampo>().set_campo(SharedString::new());
    g.set_edicao_sensiveis(true);
}

fn salvar_sensiveis(s: &Shell, j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    let (Some(cliente), Some(id), geracao) = (
        s.estado.borrow().cliente_sessao(),
        s.estado
            .borrow()
            .colaboradores
            .detalhe
            .as_ref()
            .map(|c| c.id),
        s.estado.borrow().colaboradores.geracao,
    ) else {
        return;
    };
    let Ok(salario) = salario(&g.get_e_salario()) else {
        return erro_campo(j, "salario", "SALARIO_INVALIDO");
    };
    let pedido = SensiveisEntrada {
        rg: opcional(&g.get_e_rg()),
        salario,
        banco: opcional(&g.get_e_banco()),
        agencia: opcional(&g.get_e_agencia()),
        conta: opcional(&g.get_e_conta()),
        pix: opcional(&g.get_e_pix()),
    };
    let enviado = pedido.clone();
    s.enviar(
        CAMPOS_SENSIVEIS,
        async move { cliente.definir_sensiveis(id, &pedido).await },
        move |s, j, ()| {
            let g = j.global::<ColaboradoresUi>();
            g.set_edicao_sensiveis(false);
            limpar_edicao(&g);
            let mut e = s.estado.borrow_mut();
            if e.colaboradores.geracao != geracao {
                return;
            }
            j.set_aviso("SALVO".into());
            // 204 sem corpo: o card mostra o que foi gravado sem outra leitura auditada.
            if let Some(v) = e.colaboradores.sensiveis.as_mut() {
                v.rg = enviado.rg;
                v.salario = enviado.salario;
                v.banco = enviado.banco;
                v.agencia = enviado.agencia;
                v.conta = enviado.conta;
                v.pix = enviado.pix;
                mostrar_valores(j, v);
            }
        },
    );
}

/// Esquece dados e filtros e fecha o detalhe (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<ColaboradoresUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_busca(SharedString::new());
    g.set_filtro_situacao(0);
    g.set_filtro_filial(0);
    g.set_opcoes_filial(modelo(Vec::new()));
    g.set_detalhe_aberto(false);
    g.set_situacao_aberta(false);
    g.set_titulo(SharedString::new());
    g.set_subtitulo(SharedString::new());
    g.set_id(SharedString::new());
    g.set_desligamento(SharedString::new());
    g.set_com_usuario(false);
    g.set_transicoes(modelo(Vec::new()));
    g.set_opcoes_lotacao(modelo(Vec::new()));
    g.set_ferias(modelo(Vec::new()));
    g.set_registro_ferias_aberto(false);
    g.set_cancelamento_ferias_aberto(false);
    escrever(&g, &Campos::default());
    limpar_sensiveis(j);
}

#[cfg(test)]
mod testes {
    use super::*;
    use dominio::auth::{EuAtribuicao, EuEmpresa, EuUsuario, RespostaEu};

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn sessao(atrib: Vec<(Option<Uuid>, Vec<Permissao>)>) -> Sessao {
        Sessao {
            token: "t".into(),
            eu: RespostaEu {
                usuario: EuUsuario {
                    id: Uuid::nil(),
                    email: "a@x.com".into(),
                    nome: "A".into(),
                },
                empresa: EuEmpresa {
                    id: Uuid::nil(),
                    nome_fantasia: "E".into(),
                },
                atribuicoes: atrib
                    .into_iter()
                    .map(|(f, permissoes)| EuAtribuicao {
                        filial_id: f,
                        filial_nome: f.map(|f| format!("Filial {}", f.as_u128())),
                        perfil: "P".into(),
                        permissoes,
                    })
                    .collect(),
                trocar_senha: false,
                dois_fatores: false,
            },
            filiais_empresa: Vec::new(),
            filial_ativa: None,
        }
    }

    fn colaborador() -> ColaboradorSaida {
        ColaboradorSaida {
            id: Uuid::nil(),
            nome: "Maria".into(),
            cpf_mascarado: "***.982.247-**".into(),
            nascimento: None,
            email: None,
            telefone: None,
            endereco: None,
            cargo: Some("Analista".into()),
            setor: None,
            filial_id: Some(Uuid::from_u128(1)),
            filial_nome: Some("Filial 1".into()),
            tipo_contrato: Some(TipoContrato::Clt),
            admissao: Some(d("2024-03-01")),
            desligamento: None,
            situacao: SituacaoColaborador::Ferias,
            usuario_id: None,
        }
    }

    fn campos() -> Campos {
        Campos {
            nome: " Maria ".into(),
            cpf: "529.982.247-25".into(),
            cargo: "Analista".into(),
            tipo_contrato: 1,
            admissao: "01/03/2024".into(),
            lotacao: 0,
            ..Campos::default()
        }
    }

    #[test]
    fn linha_com_ferias_e_incompleto() {
        let l = linha_do_colaborador(&colaborador());
        assert_eq!((l.situacao, l.incompleto), (2, false));
        assert_eq!(l.cpf, "***.982.247-**");
        let minimo = ColaboradorSaida {
            cargo: None,
            tipo_contrato: None,
            admissao: None,
            filial_id: None,
            filial_nome: None,
            situacao: SituacaoColaborador::Desligado,
            ..colaborador()
        };
        let l = linha_do_colaborador(&minimo);
        assert!(l.incompleto && l.cargo.is_empty() && l.lotacao.is_empty());
        assert_eq!(l.situacao, 3);
    }

    #[test]
    fn editar_so_na_lotacao_ou_global() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let s = sessao(vec![
            (Some(a), vec![Permissao::RhVer, Permissao::RhEditar]),
            (Some(b), vec![Permissao::RhVer]),
            // Global sem rh.editar nao alcanca nada.
            (None, vec![Permissao::RhDadosSensiveis]),
        ]);
        assert!(pode_editar_em(&s, Some(a)));
        assert!(!pode_editar_em(&s, Some(b)));
        assert!(!pode_editar_em(&s, None));
        let g = sessao(vec![(None, vec![Permissao::RhEditar])]);
        assert!(pode_editar_em(&g, None) && pode_editar_em(&g, Some(b)));
    }

    #[test]
    fn lotacao_so_com_filiais_editaveis() {
        let (a, b, fc) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let filial = |id, nome: &str, ativa| FilialSaida {
            id,
            nome: nome.into(),
            cnpj: String::new(),
            endereco: serde_json::json!({}),
            matriz: false,
            ativa,
        };
        let filiais = [
            filial(a, "A", true),
            filial(b, "B", false),
            filial(fc, "C", true),
        ];
        // Global: sem lotacao + as ativas.
        let g = sessao(vec![(None, vec![Permissao::RhEditar])]);
        assert_eq!(
            opcoes_lotacao(&g, &filiais, None),
            [
                (None, String::new()),
                (Some(a), "A".into()),
                (Some(fc), "C".into())
            ]
        );
        // Por filial: so as com rh.editar; a atual (so leitura) entra no comeco.
        let s = sessao(vec![
            (Some(a), vec![Permissao::RhEditar]),
            (Some(b), vec![Permissao::RhVer]),
        ]);
        assert_eq!(
            opcoes_lotacao(&s, &filiais, None),
            [(Some(a), "Filial 1".into())]
        );
        assert_eq!(
            opcoes_lotacao(&s, &[], Some((Some(b), "B".into()))),
            [(Some(b), "B".into()), (Some(a), "Filial 1".into())]
        );
        assert_eq!(
            opcoes_lotacao(&s, &[], Some((Some(a), "A".into()))).len(),
            1
        );
    }

    #[test]
    fn transicoes_por_situacao() {
        use SituacaoColaborador::{Afastado, Ativo, Desligado, Ferias};
        assert_eq!(transicoes(Ativo), [Afastado, Desligado]);
        assert_eq!(transicoes(Ferias), [Afastado, Desligado]);
        assert_eq!(transicoes(Afastado), [Ativo, Desligado]);
        assert_eq!(transicoes(Desligado), [Ativo]);
    }

    #[test]
    fn entrada_valida_e_cpf_mantido() {
        let lot = [Some(Uuid::from_u128(1))];
        let hoje = d("2026-12-15");
        let e = entrada(&campos(), None, &lot, hoje).unwrap();
        assert_eq!(e.nome, "Maria");
        assert_eq!(e.cpf.as_deref(), Some("52998224725"));
        assert_eq!(e.tipo_contrato, TipoContrato::Pj);
        assert_eq!(e.admissao, d("2024-03-01"));
        assert_eq!(e.filial_id, lot[0]);
        assert!(e.endereco.is_none() && e.email.is_none());
        // Edicao: a mascara no campo = mantem (nao envia o CPF).
        let c = Campos {
            cpf: "***.982.247-**".into(),
            ..campos()
        };
        assert_eq!(
            entrada(&c, Some("***.982.247-**"), &lot, hoje).unwrap().cpf,
            None
        );
        // Sem lotacao (opcao None) e valida.
        assert_eq!(
            entrada(&campos(), None, &[None], hoje).unwrap().filial_id,
            None
        );
    }

    #[test]
    fn entrada_aponta_o_campo() {
        let base = campos();
        let mascara = Some("***.982.247-**");
        let casos: [(Campos, Option<&str>, ErroLocal); 11] = [
            (
                Campos {
                    nome: " ".into(),
                    ..base.clone()
                },
                None,
                ("nome", "OBRIGATORIO"),
            ),
            (
                Campos {
                    cpf: String::new(),
                    ..base.clone()
                },
                None,
                ("cpf", "OBRIGATORIO"),
            ),
            // Mascara alterada pela metade: CPF invalido.
            (
                Campos {
                    cpf: "***.982.247-2".into(),
                    ..base.clone()
                },
                mascara,
                ("cpf", "DADOS_INVALIDOS"),
            ),
            (
                Campos {
                    nascimento: "31/02/2000".into(),
                    ..base.clone()
                },
                None,
                ("nascimento", "DATA_INVALIDA"),
            ),
            (
                Campos {
                    nascimento: "01/03/2024".into(),
                    ..base.clone()
                },
                None,
                ("nascimento", "NASCIMENTO_APOS_ADMISSAO"),
            ),
            // Endereco parcial.
            (
                Campos {
                    cep: "01310-100".into(),
                    ..base.clone()
                },
                None,
                ("endereco.logradouro", "OBRIGATORIO"),
            ),
            (
                Campos {
                    cargo: String::new(),
                    tipo_contrato: -1,
                    ..base.clone()
                },
                None,
                ("cargo", "OBRIGATORIO"),
            ),
            (
                Campos {
                    tipo_contrato: -1,
                    ..base.clone()
                },
                None,
                ("tipo_contrato", "OBRIGATORIO"),
            ),
            (
                Campos {
                    admissao: String::new(),
                    ..base.clone()
                },
                None,
                ("admissao", "OBRIGATORIO"),
            ),
            (
                Campos {
                    admissao: "01/06/2027".into(),
                    ..base.clone()
                },
                None,
                ("admissao", "ADMISSAO_DISTANTE"),
            ),
            (
                Campos {
                    lotacao: -1,
                    ..base.clone()
                },
                None,
                ("filial_id", "OBRIGATORIO"),
            ),
        ];
        for (c, atual, esperado) in casos {
            assert_eq!(
                entrada(&c, atual, &[None], d("2026-12-15")).unwrap_err(),
                esperado,
                "{c:?}"
            );
        }
    }

    #[test]
    fn endereco_completo_ida_e_volta() {
        let c = Campos {
            cep: "01310-100".into(),
            logradouro: "Av. Paulista".into(),
            numero: "1000".into(),
            bairro: "Bela Vista".into(),
            cidade: "São Paulo".into(),
            uf: "sp".into(),
            ..campos()
        };
        let e = entrada(&c, None, &[None], d("2026-12-15")).unwrap();
        let end = e.endereco.unwrap();
        assert_eq!((end.cep.as_str(), end.uf.as_str()), ("01310100", "SP"));
        assert_eq!(end.complemento, None);
        let salvo = ColaboradorSaida {
            endereco: Some(end),
            filial_id: None,
            ..colaborador()
        };
        let volta = campos_do_colaborador(&salvo, &[None]);
        assert_eq!((volta.cep.as_str(), volta.uf.as_str()), ("01310-100", "SP"));
        assert_eq!((volta.lotacao, volta.tipo_contrato), (0, 0));
        assert_eq!(volta.admissao, "01/03/2024");
    }

    #[test]
    fn salario_positivo_ate_2_casas() {
        use rust_decimal_macros::dec;
        assert_eq!(salario(" "), Ok(None));
        assert_eq!(salario("4.500,50"), Ok(Some(dec!(4500.50))));
        assert_eq!(salario("0"), Err(()));
        assert_eq!(salario("-1"), Err(()));
        assert_eq!(salario("1,234"), Err(()));
        assert_eq!(salario("abc"), Err(()));
    }

    #[test]
    fn ferias_com_dias_e_erros() {
        let (e, dias) = ferias_entrada(3, "01/07/2026", "10/07/2026").unwrap();
        assert_eq!((e.tipo, dias), (TipoFerias::AbonoPecuniario, 10));
        assert_eq!(e.inicio, d("2026-07-01"));
        assert_eq!(
            ferias_entrada(3, "01/07/2026", "11/07/2026").unwrap_err(),
            ("fim", "FERIAS_LONGAS")
        );
        assert_eq!(dias_ferias(0, "01/07/2026", "30/07/2026"), 30);
        assert_eq!(dias_ferias(0, "01/07/2026", "31/07/2026"), -2);
        assert_eq!(dias_ferias(0, "02/07/2026", "01/07/2026"), -1);
        assert_eq!(dias_ferias(0, "01/07/2026", ""), 0);
        assert_eq!(dias_ferias(0, "31/02/2026", "01/03/2026"), 0);
        assert_eq!(
            ferias_entrada(-1, "01/07/2026", "02/07/2026").unwrap_err(),
            ("tipo", "OBRIGATORIO")
        );
        assert_eq!(
            ferias_entrada(0, "", "02/07/2026").unwrap_err(),
            ("inicio", "OBRIGATORIO")
        );
        assert_eq!(motivo("  "), Err(("motivo", "OBRIGATORIO")));
        assert_eq!(motivo(&"x".repeat(501)), Err(("motivo", "MOTIVO_LONGO")));
        assert_eq!(motivo(" ok "), Ok("ok".into()));
        let api = |campo: &str| ErroCliente::Api {
            codigo: CodigoErro::Conflito,
            campo: Some(campo.into()),
        };
        assert_eq!(
            erro_ferias(&api("inicio")),
            Some(("inicio", "FERIAS_SOBREPOSTAS"))
        );
        assert_eq!(erro_ferias(&api("colaborador_id")), None);
    }

    #[test]
    fn linha_de_ferias_cancelada() {
        let f = FeriasSaida {
            id: Uuid::nil(),
            tipo: TipoFerias::Coletiva,
            inicio: d("2026-07-01"),
            fim: d("2026-07-10"),
            dias: 10,
            observacao: None,
            cancelada_em: Some(chrono::Utc::now()),
            motivo_cancelamento: Some("Remarcadas".into()),
            registrado_por_email: "rh@x.com".into(),
            criado_em: chrono::Utc::now(),
        };
        let l = linha_ferias(&f);
        assert_eq!(l.periodo, "01/07/2026 – 10/07/2026");
        assert_eq!((l.tipo, l.dias, l.cancelada), (2, 10, true));
        assert_eq!(l.motivo, "Remarcadas");
    }

    #[test]
    fn erros_de_situacao_com_mensagem_propria() {
        let api = |codigo, campo: Option<&str>| ErroCliente::Api {
            codigo,
            campo: campo.map(str::to_owned),
        };
        assert_eq!(
            erro_situacao(&api(CodigoErro::PermissaoNegada, None), true),
            Some(("situacao", "DESLIGAR_ADMIN"))
        );
        assert_eq!(
            erro_situacao(&api(CodigoErro::PermissaoNegada, None), false),
            None
        );
        assert_eq!(
            erro_situacao(&api(CodigoErro::DadosInvalidos, Some("id")), true),
            Some(("situacao", "DESLIGAR_A_SI"))
        );
        assert_eq!(
            erro_situacao(
                &api(CodigoErro::DadosInvalidos, Some("data_desligamento")),
                true
            ),
            Some(("data_desligamento", "ANTES_DA_ADMISSAO"))
        );
        assert_eq!(erro_situacao(&ErroCliente::Rede, true), None);
    }
}
