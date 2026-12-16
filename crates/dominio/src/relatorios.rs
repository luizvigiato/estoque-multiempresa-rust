//! Relatorios: tabela generica (previa JSON, CSV e PDF) e contagens do painel.
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Teto de linhas de um relatorio; acima disso a API recusa (`RELATORIO_GRANDE_DEMAIS`).
pub const LIMITE_LINHAS: usize = 10_000;
/// Linhas devolvidas na previa JSON (o total vem em `Tabela::total_linhas`).
pub const LINHAS_PREVIA: usize = 200;
/// Maior periodo aceito, em dias, contando `de` e `ate`.
const MAX_DIAS_PERIODO: i64 = 366;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TipoRelatorio {
    PosicaoEstoque,
    Movimentacoes,
    AbaixoMinimo,
    Vencendo,
    HistoricoProduto,
    RankingFornecedores,
    Auditoria,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FormatoRelatorio {
    #[default]
    Json,
    Csv,
    Pdf,
}

/// Filtros de `GET /relatorios/{tipo}` (query string). Cada relatorio usa os que lhe cabem.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema, utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct FiltroRelatorio {
    #[serde(default)]
    pub formato: FormatoRelatorio,
    /// Posicao de estoque: todas as filiais permitidas em vez da ativa.
    pub todas: Option<bool>,
    /// Inclusivo.
    pub de: Option<NaiveDate>,
    /// Inclusivo.
    pub ate: Option<NaiveDate>,
    /// Movimentacoes: tipo de movimento.
    pub tipo: Option<String>,
    /// Vencendo: janela em dias (1-365, padrao 30).
    pub dias: Option<u16>,
    pub produto_id: Option<Uuid>,
    pub serie: Option<String>,
    /// Auditoria: entidade.
    pub entidade: Option<String>,
    /// Auditoria: usuario.
    pub usuario_id: Option<Uuid>,
}

impl FiltroRelatorio {
    /// Periodo `[de, ate]` validado; `Err` traz o campo com problema.
    /// Sem nenhuma data e `obrigatorio == false` devolve `Ok(None)`.
    pub fn periodo(
        &self,
        obrigatorio: bool,
    ) -> Result<Option<(NaiveDate, NaiveDate)>, &'static str> {
        let (de, ate) = match (self.de, self.ate) {
            (None, None) if !obrigatorio => return Ok(None),
            (None, _) => return Err("de"),
            (_, None) => return Err("ate"),
            (Some(de), Some(ate)) => (de, ate),
        };
        if ate < de {
            return Err("ate");
        }
        if (ate - de).num_days() + 1 > MAX_DIAS_PERIODO {
            return Err("de");
        }
        Ok(Some((de, ate)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Alinhamento {
    Esquerda,
    Direita,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Coluna {
    /// Codigo estavel (ex. "quantidade"); o app traduz a partir dele.
    pub codigo: String,
    /// Rotulo em pt-BR para CSV/PDF.
    pub rotulo: String,
    pub alinhamento: Alinhamento,
}

/// Par rotulo/valor (filtros aplicados e totais), ja formatado em pt-BR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Par {
    pub rotulo: String,
    pub valor: String,
}

/// Relatorio pronto para exibir ou exportar: celulas ja formatadas em pt-BR.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Tabela {
    pub tipo: TipoRelatorio,
    pub titulo: String,
    pub filtros: Vec<Par>,
    pub colunas: Vec<Coluna>,
    pub linhas: Vec<Vec<String>>,
    pub totais: Vec<Par>,
    /// Total de linhas do relatorio (a previa pode trazer menos em `linhas`).
    pub total_linhas: i64,
}

/// Celula CSV: neutraliza formula (`'` na frente) e poe aspas quando preciso.
#[must_use]
pub fn celula_csv(s: &str) -> String {
    let mut v = String::with_capacity(s.len() + 3);
    // Planilhas executam celulas que comecam com estes caracteres (injecao de formula).
    // Numero negativo pt-BR puro ("-1.234,50") fica como esta para o Excel ler como numero.
    let negativo = s.strip_prefix('-').is_some_and(|r| {
        !r.is_empty()
            && r.chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
    });
    if !negativo && s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        v.push('\'');
    }
    v.push_str(s);
    if v.contains([';', '"', '\n', '\r']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v
    }
}

/// CSV para Excel pt-BR: UTF-8 com BOM, `;` e CRLF. Cabecalho com os rotulos.
pub fn csv(t: &Tabela) -> Vec<u8> {
    let mut s = String::from("\u{feff}");
    let cabecalho = t.colunas.iter().map(|c| c.rotulo.as_str());
    for linha in std::iter::once(cabecalho.collect::<Vec<_>>()).chain(
        t.linhas
            .iter()
            .map(|l| l.iter().map(String::as_str).collect()),
    ) {
        let celulas: Vec<String> = linha.into_iter().map(celula_csv).collect();
        s.push_str(&celulas.join(";"));
        s.push_str("\r\n");
    }
    s.into_bytes()
}

/// Cartoes do painel inicial; `None` quando o usuario nao pode ver o dado.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Painel {
    pub abaixo_minimo: Option<i64>,
    pub vencendo_30_dias: Option<i64>,
    pub transferencias_pendentes: Option<i64>,
    pub documentos_vencendo: Option<i64>,
    pub fornecedores_classe_c: Option<i64>,
}

#[cfg(test)]
mod testes {
    use super::*;

    fn tabela(linhas: &[&[&str]]) -> Tabela {
        Tabela {
            tipo: TipoRelatorio::PosicaoEstoque,
            titulo: "Posição".into(),
            filtros: vec![],
            colunas: vec![
                Coluna {
                    codigo: "codigo".into(),
                    rotulo: "Código".into(),
                    alinhamento: Alinhamento::Esquerda,
                },
                Coluna {
                    codigo: "quantidade".into(),
                    rotulo: "Quantidade".into(),
                    alinhamento: Alinhamento::Direita,
                },
            ],
            linhas: linhas
                .iter()
                .map(|l| l.iter().map(ToString::to_string).collect())
                .collect(),
            totais: vec![],
            total_linhas: i64::try_from(linhas.len()).unwrap(),
        }
    }

    fn data(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn csv_bom_separador_crlf() {
        let b = csv(&tabela(&[&["P1", "1.234,50"]]));
        assert!(b.starts_with(&[0xEF, 0xBB, 0xBF]));
        let s = String::from_utf8(b[3..].to_vec()).unwrap();
        assert_eq!(s, "Código;Quantidade\r\nP1;1.234,50\r\n");
    }

    #[test]
    fn csv_aspas() {
        assert_eq!(celula_csv("a;b"), "\"a;b\"");
        assert_eq!(celula_csv("a\"b"), "\"a\"\"b\"");
        assert_eq!(celula_csv("a\nb"), "\"a\nb\"");
        assert_eq!(celula_csv("simples"), "simples");
        assert_eq!(celula_csv(""), "");
    }

    #[test]
    fn csv_formula() {
        for (entrada, saida) in [
            ("=1+1", "'=1+1"),
            ("+1", "'+1"),
            ("-2", "-2"),
            ("-1.234,50", "-1.234,50"),
            ("-3", "-3"),
            ("-1+1", "'-1+1"),
            ("-", "'-"),
            ("--1", "'--1"),
            ("@x", "'@x"),
            ("\tx", "'\tx"),
            ("=HYPERLINK(\"x\")", "\"'=HYPERLINK(\"\"x\"\")\""),
            ("\rx", "\"'\rx\""),
        ] {
            assert_eq!(celula_csv(entrada), saida, "{entrada:?}");
        }
        assert_eq!(celula_csv("a-b"), "a-b");
        assert_eq!(celula_csv("1+1"), "1+1");
        // Cabecalho tambem passa pela neutralizacao.
        let mut t = tabela(&[&["-5", "x"]]);
        t.colunas[0].rotulo = "=perigo".into();
        let s = String::from_utf8(csv(&t)).unwrap();
        assert_eq!(s, "\u{feff}'=perigo;Quantidade\r\n-5;x\r\n");
    }

    #[test]
    fn periodo_valida() {
        let f = |de: Option<&str>, ate: Option<&str>| FiltroRelatorio {
            de: de.map(data),
            ate: ate.map(data),
            ..Default::default()
        };
        assert_eq!(
            f(Some("2026-02-01"), Some("2026-01-31")).periodo(false),
            Err("ate")
        );
        // 367 dias contando as pontas.
        assert_eq!(
            f(Some("2025-01-01"), Some("2026-01-02")).periodo(true),
            Err("de")
        );
        // 366 dias cabem.
        assert_eq!(
            f(Some("2025-01-01"), Some("2026-01-01")).periodo(true),
            Ok(Some((data("2025-01-01"), data("2026-01-01"))))
        );
        assert_eq!(f(None, None).periodo(true), Err("de"));
        assert_eq!(f(None, None).periodo(false), Ok(None));
        assert_eq!(f(Some("2026-01-01"), None).periodo(false), Err("ate"));
        assert_eq!(f(None, Some("2026-01-01")).periodo(false), Err("de"));
        let d = data("2026-03-03");
        assert_eq!(
            f(Some("2026-03-03"), Some("2026-03-03")).periodo(true),
            Ok(Some((d, d)))
        );
    }

    #[test]
    fn tipo_snake_case() {
        let v = serde_json::to_string(&TipoRelatorio::RankingFornecedores).unwrap();
        assert_eq!(v, "\"ranking_fornecedores\"");
        let t: TipoRelatorio = serde_json::from_str("\"posicao_estoque\"").unwrap();
        assert_eq!(t, TipoRelatorio::PosicaoEstoque);
        assert_eq!(
            serde_json::to_string(&FormatoRelatorio::Csv).unwrap(),
            "\"csv\""
        );
        assert_eq!(
            serde_json::to_string(&Alinhamento::Direita).unwrap(),
            "\"direita\""
        );
        let f: FiltroRelatorio = serde_json::from_str("{}").unwrap();
        assert_eq!(f.formato, FormatoRelatorio::Json);
    }
}
