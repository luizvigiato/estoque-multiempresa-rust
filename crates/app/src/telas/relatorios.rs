//! Tela Relatorios: lista dos relatorios que o usuario pode gerar (`menu::relatorios_disponiveis`),
//! filtros conforme o tipo, previa (`GET /relatorios/{tipo}`, ate 200 linhas) numa tabela
//! generica e exportacao CSV/PDF (auditada pela API) salva pelo dialogo nativo, fora da thread
//! da interface.
use super::auditoria::ENTIDADES;
use super::documentos::nome_para_salvar;
use super::itens;
use super::shell::{Shell, erro_campo, modelo};
use crate::cliente::ErroCliente;
pub use crate::estado::menu::TIPOS_RELATORIO as TIPOS;
use crate::estado::menu::{pode_todas_filiais, relatorios_disponiveis};
use crate::formato::{data_de_texto, decimal_para_texto};
use crate::{
    AppWindow, ColunaRelatorio, ErroCampo, ItensUi, LinhaRelatorio, ParRelatorio, RelatoriosUi,
};
use dominio::relatorios::{Alinhamento, FiltroRelatorio, FormatoRelatorio, Tabela, TipoRelatorio};
use rust_decimal::Decimal;
use slint::{ComponentHandle, SharedString};
use uuid::Uuid;

/// Codigos de coluna que a API emite (rotulos em `RelatoriosUi.rotulo-coluna`).
pub const COLUNAS: [&str; 29] = [
    "filial",
    "codigo",
    "descricao",
    "unidade",
    "quantidade",
    "custo_medio",
    "valor",
    "data_hora",
    "tipo",
    "lote",
    "series",
    "custo_unitario",
    "usuario",
    "minimo",
    "falta",
    "validade",
    "posicao",
    "fornecedor",
    "situacao",
    "nota_automatica",
    "nota_manual",
    "nota",
    "classe",
    "conferencias",
    "avaliacoes",
    "acao",
    "entidade",
    "entidade_id",
    "ip",
];

/// Valores de `tipo` na ordem de `RelatoriosUi.opcoes-tipo-mov` ("" = todos).
const TIPOS_MOV: [&str; 8] = [
    "",
    "entrada",
    "saida",
    "ajuste",
    "transferencia_saida",
    "transferencia_entrada",
    "perda_transito",
    "estorno",
];

/// Campos que um erro da API pode apontar (destacados na tela em vez do aviso).
const CAMPOS: &[&str] = &[
    "de",
    "ate",
    "tipo",
    "dias",
    "produto_id",
    "serie",
    "entidade",
];

/// Espaco entre colunas e margens da linha (os mesmos de `TabelaRelatorio`).
const ESPACO: f32 = 16.0;
const MARGENS: f32 = 34.0;

/// Relatorio escolhido; `seq` muda a cada previa, troca de relatorio ou saida da tela e
/// descarta respostas atrasadas.
#[derive(Default)]
pub(crate) struct Consulta {
    tipo: Option<TipoRelatorio>,
    seq: u64,
}

/// Campos de filtro como estao na tela.
pub struct Campos<'a> {
    pub todas: bool,
    pub de: &'a str,
    pub ate: &'a str,
    pub dias: &'a str,
    pub serie: &'a str,
    pub tipo_mov: i32,
    pub entidade: i32,
    pub produto: Option<Uuid>,
}

/// Opcao `i` de uma lista de codigos ("" = sem filtro).
fn opcao(lista: &[&str], i: i32) -> Option<String> {
    usize::try_from(i)
        .ok()
        .and_then(|i| lista.get(i))
        .filter(|c| !c.is_empty())
        .map(|c| (*c).to_owned())
}

/// Filtro do relatorio validado como a API valida; `Err((campo, chave))` destaca o campo.
pub fn filtro(
    tipo: TipoRelatorio,
    c: &Campos,
) -> Result<FiltroRelatorio, (&'static str, &'static str)> {
    let mut f = FiltroRelatorio::default();
    match tipo {
        TipoRelatorio::PosicaoEstoque => f.todas = c.todas.then_some(true),
        TipoRelatorio::Movimentacoes | TipoRelatorio::Auditoria => {
            let data = |campo, texto: &str| match texto.trim() {
                "" => Err((campo, "OBRIGATORIO")),
                t => data_de_texto(t).ok_or((campo, "DATA_INVALIDA")),
            };
            f.de = Some(data("de", c.de)?);
            f.ate = Some(data("ate", c.ate)?);
            match f.periodo(true) {
                Ok(_) => {}
                Err("ate") => return Err(("ate", "PERIODO_INVALIDO")),
                Err(_) => return Err(("de", "PERIODO_LONGO")),
            }
            if tipo == TipoRelatorio::Movimentacoes {
                f.tipo = opcao(&TIPOS_MOV, c.tipo_mov);
            } else {
                f.entidade = opcao(&ENTIDADES, c.entidade);
            }
        }
        TipoRelatorio::Vencendo => {
            let dias = c.dias.trim().parse::<u16>().ok();
            f.dias = Some(
                dias.filter(|d| (1..=365).contains(d))
                    .ok_or(("dias", "DIAS_INVALIDOS"))?,
            );
        }
        TipoRelatorio::HistoricoProduto => {
            f.produto_id = Some(c.produto.ok_or(("produto_id", "OBRIGATORIO"))?);
            let serie = c.serie.trim();
            f.serie = (!serie.is_empty()).then(|| serie.to_owned());
        }
        TipoRelatorio::AbaixoMinimo | TipoRelatorio::RankingFornecedores => {}
    }
    Ok(f)
}

/// Largura minima de cada coluna (px logicos) pelo texto mais longo da previa, rotulo incluso.
#[must_use]
pub fn larguras(t: &Tabela) -> Vec<f32> {
    t.colunas
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let maior = t
                .linhas
                .iter()
                .filter_map(|l| l.get(i))
                .chain([&c.rotulo])
                .map(|s| s.chars().count())
                .max()
                .unwrap_or_default();
            // ~7,5 px por caractere a 13 px; textos muito longos ficam cortados com "…".
            (f32::from(u16::try_from(maior).unwrap_or(u16::MAX)) * 7.5 + 4.0).clamp(48.0, 320.0)
        })
        .collect()
}

fn indice(t: TipoRelatorio) -> i32 {
    TIPOS
        .iter()
        .position(|x| *x == t)
        .and_then(|i| i32::try_from(i).ok())
        .unwrap_or(-1)
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<RelatoriosUi>();
    g.on_selecionar(s.com(|s, j, i: i32| {
        let tipo = usize::try_from(i).ok().and_then(|i| TIPOS.get(i)).copied();
        escolher(s, j, tipo);
    }));
    let gerar = s.com(|s, j, ()| gerar(s, j));
    g.on_gerar(move || gerar(()));
    g.on_exportar(s.com(|s, j, formato: i32| exportar(s, j, formato)));
}

/// Entrada na tela ou troca de filial: refaz a lista e mantem o relatorio escolhido se ainda
/// estiver nela. A previa anterior some.
pub(crate) fn carregar(s: &Shell, j: &AppWindow) {
    let g = j.global::<RelatoriosUi>();
    let (tipos, pode_todas, sem_filial, atual) = {
        let e = s.estado.borrow();
        let Some(sessao) = &e.sessao else { return };
        (
            relatorios_disponiveis(sessao),
            pode_todas_filiais(sessao),
            sessao.filial_ativa.is_none(),
            e.relatorios.tipo,
        )
    };
    g.set_tipos(modelo(tipos.iter().map(|t| indice(*t)).collect()));
    g.set_pode_todas(pode_todas);
    g.set_todas_fixo(sem_filial);
    g.set_todas(sem_filial);
    let tipo = atual
        .filter(|t| tipos.contains(t))
        .or_else(|| tipos.first().copied());
    escolher(s, j, tipo);
}

fn escolher(s: &Shell, j: &AppWindow, tipo: Option<TipoRelatorio>) {
    esquecer(s, j);
    j.global::<ErroCampo>().set_campo(SharedString::new());
    s.estado.borrow_mut().relatorios.tipo = tipo;
    j.global::<RelatoriosUi>().set_tipo(tipo.map_or(-1, indice));
    if tipo == Some(TipoRelatorio::HistoricoProduto) {
        itens::nova_busca(s, j);
    }
}

/// Descarta a previa (e respostas pendentes): saida da tela, troca de relatorio ou de filial.
pub(crate) fn esquecer(s: &Shell, j: &AppWindow) {
    s.estado.borrow_mut().relatorios.seq += 1;
    limpar_previa(j);
}

/// Relatorio e filtro da tela; erro de validacao fica no campo.
fn preparar(s: &Shell, j: &AppWindow) -> Option<(TipoRelatorio, FiltroRelatorio)> {
    j.global::<ErroCampo>().set_campo(SharedString::new());
    let tipo = s.estado.borrow().relatorios.tipo?;
    let g = j.global::<RelatoriosUi>();
    let produto = usize::try_from(j.global::<ItensUi>().get_produto())
        .ok()
        .and_then(|i| s.estado.borrow().itens.resultados.get(i).map(|p| p.id));
    let (de, ate, dias, serie) = (g.get_de(), g.get_ate(), g.get_dias(), g.get_serie());
    let campos = Campos {
        todas: g.get_todas(),
        de: &de,
        ate: &ate,
        dias: &dias,
        serie: &serie,
        tipo_mov: g.get_tipo_mov(),
        entidade: g.get_entidade(),
        produto,
    };
    match filtro(tipo, &campos) {
        Ok(f) => Some((tipo, f)),
        Err((campo, chave)) => {
            erro_campo(j, campo, chave);
            None
        }
    }
}

fn gerar(s: &Shell, j: &AppWindow) {
    if j.get_ocupado() {
        return;
    }
    let Some((tipo, f)) = preparar(s, j) else {
        return;
    };
    let (cliente, seq) = {
        let mut e = s.estado.borrow_mut();
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.relatorios.seq += 1;
        (cliente, e.relatorios.seq)
    };
    limpar_previa(j);
    j.global::<RelatoriosUi>().set_gerando(true);
    s.enviar(
        CAMPOS,
        async move { Ok(cliente.relatorio(tipo, &f).await) },
        move |s, j, r| {
            if s.estado.borrow().relatorios.seq != seq {
                return; // saiu da tela, trocou de relatorio ou de filial
            }
            j.global::<RelatoriosUi>().set_gerando(false);
            match r {
                Ok(t) => mostrar(j, &t),
                Err(e) => s.erro_de_envio(j, &e, CAMPOS),
            }
        },
    );
}

/// Baixa o arquivo (a API audita) e grava onde o usuario escolher, com o nome da API.
fn exportar(s: &Shell, j: &AppWindow, formato: i32) {
    if j.get_ocupado() {
        return;
    }
    let Some((tipo, mut f)) = preparar(s, j) else {
        return;
    };
    f.formato = if formato == 1 {
        FormatoRelatorio::Pdf
    } else {
        FormatoRelatorio::Csv
    };
    let (Some(cliente), arquivos) = ({
        let e = s.estado.borrow();
        (e.cliente_sessao(), e.arquivos.clone())
    }) else {
        return;
    };
    s.enviar(
        CAMPOS,
        async move {
            let (nome, bytes) = cliente.exportar_relatorio(tipo, &f).await?;
            tokio::task::spawn_blocking(move || {
                let Some(destino) = arquivos.salvar_como(&nome_para_salvar(&nome)) else {
                    return Ok(false);
                };
                // shortcut: grava direto no destino (falha no meio deixa arquivo parcial), gravar
                // em temporario e renomear se aparecer arquivo grande ou disco instavel.
                std::fs::write(destino, bytes)
                    .map(|()| true)
                    .map_err(|_| ErroCliente::Arquivo)
            })
            .await
            .map_err(|_| ErroCliente::Arquivo)?
        },
        |_, j, salvo| {
            if salvo {
                j.set_aviso("RELATORIO_EXPORTADO".into());
            }
        },
    );
}

fn mostrar(j: &AppWindow, t: &Tabela) {
    let g = j.global::<RelatoriosUi>();
    let larguras = larguras(t);
    let colunas: Vec<ColunaRelatorio> = t
        .colunas
        .iter()
        .zip(&larguras)
        .map(|(c, &largura)| ColunaRelatorio {
            codigo: c.codigo.as_str().into(),
            rotulo: c.rotulo.as_str().into(),
            direita: c.alinhamento == Alinhamento::Direita,
            largura,
        })
        .collect();
    let linhas: Vec<LinhaRelatorio> = t
        .linhas
        .iter()
        .map(|l| LinhaRelatorio {
            celulas: modelo(l.iter().map(|c| c.as_str().into()).collect()),
            rotulo: t
                .colunas
                .iter()
                .zip(l)
                .map(|(c, v)| format!("{}: {v}", c.rotulo))
                .collect::<Vec<_>>()
                .join("; ")
                .into(),
        })
        .collect();
    let espacos = ESPACO * f32::from(u16::try_from(larguras.len().saturating_sub(1)).unwrap_or(0));
    g.set_largura_total(larguras.iter().sum::<f32>() + espacos + MARGENS);
    g.set_total_linhas(i32::try_from(t.total_linhas).unwrap_or(i32::MAX));
    g.set_total_texto(decimal_para_texto(Decimal::from(t.total_linhas), 0).into());
    g.set_mostradas_texto(decimal_para_texto(Decimal::from(t.linhas.len()), 0).into());
    // shortcut: filtros e totais vem em pt-BR da API (como nos arquivos); traduzir pelos
    // codigos quando houver segundo idioma nos relatorios.
    let filtros: Vec<String> = t
        .filtros
        .iter()
        .map(|p| format!("{}: {}", p.rotulo, p.valor))
        .collect();
    g.set_filtros(filtros.join(" · ").into());
    g.set_totais(modelo(
        t.totais
            .iter()
            .map(|p| ParRelatorio {
                rotulo: p.rotulo.as_str().into(),
                valor: p.valor.as_str().into(),
            })
            .collect(),
    ));
    g.set_colunas(modelo(colunas));
    g.set_linhas(modelo(linhas));
    g.set_tem_previa(true);
}

/// Solta a previa (as linhas podem ser muitas: nao ficam na memoria fora da tela).
fn limpar_previa(j: &AppWindow) {
    let g = j.global::<RelatoriosUi>();
    g.set_tem_previa(false);
    g.set_gerando(false);
    g.set_largura_total(0.0);
    g.set_colunas(modelo(Vec::new()));
    g.set_linhas(modelo(Vec::new()));
    g.set_totais(modelo(Vec::new()));
    g.set_filtros(SharedString::new());
}

/// Fim de sessao: previa, lista e filtros.
pub(crate) fn limpar(j: &AppWindow) {
    limpar_previa(j);
    let g = j.global::<RelatoriosUi>();
    g.set_tipos(modelo(Vec::new()));
    g.set_tipo(-1);
    g.set_todas(false);
    g.set_de(SharedString::new());
    g.set_ate(SharedString::new());
    g.set_dias("30".into());
    g.set_serie(SharedString::new());
    g.set_tipo_mov(0);
    g.set_entidade(0);
}

#[cfg(test)]
mod testes {
    use super::*;
    use dominio::relatorios::Coluna;

    fn campos<'a>() -> Campos<'a> {
        Campos {
            todas: false,
            de: "01/12/2026",
            ate: "16/12/2026",
            dias: "30",
            serie: "",
            tipo_mov: 0,
            entidade: 0,
            produto: None,
        }
    }

    #[test]
    fn filtro_de_periodo_aponta_o_campo() {
        use TipoRelatorio::Movimentacoes as M;
        let f = filtro(M, &campos()).unwrap();
        assert_eq!(f.de, data_de_texto("01/12/2026"));
        assert_eq!((f.tipo, f.todas), (None, None));
        let com = |de, ate| {
            filtro(
                M,
                &Campos {
                    de,
                    ate,
                    ..campos()
                },
            )
            .unwrap_err()
        };
        assert_eq!(com("", "16/12/2026"), ("de", "OBRIGATORIO"));
        assert_eq!(com("01/12/2026", " "), ("ate", "OBRIGATORIO"));
        assert_eq!(com("31/02/2026", "16/12/2026"), ("de", "DATA_INVALIDA"));
        assert_eq!(com("02/12/2026", "01/12/2026"), ("ate", "PERIODO_INVALIDO"));
        assert_eq!(com("01/01/2025", "02/01/2026"), ("de", "PERIODO_LONGO"));
        // 366 dias contando os dois extremos: aceito.
        assert!(
            filtro(
                M,
                &Campos {
                    de: "01/01/2024",
                    ate: "31/12/2024",
                    ..campos()
                }
            )
            .is_ok()
        );
        let f = filtro(
            M,
            &Campos {
                tipo_mov: 7,
                ..campos()
            },
        )
        .unwrap();
        assert_eq!(f.tipo.as_deref(), Some("estorno"));
        let f = filtro(
            TipoRelatorio::Auditoria,
            &Campos {
                entidade: 19,
                ..campos()
            },
        )
        .unwrap();
        assert_eq!(f.entidade.as_deref(), Some("relatorio"));
    }

    #[test]
    fn filtro_por_tipo() {
        let f = filtro(
            TipoRelatorio::PosicaoEstoque,
            &Campos {
                todas: true,
                ..campos()
            },
        );
        assert_eq!(f.unwrap().todas, Some(true));
        assert_eq!(
            filtro(TipoRelatorio::PosicaoEstoque, &campos())
                .unwrap()
                .todas,
            None
        );
        for (dias, ok) in [
            ("30", true),
            (" 365 ", true),
            ("0", false),
            ("366", false),
            ("x", false),
        ] {
            let f = filtro(TipoRelatorio::Vencendo, &Campos { dias, ..campos() });
            assert_eq!(f.is_ok(), ok, "{dias}");
        }
        assert_eq!(
            filtro(TipoRelatorio::HistoricoProduto, &campos()).unwrap_err(),
            ("produto_id", "OBRIGATORIO")
        );
        let id = Uuid::nil();
        let f = filtro(
            TipoRelatorio::HistoricoProduto,
            &Campos {
                produto: Some(id),
                serie: " SN-1 ",
                ..campos()
            },
        )
        .unwrap();
        assert_eq!((f.produto_id, f.serie.as_deref()), (Some(id), Some("SN-1")));
        // Sem periodo: datas da tela nao vao.
        assert_eq!(
            filtro(TipoRelatorio::AbaixoMinimo, &campos()).unwrap().de,
            None
        );
    }

    #[test]
    fn larguras_pelo_texto_mais_longo() {
        let coluna = |rotulo: &str| Coluna {
            codigo: "x".into(),
            rotulo: rotulo.into(),
            alinhamento: Alinhamento::Esquerda,
        };
        let t = Tabela {
            tipo: TipoRelatorio::PosicaoEstoque,
            titulo: String::new(),
            filtros: vec![],
            colunas: vec![coluna("Código"), coluna("Descrição"), coluna("Q")],
            linhas: vec![vec!["P-1".into(), "x".repeat(200), "1".into()]],
            totais: vec![],
            total_linhas: 1,
        };
        // "Código" (6) > "P-1"; texto enorme para no teto; coluna curta no piso.
        assert_eq!(larguras(&t), [49.0, 320.0, 48.0]);
    }
}
