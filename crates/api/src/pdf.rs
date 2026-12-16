//! PDF dos relatorios escrito a mao, sem dependencia: A4 paisagem, fontes padrao do PDF
//! (Helvetica e Helvetica-Bold, nao embutidas) com `WinAnsiEncoding`, que cobre o
//! portugues e o euro. Caractere sem glifo em `WinAnsi` (emoji, controle) vira `?`.
//!
//! Larguras: tabela AFM da Helvetica para ASCII; acima de ASCII usa um teto por faixa
//! (nunca menor que a largura real), entao o corte com "…" pode sobrar um pouco de espaco.
use chrono::{DateTime, FixedOffset, Utc};
use dominio::relatorios::{Alinhamento, Tabela};

const LARGURA: f32 = 842.0;
const ALTURA: f32 = 595.0;
const MARGEM: f32 = 36.0;
const CORPO: f32 = 8.0;
const ENTRELINHA: f32 = 11.0;
/// Espaco entre colunas.
const ESPACO: f32 = 6.0;
const RETICENCIAS: u8 = 0x85;

/// Larguras AFM (1/1000 do corpo) de `' '` a `'~'`.
const NORMAL: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, //
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, //
    278, 278, 584, 584, 584, 556, 1015, //
    667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667,
    611, 722, 667, 944, 667, 667, 611, //
    278, 278, 278, 469, 556, 333, //
    556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500,
    278, 556, 500, 722, 500, 500, 500, //
    334, 260, 334, 584,
];
const NEGRITO: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, //
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, //
    333, 333, 584, 584, 584, 611, 975, //
    722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667,
    611, 722, 667, 944, 667, 667, 611, //
    333, 278, 333, 584, 556, 333, //
    556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556,
    333, 611, 556, 778, 556, 556, 500, //
    389, 280, 389, 584,
];

#[derive(Clone, Copy)]
enum Fonte {
    Normal,
    Negrito,
}

/// Hora de Brasilia.
// shortcut: UTC-3 fixo (o Brasil nao tem horario de verao desde 2019); usar o fuso da empresa quando houver.
#[must_use]
pub fn brasil(t: DateTime<Utc>) -> DateTime<FixedOffset> {
    t.with_timezone(&FixedOffset::west_opt(3 * 3600).expect("offset valido"))
}

/// Byte `WinAnsi` do caractere; `?` quando nao ha glifo.
fn winansi(c: char) -> u8 {
    match u32::from(c) {
        // ASCII imprimivel e Latin-1 coincidem com WinAnsi.
        v @ (0x20..=0x7E | 0xA0..=0xFF) => u8::try_from(v).unwrap_or(b'?'),
        _ => match c {
            '€' => 0x80,
            '‚' => 0x82,
            'ƒ' => 0x83,
            '„' => 0x84,
            '…' => 0x85,
            '†' => 0x86,
            '‡' => 0x87,
            'ˆ' => 0x88,
            '‰' => 0x89,
            'Š' => 0x8A,
            '‹' => 0x8B,
            'Œ' => 0x8C,
            'Ž' => 0x8E,
            '\u{2018}' => 0x91,
            '\u{2019}' => 0x92,
            '\u{201C}' => 0x93,
            '\u{201D}' => 0x94,
            '•' => 0x95,
            '–' => 0x96,
            '—' => 0x97,
            '˜' => 0x98,
            '™' => 0x99,
            'š' => 0x9A,
            '›' => 0x9B,
            'œ' => 0x9C,
            'ž' => 0x9E,
            'Ÿ' => 0x9F,
            _ => b'?',
        },
    }
}

fn codificar(s: &str) -> Vec<u8> {
    s.chars().map(winansi).collect()
}

fn largura_byte(byte: u8, fonte: Fonte) -> u16 {
    let tabela = match fonte {
        Fonte::Normal => &NORMAL,
        Fonte::Negrito => &NEGRITO,
    };
    match byte {
        0x20..=0x7E => tabela[usize::from(byte - 0x20)],
        0x80..=0x9F | 0xC6 => 1000,
        0xA0..=0xBF => 834,
        0xC0..=0xDF => 778,
        0xE6 => 889,
        _ => 611,
    }
}

fn largura(bytes: &[u8], fonte: Fonte, corpo: f32) -> f32 {
    let milesimos: u32 = bytes
        .iter()
        .map(|&byte| u32::from(largura_byte(byte, fonte)))
        .sum();
    #[expect(clippy::cast_precision_loss, reason = "larguras pequenas")]
    let milesimos = milesimos as f32;
    milesimos * corpo / 1000.0
}

/// Texto codificado que cabe em `max`; o que passa e cortado e ganha "…".
fn cortar(texto: &str, fonte: Fonte, corpo: f32, max: f32) -> Vec<u8> {
    let bytes = codificar(texto);
    // Folga para o arredondamento de `w - ESPACO` na celula de largura natural.
    if largura(&bytes, fonte, corpo) <= max + 0.01 {
        return bytes;
    }
    let mut resto = max - largura(&[RETICENCIAS], fonte, corpo);
    let mut cortado = Vec::with_capacity(bytes.len());
    for byte in bytes {
        let medida = largura(&[byte], fonte, corpo);
        if medida > resto {
            break;
        }
        resto -= medida;
        cortado.push(byte);
    }
    cortado.push(RETICENCIAS);
    cortado
}

/// Escreve `bytes` (`WinAnsi`) em `(x, y)`, escapando `( ) \`.
fn texto(conteudo: &mut Vec<u8>, fonte: Fonte, corpo: f32, x: f32, y: f32, bytes: &[u8]) {
    let nome = match fonte {
        Fonte::Normal => "F1",
        Fonte::Negrito => "F2",
    };
    conteudo.extend_from_slice(format!("BT /{nome} {corpo} Tf {x:.2} {y:.2} Td (").as_bytes());
    for &byte in bytes {
        if matches!(byte, b'(' | b')' | b'\\') {
            conteudo.push(b'\\');
        }
        conteudo.push(byte);
    }
    conteudo.extend_from_slice(b") Tj ET\n");
}

/// Texto alinhado na celula que comeca em `x` com `largura_celula`, cortado para caber.
fn celula(
    conteudo: &mut Vec<u8>,
    fonte: Fonte,
    valor: &str,
    (x, y): (f32, f32),
    largura_celula: f32,
    alinhamento: Alinhamento,
) {
    let util = largura_celula - ESPACO;
    let bytes = cortar(valor, fonte, CORPO, util);
    let x = match alinhamento {
        Alinhamento::Esquerda => x,
        Alinhamento::Direita => x + util - largura(&bytes, fonte, CORPO),
    };
    texto(conteudo, fonte, CORPO, x, y, &bytes);
}

/// Largura de cada coluna: a natural, e se nao couber, um teto comum as mais largas.
fn larguras(tabela: &Tabela, util: f32) -> Vec<f32> {
    let natural: Vec<f32> = tabela
        .colunas
        .iter()
        .enumerate()
        .map(|(i, col)| {
            let celulas = tabela
                .linhas
                .iter()
                .filter_map(|linha| linha.get(i))
                .map(|valor| largura(&codificar(valor), Fonte::Normal, CORPO))
                .fold(0.0, f32::max);
            largura(&codificar(&col.rotulo), Fonte::Negrito, CORPO).max(celulas) + ESPACO
        })
        .collect();
    let mut ordem = natural.clone();
    ordem.sort_by(f32::total_cmp);
    let mut resto = util;
    let mut teto = f32::INFINITY;
    for (k, &medida) in ordem.iter().enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "poucas colunas")]
        let parte = resto / (ordem.len() - k) as f32;
        if medida > parte {
            teto = parte;
            break;
        }
        resto -= medida;
    }
    natural.into_iter().map(|medida| medida.min(teto)).collect()
}

/// Cabecalho de toda pagina: textos ja prontos e as larguras das colunas.
struct Cabecalho<'a> {
    tabela: &'a Tabela,
    empresa: &'a str,
    filtros: String,
    gerado: String,
    larguras: Vec<f32>,
}

impl Cabecalho<'_> {
    /// Pagina nova com o cabecalho do relatorio e o da tabela; devolve o `y` da primeira linha.
    fn pagina(&self) -> (Vec<u8>, f32) {
        let util = LARGURA - 2.0 * MARGEM;
        let mut conteudo = Vec::new();
        let mut y = ALTURA - MARGEM - 14.0;
        let empresa = cortar(self.empresa, Fonte::Negrito, 14.0, util);
        texto(&mut conteudo, Fonte::Negrito, 14.0, MARGEM, y, &empresa);
        y -= 18.0;
        let titulo = cortar(&self.tabela.titulo, Fonte::Negrito, 12.0, util);
        texto(&mut conteudo, Fonte::Negrito, 12.0, MARGEM, y, &titulo);
        for linha in [&self.filtros, &self.gerado] {
            if !linha.is_empty() {
                y -= 13.0;
                let bytes = cortar(linha, Fonte::Normal, 9.0, util);
                texto(&mut conteudo, Fonte::Normal, 9.0, MARGEM, y, &bytes);
            }
        }
        y -= 20.0;
        let mut x = MARGEM;
        for (col, &medida) in self.tabela.colunas.iter().zip(&self.larguras) {
            let (rotulo, alinhamento) = (&col.rotulo, col.alinhamento);
            celula(
                &mut conteudo,
                Fonte::Negrito,
                rotulo,
                (x, y),
                medida,
                alinhamento,
            );
            x += medida;
        }
        let base = y - 3.0;
        let fim = MARGEM + util;
        conteudo.extend_from_slice(
            format!("0.5 w {MARGEM:.2} {base:.2} m {fim:.2} {base:.2} l S\n").as_bytes(),
        );
        (conteudo, y - ENTRELINHA - 2.0)
    }
}

/// Arquivo PDF com objetos 1 catalogo, 2 paginas, 3 e 4 fontes, depois pagina e conteudo.
fn arquivo(paginas: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut posicoes = Vec::new();
    let mut objeto = |out: &mut Vec<u8>, corpo: &[u8]| {
        posicoes.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", posicoes.len()).as_bytes());
        out.extend_from_slice(corpo);
        out.extend_from_slice(b"\nendobj\n");
    };
    objeto(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    let filhas: Vec<String> = (0..paginas.len())
        .map(|k| format!("{} 0 R", 5 + 2 * k))
        .collect();
    objeto(
        &mut out,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} /MediaBox [0 0 {LARGURA} {ALTURA}] >>",
            filhas.join(" "),
            paginas.len()
        )
        .as_bytes(),
    );
    for nome in ["Helvetica", "Helvetica-Bold"] {
        objeto(
            &mut out,
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{nome} /Encoding /WinAnsiEncoding >>"
            )
            .as_bytes(),
        );
    }
    for (k, conteudo) in paginas.iter().enumerate() {
        objeto(
            &mut out,
            format!(
                "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> \
                 /Contents {} 0 R >>",
                6 + 2 * k
            )
            .as_bytes(),
        );
        let mut fluxo = format!("<< /Length {} >>\nstream\n", conteudo.len()).into_bytes();
        fluxo.extend_from_slice(conteudo);
        fluxo.extend_from_slice(b"\nendstream");
        objeto(&mut out, &fluxo);
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", posicoes.len() + 1).as_bytes(),
    );
    for posicao in &posicoes {
        out.extend_from_slice(format!("{posicao:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            posicoes.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// Relatorio em PDF: cabecalho (empresa, titulo, filtros, quem gerou e quando) e o da tabela
/// em toda pagina, colunas numericas a direita, totais no fim e "Pagina N de M" no rodape.
#[must_use]
pub fn pdf(t: &Tabela, empresa: &str, gerado_por: &str, gerado_em: DateTime<Utc>) -> Vec<u8> {
    let filtros: Vec<String> = t
        .filtros
        .iter()
        .map(|par| format!("{}: {}", par.rotulo, par.valor))
        .collect();
    let cab = Cabecalho {
        tabela: t,
        empresa,
        filtros: filtros.join("    "),
        gerado: format!(
            "Gerado em {} (horário de Brasília) por {gerado_por}",
            brasil(gerado_em).format("%d/%m/%Y %H:%M")
        ),
        larguras: larguras(t, LARGURA - 2.0 * MARGEM),
    };
    let mut paginas = Vec::new();
    let (mut conteudo, mut y) = cab.pagina();
    let mut quebra = |conteudo: &mut Vec<u8>, y: &mut f32| {
        if *y < MARGEM {
            paginas.push(std::mem::take(conteudo));
            (*conteudo, *y) = cab.pagina();
        }
    };
    for linha in &t.linhas {
        quebra(&mut conteudo, &mut y);
        let mut x = MARGEM;
        for ((col, &medida), valor) in t.colunas.iter().zip(&cab.larguras).zip(linha) {
            let alinhamento = col.alinhamento;
            celula(
                &mut conteudo,
                Fonte::Normal,
                valor,
                (x, y),
                medida,
                alinhamento,
            );
            x += medida;
        }
        y -= ENTRELINHA;
    }
    if t.linhas.is_empty() {
        texto(
            &mut conteudo,
            Fonte::Normal,
            CORPO,
            MARGEM,
            y,
            b"Nenhum registro.",
        );
        y -= ENTRELINHA;
    }
    for total in &t.totais {
        quebra(&mut conteudo, &mut y);
        let linha = format!("{}: {}", total.rotulo, total.valor);
        let bytes = cortar(&linha, Fonte::Negrito, CORPO, LARGURA - 2.0 * MARGEM);
        texto(&mut conteudo, Fonte::Negrito, CORPO, MARGEM, y, &bytes);
        y -= ENTRELINHA;
    }
    paginas.push(conteudo);
    let total = paginas.len();
    for (k, pagina) in paginas.iter_mut().enumerate() {
        let bytes = codificar(&format!("Página {} de {total}", k + 1));
        let x = LARGURA - MARGEM - largura(&bytes, Fonte::Normal, CORPO);
        texto(pagina, Fonte::Normal, CORPO, x, MARGEM - 16.0, &bytes);
    }
    arquivo(&paginas)
}

#[cfg(test)]
mod testes {
    use dominio::relatorios::{Coluna, Par, TipoRelatorio};

    use super::*;

    fn tabela(linhas: Vec<Vec<String>>) -> Tabela {
        let coluna = |codigo: &str, alinhamento| Coluna {
            codigo: codigo.to_owned(),
            rotulo: codigo.to_owned(),
            alinhamento,
        };
        Tabela {
            tipo: TipoRelatorio::PosicaoEstoque,
            titulo: "Posição".to_owned(),
            filtros: vec![Par {
                rotulo: "Filial".to_owned(),
                valor: "Matriz".to_owned(),
            }],
            colunas: vec![
                coluna("descricao", Alinhamento::Esquerda),
                coluna("valor", Alinhamento::Direita),
            ],
            total_linhas: 0,
            linhas,
            totais: vec![Par {
                rotulo: "Total".to_owned(),
                valor: "1,00".to_owned(),
            }],
        }
    }

    fn contem(b: &[u8], agulha: &[u8]) -> bool {
        b.windows(agulha.len()).any(|w| w == agulha)
    }

    #[test]
    fn winansi_e_fallback() {
        assert_eq!(codificar("çãÉ€…"), b"\xE7\xE3\xC9\x80\x85");
        assert_eq!(codificar("😀\n\u{7f}\u{90}中"), b"?????");
    }

    #[test]
    fn escapa_parenteses_e_barra() {
        let mut c = Vec::new();
        texto(&mut c, Fonte::Normal, 8.0, 0.0, 0.0, b"a(b)c\\");
        assert_eq!(c, b"BT /F1 8 Tf 0.00 0.00 Td (a\\(b\\)c\\\\) Tj ET\n");
    }

    #[test]
    fn corta_com_reticencias() {
        // "iiii" mede 4 * 222 * 10 / 1000 = 8,88 pt.
        assert_eq!(cortar("iiii", Fonte::Normal, 10.0, 8.88), b"iiii");
        let b = cortar("iiiiii", Fonte::Normal, 10.0, 12.5);
        assert_eq!(b, b"i\x85");
        assert!(largura(&b, Fonte::Normal, 10.0) <= 12.5);
        // Espaco menor que as reticencias: so elas, sem panico.
        assert_eq!(cortar("abc", Fonte::Normal, 10.0, 1.0), b"\x85");
    }

    #[test]
    fn colunas_cabem_na_pagina() {
        let longo = "x".repeat(500);
        let t = tabela(vec![vec![longo.clone(), longo]]);
        let w = larguras(&t, 770.0);
        assert!((w.iter().sum::<f32>() - 770.0).abs() < 0.01, "{w:?}");
        // Colunas estreitas ficam com a largura natural.
        let t = tabela(vec![vec!["a".to_owned(), "1".to_owned()]]);
        assert!(larguras(&t, 770.0).iter().sum::<f32>() < 100.0);
    }

    #[test]
    fn paginas_e_rodape() {
        let linhas = (0..300)
            .map(|i| vec![format!("Item {i}"), "1,00".to_owned()])
            .collect();
        let b = pdf(&tabela(linhas), "Empresa", "a@x.com", Utc::now());
        assert!(
            contem(&b, b"(P\xE1gina 1 de 8)"),
            "{}",
            String::from_utf8_lossy(&b)
        );
        assert!(contem(&b, b"(P\xE1gina 8 de 8)"));
        assert!(contem(&b, b"/Count 8 "));
        assert!(contem(&b, b"(Total: 1,00)"));
    }

    #[test]
    fn tabela_vazia_e_celulas_faltando() {
        let b = pdf(&tabela(vec![]), "", "", Utc::now());
        assert!(contem(&b, b"(Nenhum registro.)"));
        // Linha com menos ou mais celulas que colunas nao quebra.
        let b = pdf(
            &tabela(vec![vec![], vec!["a".into(), "b".into(), "c".into()]]),
            "E",
            "u",
            Utc::now(),
        );
        assert!(b.ends_with(b"%%EOF\n"));
    }

    #[test]
    fn gerado_em_hora_de_brasilia() {
        let t = DateTime::parse_from_rfc3339("2026-12-16T02:30:00Z")
            .unwrap()
            .to_utc();
        let b = pdf(&tabela(vec![]), "E", "a@x.com", t);
        assert!(contem(
            &b,
            b"(Gerado em 15/12/2026 23:30 \\(hor\xE1rio de Bras\xEDlia\\) por a@x.com)"
        ));
    }
}
