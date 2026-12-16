# Plano 6 — Relatórios, dashboard e exportação CSV/PDF — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Os relatórios do §9.6 (posição de estoque, movimentações por período, abaixo do mínimo, próximos ao vencimento, histórico de item/série, ranking de fornecedores, trilha de auditoria) com pré-visualização no app e exportação CSV e PDF auditada, e o dashboard inicial do §9.7 com os cinco cartões.

**Architecture:** Cada relatório vira uma `Tabela` genérica (título, filtros aplicados, colunas tipadas, linhas de texto já formatado em pt-BR, totais) montada na API a partir das consultas que já existem. A mesma `Tabela` serve a pré-visualização (JSON), o CSV (função pura em `dominio`) e o PDF (gerado na API). Exportar é um evento de leitura auditado (`exportar`). O dashboard é uma rota só (`GET /painel`) que devolve contagens, com `null` no cartão que o usuário não pode ver. No app, Início vira o dashboard e uma tela Relatórios lista os relatórios, mostra a prévia numa tabela genérica e salva o arquivo pelo diálogo nativo (trait `Arquivos` do Plano 4).

**Tech Stack:** Rust 1.99 (edition 2024), axum 0.8, sqlx 0.8 (runtime), PostgreSQL 18, `rust_decimal`, crate de PDF em Rust puro (Task 3 escolhe; preferência `printpdf` com fonte embutida Helvetica/WinAnsi, que cobre o português), Slint 1.19, `rfd` (já presente).

**Spec:** `docs/superpowers/specs/2026-12-11-controle-estoque-design.md` (§8, §9.6, §9.7, §10, §12 “Biblioteca de PDF”). Planos anteriores: `docs/superpowers/plans/2026-12-15-plano-5-rh.md` (padrões), Plano 4 (`Arquivos`, download).

## Global Constraints

- Tudo em pt-BR; identificadores sem acento. Commits pt-BR **sem** linhas de assinatura/coautoria.
- **Limite de RAM do usuário: 16 GB** — cargo só via `.superpowers/dcargo`; nada de build fora dele nem em `/tmp`. Dependência nova só se compilar em Rust puro sem bibliotecas de sistema e sem aumentar muito o tempo/memória de build (reportar o custo).
- **Tudo auditável**: exportação CSV/PDF grava `acao = "exportar"`, `entidade = "relatorio"`, `entidade_id = <tipo>`, `depois = {formato, filtros, linhas}` e faz commit antes de responder; a pré-visualização JSON não é auditada (mostra o que as telas já mostram). Teste confere conteúdo.
- Relatórios (`TipoRelatorio`, snake_case) e permissões — sempre `relatorio.ver` **mais** a permissão do dado:
  - `posicao_estoque` — produto.ver; filial ativa ou `todas=true` (só filiais em `filiais_com(ProdutoVer)`; global = todas); colunas filial, código, descrição, unidade, quantidade, custo médio, valor; total de valor.
  - `movimentacoes` — produto.ver na filial ativa; `de` e `ate` obrigatórios, intervalo ≤ 366 dias; filtro opcional `tipo`.
  - `abaixo_minimo` — produto.ver na filial ativa.
  - `vencendo` — produto.ver na filial ativa; lotes com saldo > 0 e validade ≤ hoje + `dias` (1–365, padrão 30), vencidos incluídos.
  - `historico_produto` — produto.ver; `produto_id` obrigatório, `serie` opcional; mesmas regras de filial de `GET /produtos/{id}/linha-do-tempo`.
  - `ranking_fornecedores` — fornecedor.ver.
  - `auditoria` — auditoria.ver **global**; `de`/`ate` obrigatórios ≤ 366 dias; filtros de `FiltroAuditoria`. Como nos outros relatórios, só o arquivo é auditado.
- Teto de **10 000 linhas** por relatório → `RELATORIO_GRANDE_DEMAIS` (422, campo `de` quando houver período, senão `null`); a prévia JSON mostra só as 200 primeiras linhas com `total_linhas`.
- CSV: UTF-8 com BOM, separador `;`, fim de linha CRLF, aspas quando preciso, números com vírgula decimal, datas `dd/mm/aaaa`; **célula que começa com `=`, `+`, `-`, `@`, tab ou CR recebe `'` na frente** (injeção de fórmula). Nome `"{tipo}-{aaaa-mm-dd}.csv"`.
- PDF: A4 paisagem, cabeçalho com nome da empresa, título, filtros, “Gerado em … por …”, rodapé “Página N de M”, colunas numéricas à direita, quebra de página repetindo o cabeçalho da tabela; textos longos cortados com “…”. Download com os mesmos cabeçalhos do Plano 4 (`Content-Disposition` seguro, `Cache-Control: no-store`, `nosniff`).
- Textos dos relatórios exportados saem em pt-BR (`shortcut:` idioma único nos arquivos; trocar por catálogo quando houver segundo idioma). Na prévia do app, títulos de colunas vêm como **códigos** (`Coluna.codigo`) traduzidos pelo app.
- Painel (`GET /painel`, filial ativa): `abaixo_minimo`, `vencendo_30_dias`, `transferencias_pendentes` (recebimento pendente na filial ativa) — produto.ver; `documentos_vencendo` (30 dias, só fornecedor) — fornecedor.ver; `fornecedores_classe_c` — fornecedor.ver. Cada um `Option<i64>`, `null` sem permissão. Sem `relatorio.ver` o painel funciona (são contagens das telas que o usuário já vê).
- Nenhum texto visível no app sem `@tr`; códigos de erro novos com mensagem e `en`; `msgfmt --check` passa.
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace` passam antes de cada commit.
- Fora deste plano: gráficos, agendamento/envio por e-mail, relatórios de RH (dados sensíveis — não exportar), Excel nativo (`.xlsx`).

## Review Focus

1. **Injeção de fórmula no CSV**: descrição de produto `=HYPERLINK(...)`, `+1`, `-2`, `@x` → célula começa com `'` (Task 1).
2. **Relatório de outra filial**: `todas=true` sem permissão nas outras filiais só traz as permitidas; filial sem produto.ver → 403 sem linha `exportar` (Task 2, Task 3).
3. **Período grande ou relatório enorme** → `RELATORIO_GRANDE_DEMAIS`/`DADOS_INVALIDOS` sem estourar memória: a consulta usa `LIMIT 10001`, nunca carrega tudo para contar (Task 2).
4. **Acentos e caracteres fora do Latin-1 no PDF** (`ç`, `ã`, `€`, emoji em descrição) → PDF válido, caractere sem glifo vira `?`, sem pânico (Task 3).
5. **Cartão do painel sem permissão** → `null` e o app esconde o cartão (não mostra 0) (Task 2, Task 4).

---

### Task 1: Domínio — relatórios, tabela genérica, CSV e painel

**Files:**
- Create: `crates/dominio/src/relatorios.rs`
- Modify: `crates/dominio/src/lib.rs`, `crates/dominio/src/erros.rs`, `crates/api/src/erro.rs`, `crates/app/ui/tema.slint`, `crates/app/lang/*`

**Interfaces — Produces** (`Debug, Clone, Serialize, Deserialize`, `cfg_attr(openapi, ToSchema)`, snake_case):
- `TipoRelatorio { PosicaoEstoque, Movimentacoes, AbaixoMinimo, Vencendo, HistoricoProduto, RankingFornecedores, Auditoria }`; `FormatoRelatorio { Json, Csv, Pdf }` (padrão Json).
- `FiltroRelatorio { formato, todas: Option<bool>, de: Option<NaiveDate>, ate: Option<NaiveDate>, tipo: Option<String>, dias: Option<u16>, produto_id: Option<Uuid>, serie: Option<String>, entidade: Option<String>, usuario_id: Option<Uuid> }` com `fn periodo(&self, obrigatorio: bool) -> Result<Option<(NaiveDate, NaiveDate)>, &'static str>` (campo; `ate >= de`, ≤ 366 dias).
- `Alinhamento { Esquerda, Direita }`; `Coluna { codigo: String /* ex. "quantidade" */, rotulo: String /* pt-BR */, alinhamento }`; `Tabela { tipo, titulo, filtros: Vec<(String, String)>, colunas: Vec<Coluna>, linhas: Vec<Vec<String>>, totais: Vec<(String, String)>, total_linhas: i64 }`.
- `pub const LIMITE_LINHAS: usize = 10_000; pub const LINHAS_PREVIA: usize = 200;`
- `fn csv(t: &Tabela) -> Vec<u8>`; `fn celula_csv(s: &str) -> String` (aspas e prefixo de fórmula).
- `Painel { abaixo_minimo, vencendo_30_dias, transferencias_pendentes, documentos_vencendo, fornecedores_classe_c: Option<i64> }`.
- `CodigoErro` += `RelatorioGrandeDemais` (422).

- [ ] **Step 1: Testes que falham:** `csv_bom_separador_crlf` (começa com `EF BB BF`, `;`, `\r\n`), `csv_aspas` (`a;b` → `"a;b"`, `a"b` → `"a""b"`, quebra de linha entre aspas), `csv_formula` (Review Focus 1: `=1+1`, `+1`, `-2`, `@x`, `\tx` → começam com `'`; `-` sozinho no meio do texto não muda), `periodo_valida` (ate < de → `ate`; 367 dias → `de`; obrigatório sem datas → `de`), `tipo_snake_case`.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar; mensagem `RELATORIO_GRANDE_DEMAIS` (“O relatório passa de 10 000 linhas. Use um filtro ou período menor.”) + `en`. **Step 4:** PASS. **Step 5: Commit** — `feat(dominio): relatórios, CSV e painel`

---

### Task 2: API — relatórios (prévia JSON) e painel

**Files:**
- Create: `crates/api/src/rotas/relatorios.rs`, `crates/api/src/rotas/painel.rs`
- Modify: `crates/api/src/rotas/mod.rs`, `crates/api/src/lib.rs` (rotas + OpenAPI), rotas existentes só para extrair a consulta compartilhada (`estoque.rs`, `qualidade.rs`, `auditoria.rs`, `transferencias.rs`) sem mudar o comportamento delas
- Test: `crates/api/tests/relatorios.rs`, `crates/api/tests/painel.rs`

**Interfaces — Produces:** `pub(crate) async fn montar(tx, auth, tipo, &FiltroRelatorio) -> Result<Tabela, ErroApi>` (Task 3 usa); `GET /relatorios/{tipo}` com `formato=json` → `Tabela` com até `LINHAS_PREVIA` linhas e `total_linhas` real (≤ 10 000); `GET /painel` → `Painel`.

- [ ] **Step 1: Testes que falham:** um teste por relatório com dado conhecido (valores formatados pt-BR: `"1.234,50"`, datas `dd/mm/aaaa`), `posicao_todas_respeita_filiais` (Review Focus 2), `sem_relatorio_ver_403`, `periodo_obrigatorio_e_maximo`, `grande_demais` (10 001 movimentações inseridas por SQL direto → 422; confirmar `LIMIT 10001` na consulta), `auditoria_exige_global`, `painel_contagens` (cada cartão com dado conhecido), `painel_sem_permissao_null` (Review Focus 5), `isolamento_empresas`.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar reusando as consultas existentes (extrair função, não copiar SQL). **Step 4:** PASS. **Step 5: Commit** — `feat(api): relatórios e painel`

---

### Task 3: API — exportação CSV e PDF auditada

**Files:**
- Create: `crates/api/src/pdf.rs`
- Modify: `crates/api/src/rotas/relatorios.rs`, `crates/api/Cargo.toml`, `Cargo.lock`
- Test: `crates/api/tests/relatorios_exportacao.rs`, unitários em `pdf.rs`

**Interfaces — Produces:** `fn pdf(t: &Tabela, empresa: &str, gerado_por: &str, gerado_em: DateTime<Utc>) -> Vec<u8>`; `GET /relatorios/{tipo}?formato=csv|pdf` → arquivo (`text/csv; charset=utf-8` / `application/pdf`), auditado.

- [ ] **Step 1:** Escolher a crate de PDF: compilar em Rust puro, sem lib de sistema; medir e reportar o tempo e o pico de memória do build via dcargo; `cargo audit` sem alerta novo.
- [ ] **Step 2: Testes que falham:** `exporta_csv_auditado` (corpo começa com BOM, `exportar` com `{formato: "csv", filtros, linhas}`), `exporta_pdf_auditado` (corpo começa com `%PDF-`, termina com `%%EOF`), `pdf_varias_paginas` (300 linhas → “Página 1 de N”, N > 1), `pdf_caracteres_fora_latin1` (Review Focus 4: `ç ã € 😀` → PDF válido), `exportar_sem_permissao_sem_auditoria` (403, zero `exportar`), `cabecalhos_download` (Content-Disposition, no-store, nosniff).
- [ ] **Step 3:** FAIL. **Step 4:** Implementar. **Step 5:** PASS. **Step 6: Commit** — `feat(api): exportação de relatórios em CSV e PDF`

---

### Task 4: App — dashboard no Início

**Files:**
- Modify: `crates/app/ui/telas/inicio.slint`, `crates/app/src/cliente.rs` (`painel`, `relatorio`, `exportar_relatorio`), `crates/app/src/telas/shell.rs` (carregar painel ao entrar no Início e ao trocar de filial), `crates/app/lang/*`
- Test: `crates/app/tests/ui_painel.rs`

- Cinco cartões (só os não `null`), número grande + rótulo; clique/Enter navega para a tela relacionada (Estoque filtrado “abaixo do mínimo”, Estoque/lotes, Transferências pendentes, Parceiros, Ranking de qualidade); estado de carregamento e erro discretos; cartão com valor > 0 em destaque (`alerta`). Os dados da sessão que já aparecem no Início continuam.

- [ ] **Step 1: Teste e2e que falha:** com dados conhecidos os cartões mostram os números; usuário só com produto.ver não vê os dois cartões de fornecedor; trocar de filial recarrega.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar; PNGs em `.superpowers/pngs/p6-t4/`. **Step 4:** PASS. **Step 5: Commit** — `feat(app): dashboard no início`

---

### Task 5: App — tela Relatórios (prévia e exportação)

**Files:**
- Create: `crates/app/src/telas/relatorios.rs`, `crates/app/ui/telas/relatorios.slint`
- Modify: `crates/app/src/estado/*` (menu “Relatórios” com `relatorio.ver` efetiva), `crates/app/src/telas/shell.rs`, `crates/app/ui/app.slint`, `crates/app/lang/*`
- Test: `crates/app/tests/ui_relatorios.rs`, unitários

- Lista dos relatórios que o usuário pode gerar (relatorio.ver + permissão do dado); filtros conforme o tipo (período com `formato::data_de_texto`, dias, produto via `BuscaProduto`, “Todas as filiais”); “Gerar prévia” mostra a `Tabela` numa tabela genérica (colunas pelo `codigo` traduzido, numéricas à direita) com “Mostrando 200 de N”; “Exportar CSV”/“Exportar PDF” abrem o diálogo de salvar (`Arquivos::salvar_como`, nome sugerido pela API) fora da thread da interface; erros de período/limite no campo certo.

- [ ] **Step 1: Teste e2e que falha:** gera prévia da posição de estoque; exporta CSV com o `Arquivos` falso e confere bytes (BOM) e a linha `exportar`; período inválido mostra erro no campo; usuário sem auditoria.ver não vê o relatório de auditoria.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar; PNGs em `.superpowers/pngs/p6-t5/`. **Step 4:** PASS. **Step 5: Commit** — `feat(app): tela de relatórios com exportação`

---

### Task 6: README e roadmap

- [ ] Seção “Relatórios e dashboard” em Funcionalidades; em Decisões técnicas: “Uma tabela, três saídas” (prévia, CSV e PDF da mesma `Tabela`) e “CSV seguro para planilha” (prefixo contra injeção de fórmula); roadmap “Plano 6 … (concluído)”. **Commit** — `docs: relatórios no README`
