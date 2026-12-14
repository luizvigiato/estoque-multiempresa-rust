# Plano 3 — Produtos e estoque — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Cadastro de produtos e parceiros, notas de entrada/saída (só registro), estoque como livro-razão imutável com custo médio ponderado, lote/validade/série, ajustes e transferências entre filiais — na API e no app Slint.

**Architecture:** O saldo é mantido **pelo banco**: `movimentacao` é só-inserção e um trigger `BEFORE INSERT` (SECURITY DEFINER, dono do schema) trava a linha de saldo, aplica a quantidade, recalcula o custo médio e preenche custo/valor das saídas; `estoque_app` só tem `SELECT` nas tabelas de saldo e `CHECK (quantidade >= 0)` torna saldo negativo impossível mesmo com requisições concorrentes. A API valida, cria notas/transferências e insere movimentações na mesma transação com auditoria. O app ganha telas novas seguindo os padrões do Plano 2.

**Tech Stack:** Rust 1.99 (edition 2024), axum 0.8, sqlx 0.8 (consultas em runtime), PostgreSQL 18, `rust_decimal` (feature `serde-with-str`, sqlx `rust_decimal`), Slint 1.19.

**Spec:** `docs/superpowers/specs/2026-12-11-controle-estoque-design.md` (§2 anti-objetivos, §6, §7, §8.1, §9.3 parte “cadastro único de parceiro”, §9.4, §9.5, §10). Planos anteriores: `docs/superpowers/plans/2026-12-11-plano-1-fundacao.md`, `docs/superpowers/plans/2026-12-11-plano-2-app-slint.md`.

## Global Constraints

- Tudo em pt-BR; identificadores Rust/SQL sem acento. Commits pt-BR **sem** linhas de assinatura/coautoria.
- Consultas sqlx **em runtime** (`query`/`query_as`), sem `query!` nem `.sqlx`.
- Toda tabela nova: `empresa_id`, RLS `USING/WITH CHECK (empresa_id = app_empresa_id())` para `estoque_app`, FKs compostas `(empresa_id, x_id)` para tudo que aponta para outra tabela de negócio.
- `movimentacao`: `estoque_app` com **só** `SELECT, INSERT`. `saldo` e `saldo_lote`: **só** `SELECT` (escritos apenas pelo trigger).
- Toda alteração de cadastro, nota, ajuste e transferência grava `auditoria::registrar` na mesma transação.
- Quantidades `numeric(18,4)` (> 0 nos itens; inteiras quando a unidade não é fracionável), custos `numeric(18,6)`, valores `numeric(18,2)` com `round(quantidade * custo_unitario, 2)`. Em JSON, decimais trafegam como **string** (`"10.5"`).
- Custo médio ponderado por produto e filial: entrada `cm = round((q0*cm0 + q*c) / (q0 + q), 6)`; saldo zerado mantém o último `cm`; saídas, perdas, ajustes negativos e transferências saem pelo `cm` vigente; transferência entra no destino pelo custo de saída da origem.
- Saída nunca deixa saldo negativo → `ESTOQUE_SALDO_INSUFICIENTE` (422).
- Operações de estoque agem na **filial ativa** (`X-Filial-Id`); sem filial ativa → `FILIAL_OBRIGATORIA` (422). Permissões de estoque via `auth.exigir(...)` (filial ativa); cadastro de produto/parceiro via `auth.exigir_global(...)`.
- Permissões: produtos `produto.ver`/`produto.editar`; parceiros `fornecedor.ver`/`fornecedor.editar`; nota de entrada `estoque.entrada`; de saída `estoque.saida`; ajuste e estorno de nota `estoque.ajustar`; transferência (criar, cancelar, receber) `estoque.transferir`.
- Notas são **apenas registro**: imutáveis; correção = estorno da nota inteira (justificativa obrigatória). Sem emissão, sem SEFAZ.
- Fora deste plano: status/qualidade de fornecedor (Plano 4), foto do produto e anexos XML/PDF (Plano 4, com MinIO), relatórios/dashboard (Plano 6).
- Nenhum texto visível no app sem `@tr`; todo código de erro novo ganha mensagem em `Mensagens.erro` e tradução em `lang/en`.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test --workspace` passam antes de cada commit.

## Review Focus

1. **Duas saídas concorrentes do mesmo produto** com saldo para só uma → uma passa, a outra recebe `ESTOQUE_SALDO_INSUFICIENTE`; saldo final ≥ 0 (teste com duas transações simultâneas na Task 2).
2. **ID de outra empresa** em qualquer campo (produto, parceiro, lote, filial de destino) → `NAO_ENCONTRADO`/`DADOS_INVALIDOS`, nunca efeito na outra empresa (testes cruzados nas Tasks 3, 4 e 6).
3. **Quantidade com vírgula, zero, negativa, com mais de 4 casas ou fracionada em unidade inteira** → `DADOS_INVALIDOS` com `campo` apontando o item (`itens[2].quantidade`) — Task 1 (validação) e Task 4 (API).
4. **Mesmo número de série duas vezes** (na mesma nota ou já em estoque) e série que não está na filial na saída → `CONFLITO` / `DADOS_INVALIDOS` (Task 4).
5. **Receber transferência estando na filial de origem**, receber duas vezes, ou cancelar já recebida → `PERMISSAO_NEGADA`/`CONFLITO` sem movimentação duplicada (Task 6).

---

### Task 1: Domínio — decimais, unidades, rastreio, DTOs e códigos de erro

**Files:**
- Create: `crates/dominio/src/estoque.rs`, `crates/dominio/src/produtos.rs`
- Modify: `crates/dominio/src/lib.rs`, `crates/dominio/src/erros.rs`, `crates/dominio/Cargo.toml`, `crates/app/ui/tema.slint` (mensagens dos códigos novos), `crates/app/lang/*`

**Interfaces — Produces** (todos `Debug, Clone, Serialize, Deserialize`, `cfg_attr(feature="openapi", derive(utoipa::ToSchema))`; `Decimal` serializado como string):
- `erros::CodigoErro` += `EstoqueSaldoInsuficiente`, `FilialObrigatoria`.
- `produtos::Unidade { Un, Cx, Pc, Kg, G, L, Ml, M }` serde `UPPERCASE`; `fn fracionavel(self) -> bool` (KG, G, L, ML, M).
- `produtos::Rastreio { Nenhum, Lote, Serie }` serde `snake_case`.
- `produtos::validar_quantidade(q: Decimal, u: Unidade) -> Result<(), ErroQuantidade>` — `> 0`, escala ≤ 4, inteira se `!fracionavel()`.
- `produtos::validar_ncm(s: &str) -> bool` — 8 dígitos.
- `produtos::{ProdutoEntrada{codigo, ean: Option, descricao, unidade, ncm: Option, categoria: Option, fornecedor_principal_id: Option<Uuid>, rastreio, ativo}, ProdutoSaida{id, ..mesmos campos.., criado_em}, ParceiroEntrada{documento (CPF ou CNPJ, só dígitos ou mascarado), nome, fornecedor: bool, cliente: bool, endereco: Value, contatos: Value, ativo}, ParceiroSaida{id, documento, tipo_documento: "cpf"|"cnpj", ..}, MinimoEntrada{quantidade: Decimal}}`. `rastreio` é imutável depois de haver movimentação (API recusa com `CONFLITO`, campo `rastreio`).
- `estoque::ItemNotaEntrada{produto_id, quantidade: Decimal, valor_unitario: Decimal, lote: Option<LoteEntrada{codigo, validade: Option<NaiveDate>}>, lote_id: Option<Uuid>, series: Vec<String>}` — em entrada usa `lote`; em saída usa `lote_id`.
- `estoque::NotaEntrada{tipo: TipoNota{Entrada, Saida}, numero: String, serie: String, chave: Option<String>, emissao: NaiveDate, parceiro_id, observacao: Option<String>, itens: Vec<ItemNotaEntrada>}`; `NotaSaida{id, tipo, numero, serie, chave, emissao, parceiro_id, parceiro_nome, filial_id, total: Decimal, estornada: bool, criado_em, itens: Vec<ItemNotaSaida{produto_id, produto_descricao, quantidade, valor_unitario, custo_unitario, lote_codigo: Option, validade: Option, series: Vec<String>}>}`; `NotaResumo` (sem itens) e `PaginaNotas{itens: Vec<NotaResumo>, proximo: Option<Uuid>}`; `FiltroNotas{tipo: Option, de: Option<NaiveDate>, ate: Option<NaiveDate>, antes_de_id: Option<Uuid>, limite: Option<i64>}`; `EstornoEntrada{justificativa}`.
- `estoque::SaldoSaida{produto_id, codigo, descricao, unidade, quantidade, custo_medio, valor, minimo: Option<Decimal>, abaixo_minimo: bool}`; `LoteSaldo{lote_id, codigo, validade, quantidade}`; `AjusteEntrada{produto_id, quantidade: Decimal (com sinal, ≠ 0), custo_unitario: Option<Decimal>, lote_id: Option, lote: Option<LoteEntrada>, series: Vec<String>, justificativa}`.
- `estoque::MovimentacaoSaida{id, tipo: TipoMovimentacao{Entrada, Saida, Ajuste, TransferenciaSaida, TransferenciaEntrada, PerdaTransito, Estorno} (snake_case), filial_id, filial_nome, quantidade, custo_unitario, valor, lote_codigo: Option, series: Vec<String>, nota_id: Option, transferencia_id: Option, justificativa: Option, usuario_email: Option, criado_em}`.
- `estoque::TransferenciaEntrada{destino_id, itens: Vec<ItemTransferenciaEntrada{produto_id, quantidade, lote_id: Option, series: Vec<String>}>, observacao: Option}`; `TransferenciaSaida{id, origem_id, origem_nome, destino_id, destino_nome, situacao: SituacaoTransferencia{Pendente, Recebida, Cancelada}, criado_em, recebido_em: Option, itens: Vec<ItemTransferenciaSaida{item_id, produto_id, produto_descricao, quantidade, quantidade_recebida: Option, custo_unitario, lote_codigo: Option, series: Vec<String>}>}`; `RecebimentoEntrada{itens: Vec<ItemRecebimento{item_id, quantidade_recebida, series_recebidas: Vec<String>}>, justificativa_perda: Option<String>}`.

- [ ] **Step 1: Testes que falham** em `produtos.rs`/`estoque.rs`: `unidade_inteira_rejeita_fracao` (`validar_quantidade(dec!(1.5), Un)` erro; `(dec!(1.5), Kg)` ok), `quantidade_zero_negativa_ou_5_casas_rejeitada`, `ncm_tem_8_digitos`, `decimal_trafega_como_string` (`serde_json::to_value(SaldoSaida{quantidade: dec!(10.5),..})["quantidade"] == "10.5"`), `tipo_movimentacao_snake_case` (`TransferenciaSaida` → `"transferencia_saida"`), e em `erros.rs` `novos_codigos` (`EstoqueSaldoInsuficiente` → `"ESTOQUE_SALDO_INSUFICIENTE"`).
- [ ] **Step 2:** `dcargo cargo test -p dominio` → FAIL (tipos inexistentes).
- [ ] **Step 3:** `cargo add -p dominio rust_decimal --features serde-with-str` e `rust_decimal_macros` (dev); implementar. Em `api/src/erro.rs`, status: `EstoqueSaldoInsuficiente`→422, `FilialObrigatoria`→422. No app, `Mensagens.erro` ganha `ESTOQUE_SALDO_INSUFICIENTE` (“Saldo insuficiente para esta saída.”) e `FILIAL_OBRIGATORIA` (“Selecione uma filial para esta operação.”) + tradução en; o teste exaustivo `todas_mensagens_de_erro_cobertas` obriga isso.
- [ ] **Step 4:** `dcargo cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** — `feat(dominio): tipos de produtos, estoque e decimais`

---

### Task 2: Schema — livro-razão, saldo por trigger e custo médio

**Files:**
- Create: `crates/api/migrations/0008_produtos_parceiros.sql`, `0009_estoque.sql`
- Modify: `crates/api/src/erro.rs` (mapear `23514` com constraint `saldo_nao_negativo`/`saldo_lote_nao_negativo` → `EstoqueSaldoInsuficiente`), `crates/api/tests/rls.rs` (guarda de tabelas ≥ 18)
- Test: `crates/api/tests/livro_razao.rs`

**Interfaces — Produces (tabelas; todas com `empresa_id`, RLS e `UNIQUE (empresa_id, id)`):**
- `parceiro(id, empresa_id, documento varchar(14), tipo_documento ('cpf'|'cnpj'), nome, fornecedor bool, cliente bool, endereco jsonb, contatos jsonb, ativo bool, criado_em, UNIQUE(empresa_id, documento), CHECK (fornecedor OR cliente))`.
- `produto(id, empresa_id, codigo, ean char(13) null, descricao, unidade, ncm char(8) null, categoria null, fornecedor_principal_id null FK composta parceiro, rastreio ('nenhum'|'lote'|'serie'), ativo, criado_em, UNIQUE(empresa_id, codigo), UNIQUE(empresa_id, ean))`.
- `produto_minimo(empresa_id, filial_id, produto_id, quantidade numeric(18,4) CHECK >= 0, PK(filial_id, produto_id))` — `SELECT, INSERT, UPDATE, DELETE`.
- `lote(id, empresa_id, produto_id, codigo, validade date null, UNIQUE(empresa_id, produto_id, codigo))`.
- `serie(id, empresa_id, produto_id, numero, filial_id null, situacao ('em_estoque'|'em_transito'|'baixada'), UNIQUE(empresa_id, produto_id, numero))` — `SELECT, INSERT, UPDATE`.
- `nota(id, empresa_id, filial_id, tipo, numero, serie, chave char(44) null, emissao date, parceiro_id, observacao, total numeric(18,2), estornada bool default false, criado_por, criado_em, UNIQUE(empresa_id, parceiro_id, tipo, serie, numero), UNIQUE(empresa_id, chave))` — `SELECT, INSERT, UPDATE(estornada)` só.
- `nota_item(id, empresa_id, nota_id, produto_id, lote_id null, quantidade, valor_unitario numeric(18,6))` — `SELECT, INSERT`.
- `transferencia(id, empresa_id, origem_id, destino_id CHECK <> origem_id, situacao, observacao, justificativa_perda, criado_por, criado_em, recebido_por, recebido_em)` e `transferencia_item(id, empresa_id, transferencia_id, produto_id, lote_id null, quantidade, quantidade_recebida null, custo_unitario numeric(18,6))`.
- `movimentacao(id, empresa_id, filial_id, produto_id, lote_id null, tipo, quantidade numeric(18,4) CHECK <> 0 (com sinal), custo_unitario numeric(18,6) null, valor numeric(18,2) null, nota_id null, transferencia_id null, estorna_id null, justificativa null, usuario_id, criado_em)` e `movimentacao_serie(empresa_id, movimentacao_id, serie_id, PK(movimentacao_id, serie_id))` — ambas **só `SELECT, INSERT`**.
- `saldo(empresa_id, filial_id, produto_id, quantidade numeric(18,4) NOT NULL, custo_medio numeric(18,6) NOT NULL, PK(filial_id, produto_id), CONSTRAINT saldo_nao_negativo CHECK (quantidade >= 0))` e `saldo_lote(empresa_id, filial_id, lote_id, quantidade, PK(filial_id, lote_id), CONSTRAINT saldo_lote_nao_negativo CHECK (quantidade >= 0))` — **só `SELECT`**.
- Função `aplicar_movimentacao()` `SECURITY DEFINER SET search_path = public`, trigger `BEFORE INSERT ON movimentacao FOR EACH ROW`:

```text
garante linha em saldo (INSERT ... ON CONFLICT DO NOTHING com quantidade 0, custo 0), depois SELECT ... FOR UPDATE
se NEW.quantidade > 0 e NEW.custo_unitario IS NULL → NEW.custo_unitario := saldo.custo_medio
se NEW.quantidade > 0 → custo_medio := round((q0*cm0 + q*c)/(q0+q), 6)
se NEW.quantidade < 0 e NEW.custo_unitario IS NULL → NEW.custo_unitario := saldo.custo_medio
NEW.valor := round(abs(NEW.quantidade) * NEW.custo_unitario, 2)
UPDATE saldo SET quantidade = quantidade + NEW.quantidade (CHECK barra negativo)
se NEW.lote_id: mesma coisa em saldo_lote (só quantidade)
```
  A função confere `NEW.empresa_id = app_empresa_id()` (senão `RAISE`), porque SECURITY DEFINER ignora RLS. `REVOKE EXECUTE ... FROM PUBLIC`.

- [ ] **Step 1: Testes que falham** (`tests/livro_razao.rs`, inserindo como `estoque_app` via `SET LOCAL ROLE` + contexto, helpers de `comum`):
  - `custo_medio_ponderado`: entrada 10 @ `5.00`, entrada 10 @ `7.00` → saldo 20, cm `6.000000`; saída −5 sem custo → movimentação com `custo_unitario = 6.000000`, `valor = 30.00`; saldo 15.
  - `saldo_negativo_barrado`: saída −1 com saldo 0 → erro com constraint `saldo_nao_negativo`; via `ErroApi::from` vira `EstoqueSaldoInsuficiente`.
  - `saidas_concorrentes_nao_negativam`: saldo 5; duas transações simultâneas de −5 (a segunda começa antes da primeira comitar) → exatamente uma comita; saldo final 0.
  - `saldo_lote_acompanha`: entrada lote L1 10, saída L1 −4 → `saldo_lote` 6.
  - `livro_razao_imutavel`: como `estoque_app`, `UPDATE movimentacao`, `DELETE FROM movimentacao`, `UPDATE saldo`, `INSERT INTO saldo` → `42501` (permission denied).
  - `movimentacao_de_outra_empresa_barrada`: contexto da empresa A inserindo `empresa_id` da B → erro.
- [ ] **Step 2:** FAIL. **Step 3:** migrations + mapeamento de erro. **Step 4:** PASS (+ `todas_tabelas_tem_rls` com guarda ≥ 18).
- [ ] **Step 5: Commit** — `feat(api): livro-razão com saldo e custo médio mantidos pelo banco`

---

### Task 3: API — produtos, parceiros e estoque mínimo

**Files:**
- Create: `crates/api/src/rotas/produtos.rs`, `crates/api/src/rotas/parceiros.rs`
- Modify: `crates/api/src/rotas/mod.rs`, `crates/api/src/lib.rs` (rotas + `ApiDoc`), `crates/api/src/auth/extrator.rs` (`fn filial(&self) -> Result<Uuid, ErroApi>` → `FilialObrigatoria` quando `filial_ativa` é `None`)
- Test: `crates/api/tests/produtos.rs`

**Interfaces — Produces:**
- `GET /produtos?busca=&ativos=&apos_codigo=&limite=` (produto.ver; busca em código, EAN e descrição, `ILIKE`; ordem `codigo`; limite padrão 50, máx 200) → `Vec<ProdutoSaida>`; `GET /produtos/{id}`; `POST /produtos` (201) e `PUT /produtos/{id}` (produto.editar global). Validações com `campo`: `codigo`, `descricao` (texto), `ean` (`validar_ean13`), `ncm`, `fornecedor_principal_id` (existe e é fornecedor → senão `DADOS_INVALIDOS`), `rastreio` (troca com movimentação → `CONFLITO`).
- `PUT /produtos/{id}/minimo` (produto.editar na filial ativa; `MinimoEntrada`; `0` remove) → 204.
- `GET /parceiros?busca=&papel=fornecedor|cliente` (fornecedor.ver), `GET /parceiros/{id}`, `POST`/`PUT /parceiros/{id}` (fornecedor.editar global). `documento`: 11 dígitos → `Cpf::parse`, 14 → `Cnpj::parse`, senão `DADOS_INVALIDOS` campo `documento`; papel nenhum → campo `fornecedor`.
- Auditoria: `criar`/`atualizar` em entidades `produto`, `parceiro`, `produto_minimo`.

- [ ] **Step 1: Testes que falham:** `cria_lista_e_busca_produto` (busca por parte da descrição e por EAN), `ean_invalido_aponta_campo`, `codigo_duplicado_conflito`, `fornecedor_principal_precisa_ser_fornecedor`, `produto_de_outra_empresa_404` (GET/PUT com id da empresa B), `estoquista_ve_mas_nao_edita` (perfil Estoquista: GET 200, POST 403), `minimo_exige_filial_ativa` (sem header → 422 `FILIAL_OBRIGATORIA`), `parceiro_cpf_ou_cnpj`, `parceiro_sem_papel_rejeitado`, `alteracoes_auditadas`.
- [ ] **Step 2:** FAIL. **Step 3:** implementar seguindo `rotas/filiais.rs`. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(api): produtos, parceiros e estoque mínimo`

---

### Task 4: API — notas de entrada e saída, lote, série e estorno

**Files:**
- Create: `crates/api/src/rotas/notas.rs`, `crates/api/src/estoque.rs` (funções compartilhadas de movimentação)
- Modify: `crates/api/src/lib.rs`, `crates/api/src/rotas/mod.rs`
- Test: `crates/api/tests/notas.rs`

**Interfaces — Produces:**
- `estoque::movimentar(tx, ctx, Movimento{filial_id, produto_id, lote_id: Option<Uuid>, tipo: TipoMovimentacao, quantidade: Decimal (com sinal), custo_unitario: Option<Decimal>, nota_id, transferencia_id, estorna_id, justificativa, series: &[Uuid]}) -> Result<Uuid, ErroApi>` — insere a movimentação e os vínculos de série. Reusado nas Tasks 5 e 6.
- `estoque::resolver_series_entrada(tx, produto_id, filial_id, numeros: &[String]) -> Result<Vec<Uuid>, ErroApi>` (cria ou reativa `baixada` → `em_estoque`; já `em_estoque`/`em_transito` → `CONFLITO` campo `itens[i].series`) e `resolver_series_saida(...)` (precisa `em_estoque` na filial → `baixada`; senão `DADOS_INVALIDOS`).
- `POST /notas` (filial ativa; `estoque.entrada` ou `estoque.saida` conforme `tipo`; `NotaEntrada`) → 201 `NotaSaida`. Regras: parceiro ativo e com papel `fornecedor` (entrada) / `cliente` (saída), senão campo `parceiro_id`; `chave` via `ChaveNfe::parse`; ≥ 1 item; cada item: produto ativo da empresa, `validar_quantidade` (campo `itens[i].quantidade`), `valor_unitario >= 0`; rastreio `lote` exige `lote` (entrada; cria ou reutiliza por código) ou `lote_id` (saída); rastreio `serie` exige `series.len() == quantidade` sem repetição; rastreio `nenhum` recusa lote/série. Entrada: movimentação `+q` com `custo_unitario = valor_unitario`. Saída: `−q` sem custo (o trigger põe o custo médio). `total = Σ round(q * valor_unitario, 2)`.
- `GET /notas` (`FiltroNotas`, produto.ver na filial ativa, só notas da filial ativa, cursor como `/auditoria`) → `PaginaNotas`; `GET /notas/{id}` → `NotaSaida`.
- `POST /notas/{id}/estornar` (`estoque.ajustar` na filial da nota; `EstornoEntrada`, justificativa obrigatória; já estornada → `CONFLITO`) → movimentações `Estorno` opostas a cada movimentação da nota, pelo mesmo custo, séries voltam ao estado anterior; marca `estornada`. Estorno de entrada cujo saldo já saiu → `ESTOQUE_SALDO_INSUFICIENTE`.
- Auditoria: `criar` / `estornar` em `nota` com `depois` = `NotaSaida`.

- [ ] **Step 1: Testes que falham:** `entrada_gera_saldo_e_custo` (10 @ `5.00` + 10 @ `7.00` → `GET` de saldo via SQL: 20 / `6.000000`), `saida_sem_saldo_422`, `saida_usa_custo_medio` (item da nota de saída tem `custo_unitario` `6.000000`), `quantidade_fracionada_em_un_aponta_item` (campo `itens[0].quantidade`), `parceiro_cliente_nao_recebe_entrada`, `chave_invalida_campo_chave`, `nota_duplicada_conflito`, `lote_criado_e_reusado`, `serie_duplicada_conflito`, `serie_fora_da_filial_na_saida`, `estorno_de_entrada_e_dupla_tentativa` (segunda → 409), `estorno_sem_saldo_422`, `produto_de_outra_empresa_no_item` (→ 422/404, nada gravado), `sem_filial_ativa_422`, `paginacao_de_notas`.
- [ ] **Step 2:** FAIL. **Step 3:** implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(api): notas de entrada e saída com lote, série e estorno`

---

### Task 5: API — saldos, lotes (FEFO), ajuste e linha do tempo

**Files:**
- Create: `crates/api/src/rotas/estoque.rs`
- Modify: `crates/api/src/lib.rs`, `crates/api/src/rotas/mod.rs`
- Test: `crates/api/tests/estoque.rs`

**Interfaces — Produces:**
- `GET /estoque/saldos?busca=&abaixo_minimo=true` (produto.ver, filial ativa) → `Vec<SaldoSaida>` — inclui produtos ativos sem saldo (quantidade 0) quando têm mínimo; `valor = round(quantidade * custo_medio, 2)`; `abaixo_minimo = minimo.is_some_and(|m| quantidade < m)`.
- `GET /estoque/lotes?produto_id=` → `Vec<LoteSaldo>` só com quantidade > 0, ordem **FEFO** (`validade NULLS LAST, codigo`).
- `GET /estoque/series?produto_id=` → números `em_estoque` na filial ativa.
- `POST /estoque/ajustes` (estoque.ajustar, filial ativa; `AjusteEntrada`; justificativa obrigatória; `quantidade ≠ 0` validada com sinal ignorado) → 201 `MovimentacaoSaida`. Ajuste positivo sem custo médio anterior (> 0) exige `custo_unitario` (campo `custo_unitario`). Lote/série seguem as regras da Task 4.
- `GET /produtos/{id}/linha-do-tempo?serie=` (produto.ver) → `Vec<MovimentacaoSaida>` de **todas** as filiais da empresa, em ordem cronológica; com `serie`, só as movimentações daquele número.

- [ ] **Step 1: Testes que falham:** `saldos_da_filial_ativa_apenas`, `abaixo_minimo_filtra`, `lotes_em_ordem_fefo` (validade 2027-03 antes de 2027-06, sem validade por último), `ajuste_negativo_e_positivo` (positivo sem custo anterior sem `custo_unitario` → 422 campo `custo_unitario`), `ajuste_exige_permissao` (Estoquista → 403), `ajuste_sem_justificativa_422`, `linha_do_tempo_por_serie` (entrada → transferência fica para a Task 6; aqui entrada → saída do número `S1`).
- [ ] **Step 2:** FAIL. **Step 3:** implementar reusando `estoque::movimentar`. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(api): saldos, lotes FEFO, ajustes e linha do tempo`

---

### Task 6: API — transferências entre filiais

**Files:**
- Create: `crates/api/src/rotas/transferencias.rs`
- Modify: `crates/api/src/lib.rs`, `crates/api/src/rotas/mod.rs`
- Test: `crates/api/tests/transferencias.rs`

**Interfaces — Produces:**
- `POST /transferencias` (estoque.transferir na filial ativa = origem; `destino_id` ativa, da empresa e ≠ origem, senão campo `destino_id`) → 201 `TransferenciaSaida`: para cada item, movimentação `TransferenciaSaida −q` na origem (custo pelo trigger), grava o custo usado em `transferencia_item.custo_unitario`; séries → `em_transito`, `filial_id = NULL`.
- `GET /transferencias?situacao=&direcao=enviadas|recebidas` (produto.ver, filial ativa) → `Vec<TransferenciaSaida>`; `GET /transferencias/{id}` (visível para origem ou destino); `GET /estoque/em-transito` → itens pendentes que saem **ou** chegam na filial ativa.
- `POST /transferencias/{id}/receber` (estoque.transferir com filial ativa = **destino**, senão `PERMISSAO_NEGADA`; só `pendente`, senão `CONFLITO`; trava a linha `FOR UPDATE`): por item, `0 ≤ quantidade_recebida ≤ quantidade` (campo `itens[i].quantidade_recebida`). Movimentação `TransferenciaEntrada +quantidade` no destino com o custo da origem; se recebida < enviada, movimentação `PerdaTransito −(diferença)` no destino na mesma transação e `justificativa_perda` obrigatória. Séries recebidas → `em_estoque` no destino; não recebidas → `baixada` via `PerdaTransito`. Lote viaja (`saldo_lote` no destino).
- `POST /transferencias/{id}/cancelar` (estoque.transferir na origem; só `pendente`) → movimentações `Estorno +q` na origem pelo mesmo custo; séries voltam a `em_estoque` na origem.
- Auditoria: `criar`, `receber`, `cancelar` em `transferencia`.

- [ ] **Step 1: Testes que falham:** `transferencia_some_da_origem_e_fica_em_transito` (saldo origem cai; destino inalterado; `/estoque/em-transito` lista nas duas filiais), `receber_total_leva_custo_da_origem` (destino tem cm `6.000000`), `receber_parcial_gera_perda_com_justificativa` (sem justificativa → 422), `receber_na_origem_403`, `receber_duas_vezes_409`, `cancelar_estorna_origem` e `cancelar_recebida_409`, `destino_de_outra_empresa_422`, `series_viajam` (linha do tempo do número mostra saída origem → entrada destino), `estoquista_so_da_origem_nao_recebe` (atribuição só na origem → 403 no destino).
- [ ] **Step 2:** FAIL. **Step 3:** implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(api): transferências com trânsito, recebimento parcial e cancelamento`

---

### Task 7: App — cliente, menu por filial e decimais pt-BR

**Files:**
- Modify: `crates/app/src/cliente.rs`, `crates/app/src/estado/{mod,menu}.rs`, `crates/app/ui/app.slint` (enum `Tela`), ícones do menu
- Create: `crates/app/src/formato.rs`
- Test: `crates/app/tests/cliente.rs` (novos casos), testes unitários

**Interfaces — Produces:**
- `Cliente`: um método por rota das Tasks 3–6 (`produtos(&FiltroProdutos)`, `criar_produto`, `atualizar_produto`, `definir_minimo`, `parceiros`, `criar_parceiro`, `atualizar_parceiro`, `notas(&FiltroNotas)`, `nota`, `criar_nota`, `estornar_nota`, `saldos`, `lotes`, `series`, `ajustar`, `linha_do_tempo`, `transferencias`, `transferencia`, `criar_transferencia`, `receber_transferencia`, `cancelar_transferencia`, `em_transito`).
- `Tela` += `Produtos, Parceiros, Estoque, Notas, Transferencias`. `itens_menu`: `Produtos` e `Estoque` com `produto.ver` **efetiva** (global ∪ filial ativa); `Parceiros` com `fornecedor.ver` efetiva; `Notas` com `estoque.entrada` ou `estoque.saida` efetiva; `Transferencias` com `estoque.transferir` efetiva. Ordem: Início, Produtos, Estoque, Notas, Transferências, Parceiros, Empresa, Filiais, Usuários, Perfis, Auditoria, Sobre.
- `formato::decimal_de_texto(s: &str) -> Option<Decimal>` (aceita `10,5`, `1.234,56`, `10.5`; recusa vazio/letras) e `formato::decimal_para_texto(d: Decimal, casas: u32) -> String` (`1234.5` → `1.234,50`), `formato::moeda(d) -> String` (`R$ 1.234,50`).

- [ ] **Step 1: Testes que falham:** `decimal_aceita_virgula_e_milhar`, `decimal_recusa_lixo`, `moeda_formata_ptbr`, `menu_estoquista_tem_estoque_notas_transferencias` (Estoquista na filial ativa), `menu_sem_filial_ativa_nao_mostra_estoque` (atribuição só de filial, `filial_ativa = None`), `cliente_cria_produto_e_nota` (contra a API real, como os testes do Plano 2).
- [ ] **Step 2:** FAIL. **Step 3:** implementar. **Step 4:** PASS. Regerar `.pot` e completar `lang/en`.
- [ ] **Step 5: Commit** — `feat(app): cliente e menu de produtos e estoque`

---

### Task 8: App — telas de Produtos e Parceiros

**Files:**
- Create: `crates/app/ui/telas/{produtos,parceiros}.slint`, `crates/app/src/telas/{produtos,parceiros}.rs`
- Modify: `crates/app/ui/app.slint`, `crates/app/src/telas/{mod,shell}.rs`
- Test: unitários + `crates/app/tests/ui_produtos.rs`

**Interfaces — Consumes:** Task 7. Reusa `Tabela`, `Modal`, `CampoTexto`, `ErroCampo`, `CelulaSelo`, `rodar(Modo)`, `cliente_sessao()`.
**Produces:** `fn linha_do_produto(&ProdutoSaida) -> LinhaProduto` (unidade e rastreio traduzíveis), `fn linha_do_parceiro(&ParceiroSaida) -> LinhaParceiro` (documento mascarado como CPF/CNPJ).

- Produtos: busca com debounce simples (dispara no Enter e ao parar de digitar 400 ms), filtro ativos, “Carregar mais” por `apos_codigo`; diálogo criar/editar (unidade e rastreio em ComboBox com rótulos `@tr`, fornecedor principal em ComboBox de fornecedores ativos, EAN validado no app antes de enviar); campo “Estoque mínimo nesta filial” no diálogo quando há filial ativa. Edição só com `produto.editar` global; rastreio desabilitado na edição se a API responder `CONFLITO` em `rastreio`.
- Parceiros: tabela com selos Fornecedor/Cliente, filtro por papel, diálogo com documento CPF/CNPJ.

- [ ] **Step 1: Testes que falham:** `linha_do_produto_traduz_unidade_e_rastreio`, `linha_do_parceiro_mascara_documento`, e2e `cria_produto_com_minimo_e_busca` e `estoquista_nao_ve_botao_novo`.
- [ ] **Step 2:** FAIL. **Step 3:** implementar; renderizar PNGs temporários (claro/escuro, 1200×760 e 960×640) e corrigir o que destoar. **Step 4:** PASS. `.pot`/en.
- [ ] **Step 5: Commit** — `feat(app): telas de produtos e parceiros`

---

### Task 9: App — tela de Estoque, ajuste e linha do tempo

**Files:**
- Create: `crates/app/ui/telas/estoque.slint`, `crates/app/src/telas/estoque.rs`
- Modify: `crates/app/ui/app.slint`, `crates/app/src/telas/{mod,shell}.rs`
- Test: unitários + `crates/app/tests/ui_estoque.rs`

**Produces:** `fn linha_do_saldo(&SaldoSaida) -> LinhaSaldo` (quantidade com a casas da unidade: 0 para inteiras, até 4 para fracionáveis, sem zeros à direita; valor em moeda), `fn rotulo_movimentacao(TipoMovimentacao) -> &'static str` (chave traduzível).

- Abas “Saldos” (tabela com selo “Abaixo do mínimo”, filtro, total em valor no rodapé) e “Em trânsito”. Sem filial ativa: estado vazio “Selecione uma filial no cabeçalho”.
- Ajuste (botão visível só com `estoque.ajustar` efetiva): produto selecionado, entrada/saída, quantidade, justificativa; lote em ComboBox pré-selecionado pelo primeiro FEFO; séries por checkboxes (saída) ou texto separado por vírgula/linha (entrada).
- Linha do tempo (painel/diálogo do produto selecionado): movimentações de todas as filiais com tipo, filial, quantidade com sinal colorido, custo, nota/transferência, usuário; filtro por número de série.

- [ ] **Step 1: Testes que falham:** `linha_do_saldo_casas_por_unidade` (`10.0000` UN → `10`; `1.2500` KG → `1,25`), `rotulo_movimentacao_cobre_todos`, e2e `ajuste_atualiza_saldo` e `saldo_insuficiente_mostra_mensagem`.
- [ ] **Step 2:** FAIL. **Step 3:** implementar + PNGs. **Step 4:** PASS. `.pot`/en.
- [ ] **Step 5: Commit** — `feat(app): tela de estoque com ajuste e linha do tempo`

---

### Task 10: App — telas de Notas

**Files:**
- Create: `crates/app/ui/telas/notas.slint`, `crates/app/src/telas/notas.rs`
- Modify: `crates/app/ui/app.slint`, `crates/app/src/telas/{mod,shell}.rs`
- Test: unitários + `crates/app/tests/ui_notas.rs`

**Produces:** `fn itens_da_ui(&[ItemNotaUi], &[ProdutoSaida]) -> Result<Vec<ItemNotaEntrada>, (usize, &'static str)>` (índice do item e campo com erro, para destacar a linha), `fn total_da_nota(&[ItemNotaUi]) -> Option<Decimal>`.

- Lista com filtros tipo/período (datas `NaiveDate`: extrair de `telas/auditoria.rs` o parser `dd/mm/aaaa` para `formato::data_de_texto(&str) -> Option<NaiveDate>` e usá-lo nas duas telas), cursor “Carregar mais”.
- Nova nota (Entrada ou Saída, cada botão visível com a permissão correspondente): cabeçalho (parceiro filtrado pelo papel, número, série, chave opcional formatada em blocos de 4, emissão) e editor de itens (produto por busca, quantidade, valor unitário, lote conforme rastreio — código+validade na entrada, ComboBox FEFO na saída — séries); total recalculado ao vivo; erro da API em `itens[i].campo` destaca a linha i.
- Detalhe da nota com itens, total, selo “Estornada” e botão “Estornar” (com `estoque.ajustar`) que pede justificativa e confirmação.

- [ ] **Step 1: Testes que falham:** `itens_da_ui_aponta_item_invalido` (quantidade `"1,5"` em UN → `Err((1, "quantidade"))`), `total_ao_vivo` (2 × `"10,00"` + 1 × `"5,50"` → `25.50`), e2e `registra_entrada_e_saida` e `erro_no_item_destaca_linha`.
- [ ] **Step 2:** FAIL. **Step 3:** implementar + PNGs. **Step 4:** PASS. `.pot`/en.
- [ ] **Step 5: Commit** — `feat(app): telas de notas de entrada e saída`

---

### Task 11: App — telas de Transferências

**Files:**
- Create: `crates/app/ui/telas/transferencias.slint`, `crates/app/src/telas/transferencias.rs`
- Modify: `crates/app/ui/app.slint`, `crates/app/src/telas/{mod,shell}.rs`
- Test: unitários + `crates/app/tests/ui_transferencias.rs`

**Produces:** `fn acoes_disponiveis(&TransferenciaSaida, filial_ativa: Uuid) -> Acoes{receber: bool, cancelar: bool}` (receber só no destino e pendente; cancelar só na origem e pendente), `fn recebimento_da_ui(...) -> Result<RecebimentoEntrada, (usize, &'static str)>` (exige justificativa quando há diferença).

- Lista com abas Enviadas/Recebidas e selo de situação. Nova transferência (filial de destino em ComboBox sem a filial ativa, itens como na nota sem valor). Recebimento: por item, quantidade recebida pré-preenchida com a enviada, séries recebidas por checkbox; diferença mostra o campo de justificativa obrigatório. Cancelar com confirmação.

- [ ] **Step 1: Testes que falham:** `acoes_por_filial_e_situacao` (4 combinações), `recebimento_parcial_exige_justificativa`, e2e `envia_e_recebe_em_outra_filial` (troca a filial do cabeçalho e recebe) e `cancelar_volta_saldo`.
- [ ] **Step 2:** FAIL. **Step 3:** implementar + PNGs. **Step 4:** PASS. `.pot`/en.
- [ ] **Step 5: Commit** — `feat(app): telas de transferências`

---

### Task 12: README e fechamento

**Files:** Modify `README.md`, `crates/app/lang/*`

- [ ] **Step 1:** README: “Funcionalidades” em linguagem de quem avalia (sem “Plano N” no título), incluindo produtos, notas, estoque como livro-razão, custo médio, lote/validade/série e transferências; seção “Decisões técnicas” com 3 itens curtos: saldo mantido por trigger e só-leitura para a API; negativo impossível por `CHECK` + trava de linha; decimais como string no JSON. Roadmap atualizado (Plano 3 concluído). Rodapé de direitos reservados por último.
- [ ] **Step 2:** `.pot` regerado; `catalogo_en_cobre_todo_o_pot` e `todas_mensagens_de_erro_cobertas` passam; `cargo test --workspace` (default e `LANG=en_US.UTF-8`), clippy, fmt — PASS.
- [ ] **Step 3: Commit** — `docs: produtos e estoque no README`
