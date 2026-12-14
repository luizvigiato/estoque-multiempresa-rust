# Plano 4 — Fornecedores: situação, qualidade e documentos — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fornecedor com situação controlada (homologação, ativo, bloqueado, inativo), condições comerciais e produtos fornecidos; conferência obrigatória em toda nota de entrada; avaliações manuais; nota final e classe A/B/C com histórico mensal e ranking; documentos (certidões, contratos, XML/PDF de nota) guardados em S3/MinIO com validade e download auditado. Na API e no app.

**Architecture:** A situação do fornecedor fica em `parceiro` e a API recusa nota de entrada de quem não está `ativo`. A conferência é gravada junto com a nota de entrada (mesma transação) e alimenta a nota automática; avaliações são só-inserção. A qualidade é **calculada na leitura** por funções puras em `dominio` (sem tabela de nota materializada), com pesos e limites por empresa. Arquivos vão para um `object_store::ObjectStore` (S3/MinIO em produção, `InMemory` nos testes); o banco guarda só os metadados, com chave de objeto gerada pela API.

**Tech Stack:** Rust 1.99 (edition 2024), axum 0.8 (feature `multipart`), sqlx 0.8 (runtime), PostgreSQL 18, `rust_decimal`, `object_store` (feature `aws`), `sha2`, MinIO no compose, Slint 1.19, `rfd` (diálogos de arquivo nativos no app).

**Spec:** `docs/superpowers/specs/2026-12-11-controle-estoque-design.md` (§2, §4 “Arquivos”, §6, §7, §8, §9.3 Fornecedor, §9.5 “XML/PDF anexo”, §10). Planos anteriores: `docs/superpowers/plans/2026-12-14-plano-3-produtos-estoque.md` (padrões de rota, teste e tela).

## Global Constraints

- Tudo em pt-BR; identificadores sem acento. Commits pt-BR **sem** linhas de assinatura/coautoria.
- Consultas sqlx em runtime; toda tabela nova com `empresa_id`, RLS `USING/WITH CHECK (empresa_id = app_empresa_id())`, `UNIQUE (empresa_id, id)` e FKs compostas `(empresa_id, x_id)`.
- **Tudo auditável** (regra do usuário): toda escrita chama `auditoria::registrar` na mesma transação com antes/depois, e cada teste de escrita confere a linha de auditoria (`comum::auditados`). Download de documento é evento de leitura auditado (`acao = "baixar"`).
- Situação do fornecedor: `em_homologacao` (padrão ao criar), `ativo`, `bloqueado` (motivo obrigatório), `inativo`. Nota de **entrada** só com fornecedor `ativo` → senão `FORNECEDOR_INDISPONIVEL` (422, campo `parceiro_id`). Notas de saída (cliente) não mudam.
- Transições e permissões (globais): `em_homologacao → ativo` (homologar), `ativo → inativo` e `inativo → ativo`: `fornecedor.editar`; `em_homologacao|ativo → bloqueado` e `bloqueado → ativo|inativo`: `fornecedor.bloquear` (sair do bloqueio nunca só com editar), motivo obrigatório (texto não vazio, campo `motivo`). Transição fora da tabela → `CONFLITO` campo `situacao`.
- Conferência obrigatória em nota de entrada, proibida em saída. Data prevista padrão = emissão + `prazo_entrega_dias` (ou a emissão, se sem prazo); no prazo ⇔ `data_recebida <= data_prevista`; `data_recebida` entre emissão e hoje.
- Nota automática por conferência = média de `quantidade_conforme`, `sem_avaria`, `no_prazo` (0 ou 100), 2 casas. Nota manual por avaliação = `((preco + atendimento + documentacao) / 3 − 1) / 4 × 100`, 2 casas (notas 1–5).
- Nota final = `auto × peso + manual × (1 − peso)` sobre a janela; se só uma existe, ela vale 100%; nenhuma → sem nota e **sem classe** (não é C). Notas de nota estornada não contam. Padrões por empresa: peso automático 60%, janela 12 meses, classe A ≥ 80, B ≥ 60, C abaixo; alerta “sugerir bloqueio” abaixo de 50. Tudo em `Decimal`, nunca float.
- Documentos: até **10 MB** por arquivo, tipos `application/pdf`, `application/xml`/`text/xml`, `image/png`, `image/jpeg` (conferidos pelo conteúdo, não só pelo cabeçalho); chave do objeto `"{empresa_id}/{documento_id}"` gerada pela API, nunca derivada do nome enviado; SHA-256 gravado; remover = marcar `removido_em` (objeto fica, auditoria registra). Entidades: `parceiro` e `nota`.
- Permissões de documento: parceiro — ver `fornecedor.ver`, enviar/remover `fornecedor.editar` (globais); nota — ver `produto.ver` na filial da nota, enviar/remover `estoque.entrada` ou `estoque.saida` (conforme o tipo) na filial da nota.
- Nenhum texto visível no app sem `@tr`; códigos de erro novos com mensagem em `Mensagens.erro` e tradução `en`; `msgfmt --check` passa.
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace` passam antes de cada commit.
- Fora deste plano: foto do produto (Plano 7), relatórios/dashboard e exportação (Plano 6), seed de demonstração (Plano 7), alertas por e-mail.

## Review Focus

1. **Nota de entrada com fornecedor recém-criado, bloqueado ou inativo** → `FORNECEDOR_INDISPONIVEL` sem movimentação; parceiro só-cliente continua recebendo nota de saída (Task 3).
2. **Nota estornada** some da nota automática e do histórico; estornar não apaga a conferência (Task 4).
3. **Fornecedor sem conferências nem avaliações, ou só com dados fora da janela** → `nota: null`, `classe: null`, sem alerta (Task 1 e Task 4).
4. **Upload hostil**: nome `../../etc/passwd`, `.pdf` que é executável, arquivo vazio, 10 MB + 1 byte → chave nunca vem do nome; 422 `DADOS_INVALIDOS` campo `arquivo` / 413 `ARQUIVO_GRANDE_DEMAIS` (Task 5).
5. **Documento de nota de outra filial ou de outra empresa** → 404 no metadado e no download, sem linha `baixar` (Task 5).

---

### Task 1: Domínio — situação, conferência, avaliação, qualidade e documentos

**Files:**
- Create: `crates/dominio/src/fornecedores.rs`
- Modify: `crates/dominio/src/lib.rs`, `crates/dominio/src/erros.rs`, `crates/dominio/src/produtos.rs` (`ParceiroEntrada`/`ParceiroSaida`), `crates/dominio/src/estoque.rs` (`NotaEntrada`/`NotaSaida`), `crates/api/src/erro.rs`, `crates/app/ui/tema.slint`, `crates/app/lang/*`

**Interfaces — Produces** (`Debug, Clone, Serialize, Deserialize`, `cfg_attr(openapi, ToSchema)`; decimais como string):
- `erros::CodigoErro` += `FornecedorIndisponivel` (422), `ArquivoGrandeDemais` (413).
- `fornecedores::SituacaoFornecedor { EmHomologacao, Ativo, Bloqueado, Inativo }` (snake_case); `fn transicao(de, para) -> Option<Permissao>` — devolve a permissão exigida ou `None` se proibida (tabela das Global Constraints); `fn exige_motivo(para) -> bool` (bloqueado, e saída de bloqueado).
- `SituacaoEntrada { situacao, motivo: Option<String> }`.
- `ParceiroEntrada` += `prazo_entrega_dias: Option<i32>`, `prazo_pagamento_dias: Option<i32>` (0–365); `ParceiroSaida` += esses dois, `situacao: Option<SituacaoFornecedor>` (só fornecedor), `motivo_bloqueio: Option<String>`.
- `ConferenciaEntrada { data_prevista: Option<NaiveDate>, data_recebida: NaiveDate, quantidade_conforme: bool, sem_avaria: bool, observacao: Option<String> }`; `ConferenciaSaida { data_prevista, data_recebida, quantidade_conforme, sem_avaria, no_prazo: bool, nota: Decimal, observacao }`. `NotaEntrada` += `conferencia: Option<ConferenciaEntrada>`; `NotaSaida` += `conferencia: Option<ConferenciaSaida>`.
- `AvaliacaoEntrada { preco: u8, atendimento: u8, documentacao: u8, comentario: Option<String> }`; `AvaliacaoSaida { id, preco, atendimento, documentacao, nota: Decimal, comentario, avaliado_por_email, criado_em }`.
- `ConfigQualidade { peso_automatico: u8 (0–100), janela_meses: u8 (1–36), limite_a: Decimal, limite_b: Decimal, limite_alerta: Decimal }` com `Default` = 60/12/80/60/50 e `fn validar(&self) -> Result<(), &'static str>` (campo; `limite_a > limite_b`, tudo em 0–100).
- `Classe { A, B, C }`; funções puras: `nota_conferencia(conforme, sem_avaria, no_prazo) -> Decimal`; `nota_avaliacao(&AvaliacaoEntrada) -> Decimal`; `nota_final(auto: Option<Decimal>, manual: Option<Decimal>, peso_automatico: u8) -> Option<Decimal>`; `classe(nota: Decimal, &ConfigQualidade) -> Classe`.
- `QualidadeFornecedor { parceiro_id, nome, situacao, nota_automatica: Option<Decimal>, nota_manual: Option<Decimal>, nota: Option<Decimal>, classe: Option<Classe>, conferencias: i64, avaliacoes: i64, sugerir_bloqueio: bool }`; `MesQualidade { mes: String /* "2026-12" */, nota: Option<Decimal>, classe: Option<Classe> }`.
- `TipoEntidadeDocumento { Parceiro, Nota }`; `DocumentoSaida { id, entidade, entidade_id, tipo: String /* ex. "certidao", "contrato", "xml_nfe" */, nome_arquivo, content_type, tamanho: i64, sha256: String, validade: Option<NaiveDate>, enviado_por_email, criado_em }`.

- [ ] **Step 1: Testes que falham** em `fornecedores.rs`: `homologar_exige_editar` (`transicao(EmHomologacao, Ativo) == Some(FornecedorEditar)`), `bloquear_exige_bloquear` (`transicao(Ativo, Bloqueado) == Some(FornecedorBloquear)`, `transicao(Bloqueado, Ativo) == Some(FornecedorBloquear)`), `transicao_proibida` (`transicao(Inativo, Bloqueado)`, `transicao(Ativo, EmHomologacao)` → `None`), `nota_conferencia_media` (`(true,true,false)` → `dec!(66.67)`), `nota_avaliacao_escala` (5,5,5 → `100.00`; 1,1,1 → `0.00`; 3,4,5 → `75.00`), `nota_final_pesos` (`(Some(80), Some(50), 60)` → `68.00`; `(None, Some(50), 60)` → `50.00`; `(None, None, _)` → `None`), `classe_limites` (80 → A, 79.99 → B, 60 → B, 59.99 → C), `config_invalida` (`limite_a <= limite_b`, peso 101, janela 0 → erro), `situacao_snake_case` (`EmHomologacao` → `"em_homologacao"`).
- [ ] **Step 2:** `dcargo cargo test -p dominio` → FAIL.
- [ ] **Step 3:** Implementar; `api/src/erro.rs` mapeia os dois códigos; `Mensagens.erro`: `FORNECEDOR_INDISPONIVEL` (“Fornecedor não está ativo para receber notas de entrada.”), `ARQUIVO_GRANDE_DEMAIS` (“O arquivo passa do limite de 10 MB.”) + `en`.
- [ ] **Step 4:** `dcargo cargo test --workspace` → PASS. **Step 5: Commit** — `feat(dominio): situação e qualidade de fornecedores`

---

### Task 2: Schema — situação, condições, conferência, avaliações, configuração e documentos

**Files:**
- Create: `crates/api/migrations/0010_fornecedores.sql`
- Modify: `crates/api/tests/rls.rs` (guarda de contagem de tabelas)
- Test: `crates/api/tests/fornecedores_schema.rs`

**Interfaces — Produces:**
- `parceiro` += `situacao_fornecedor text NULL CHECK (in 4 valores)`, `motivo_bloqueio text NULL`, `prazo_entrega_dias int NULL CHECK 0..365`, `prazo_pagamento_dias int NULL CHECK 0..365`, `CHECK ((fornecedor) = (situacao_fornecedor IS NOT NULL))`, `CHECK (situacao_fornecedor <> 'bloqueado' OR motivo_bloqueio IS NOT NULL)`. Backfill: fornecedores existentes → `'ativo'` (já recebiam notas).
- `produto_fornecedor(empresa_id, parceiro_id, produto_id, PK(parceiro_id, produto_id))` — `SELECT, INSERT, DELETE`.
- `conferencia(empresa_id, nota_id PK, data_prevista date, data_recebida date, quantidade_conforme bool, sem_avaria bool, observacao text, nota numeric(5,2) CHECK 0..100)` — FK composta para `nota`; `SELECT, INSERT` só.
- `avaliacao_fornecedor(id, empresa_id, parceiro_id, preco/atendimento/documentacao smallint CHECK 1..5, nota numeric(5,2), comentario text, avaliado_por uuid, criado_em)` — `SELECT, INSERT` só.
- `config_qualidade(empresa_id PK, peso_automatico smallint, janela_meses smallint, limite_a, limite_b, limite_alerta numeric(5,2), CHECKs iguais a `ConfigQualidade::validar`)` — `SELECT, INSERT, UPDATE`; ausência = padrão.
- `documento(id, empresa_id, entidade text CHECK in ('parceiro','nota'), entidade_id uuid, filial_id uuid NULL /* filial da nota */, tipo text, nome_arquivo text, content_type text, tamanho bigint CHECK > 0, sha256 char(64), validade date NULL, chave_objeto text UNIQUE, enviado_por uuid, criado_em, removido_em timestamptz NULL, removido_por uuid NULL)` — `SELECT, INSERT, UPDATE(removido_em, removido_por)` só.

- [ ] **Step 1: Testes que falham:** `fornecedor_exige_situacao` (fornecedor sem situação ou cliente com situação → CHECK; o backfill `UPDATE ... SET situacao_fornecedor = 'ativo' WHERE fornecedor` vem antes do CHECK na migration), `bloqueado_sem_motivo_barrado` (CHECK), `avaliacao_e_conferencia_imutaveis` (como `estoque_app`: `UPDATE`/`DELETE` → `42501`), `documento_so_marca_remocao` (`UPDATE documento SET tipo = ...` → `42501`; `UPDATE ... SET removido_em` ok), `outra_empresa_invisivel` (contexto A não vê `avaliacao_fornecedor` da B).
- [ ] **Step 2:** FAIL. **Step 3:** migration (RLS + grants + `todas_tabelas_tem_rls` com a nova contagem). **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(api): schema de fornecedores, qualidade e documentos`

---

### Task 3: API — situação, condições comerciais, produtos fornecidos e bloqueio de entrada

**Files:**
- Modify: `crates/api/src/rotas/parceiros.rs`, `crates/api/src/rotas/notas.rs`, `crates/api/src/lib.rs` (rotas + `ApiDoc`), `crates/api/tests/comum/mod.rs`, testes existentes que criam fornecedor e nota de entrada (`notas.rs`, `estoque.rs`, `transferencias.rs`, `produtos.rs`), `crates/app/tests/*` que fazem o mesmo
- Test: `crates/api/tests/fornecedores.rs`

**Interfaces — Produces:**
- `POST /parceiros` cria fornecedor em `em_homologacao`; `POST`/`PUT` aceitam e devolvem prazos; `GET /parceiros?situacao=` filtra.
- `POST /parceiros/{id}/situacao` (`SituacaoEntrada`) → 200 `ParceiroSaida`. Permissão por `transicao`; motivo quando `exige_motivo`; `motivo_bloqueio` limpo ao sair de `bloqueado`; parceiro sem papel fornecedor → `DADOS_INVALIDOS` campo `situacao`. Auditoria `acao = "situacao"`, antes/depois com situação e motivo.
- `GET /parceiros/{id}/produtos` → `Vec<ProdutoSaida>` (fornecedor.ver); `PUT /parceiros/{id}/produtos` (`Vec<Uuid>`, fornecedor.editar global, substitui o conjunto; produto de outra empresa → `DADOS_INVALIDOS` campo `produtos`) → 204, auditado com antes/depois (listas de ids).
- `POST /notas` de entrada: fornecedor fora de `ativo` → `FORNECEDOR_INDISPONIVEL` campo `parceiro_id`.
- `comum::fornecedor_ativo(app, token, nome, documento) -> Uuid` (cria e homologa); helpers e testes antigos passam a usá-lo.

- [ ] **Step 1: Testes que falham:** `novo_fornecedor_em_homologacao`, `entrada_barrada_ate_homologar` (nota de entrada 422 `FORNECEDOR_INDISPONIVEL`; homologa; nota 201), `bloquear_exige_permissao_e_motivo` (perfil de teste só com `fornecedor.editar`: 403; com permissão e sem motivo: 422 campo `motivo`; com motivo: 200 e entrada barrada), `transicao_invalida_conflito` (`inativo → bloqueado` 409), `cliente_nao_tem_situacao` (422 campo `situacao`; nota de saída para cliente segue 201), `produtos_fornecidos_substitui` (PUT [a,b] depois [b] → GET devolve só b; produto da empresa B → 422), `situacao_auditada` (linha `situacao` com antes `em_homologacao` e depois `ativo`).
- [ ] **Step 2:** FAIL. **Step 3:** implementar; atualizar helpers e testes antigos para `fornecedor_ativo`. **Step 4:** `dcargo cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** — `feat(api): situação de fornecedor e bloqueio de entrada`

---

### Task 4: API — conferência, avaliações, qualidade, histórico e ranking

**Files:**
- Create: `crates/api/src/rotas/qualidade.rs`
- Modify: `crates/api/src/rotas/notas.rs`, `crates/api/src/rotas/empresa.rs`, `crates/api/src/lib.rs`, helpers de teste que criam nota de entrada
- Test: `crates/api/tests/qualidade.rs`

**Interfaces — Produces:**
- `POST /notas` de entrada exige `conferencia` (ausente → `DADOS_INVALIDOS` campo `conferencia`; em saída presente → mesmo erro); grava `conferencia` com `nota = nota_conferencia(...)` na mesma transação; `data_recebida` fora de [emissão, hoje] → campo `conferencia.data_recebida`. `NotaSaida.conferencia` preenchida em `GET /notas/{id}`.
- `POST /parceiros/{id}/avaliacoes` (`AvaliacaoEntrada`, fornecedor.editar global; notas fora de 1–5 → campo `preco`/`atendimento`/`documentacao`) → 201 `AvaliacaoSaida`, auditada; `GET /parceiros/{id}/avaliacoes` (fornecedor.ver) → mais recentes primeiro.
- `GET /parceiros/{id}/qualidade` → `QualidadeFornecedor`; `GET /parceiros/{id}/qualidade/historico` → `Vec<MesQualidade>` com os 12 meses até o atual, cada um com a janela terminando no fim daquele mês; `GET /fornecedores/qualidade` → ranking de todos os fornecedores (nota desc, sem nota por último). Todos fornecedor.ver; excluem conferências de nota `estornada`.
- `GET /empresa/qualidade` → `ConfigQualidade` (padrão se não houver linha); `PUT /empresa/qualidade` (empresa.editar global; `validar` → campo) → 200, auditado `entidade = "config_qualidade"`.
- Cálculo em `rotas/qualidade.rs`: SQL só agrega (médias por janela); nota final, classe e alerta pelas funções da Task 1.

- [ ] **Step 1: Testes que falham:** `conferencia_obrigatoria_na_entrada`, `conferencia_proibida_na_saida`, `prazo_sugerido_pelo_fornecedor` (prazo 5 dias, emissão 01/12, sem `data_prevista`, recebida 07/12 → `no_prazo == false`, `nota == 66.67`), `qualidade_combina_pesos` (conferências 100 e 66.67 → auto 83.34; avaliação 3,4,5 → manual 75; peso 60 → nota 80.00, classe A), `estorno_tira_da_nota` (estornar a nota de 66.67 → auto 100), `sem_dados_sem_classe` (`nota`/`classe` null, `sugerir_bloqueio` false), `janela_exclui_antigos` (avaliação com `criado_em` de 13 meses atrás via SQL direto como superusuário não conta), `historico_tem_12_meses`, `ranking_ordena`, `config_valida_e_auditada`, `avaliacao_auditada`.
- [ ] **Step 2:** FAIL. **Step 3:** implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(api): conferência de entrada e qualidade de fornecedores`

---

### Task 5: API — documentos em S3/MinIO

**Files:**
- Create: `crates/api/src/rotas/documentos.rs`, `crates/api/src/arquivos.rs`
- Modify: `crates/api/Cargo.toml` (`object_store` com `aws`, `sha2`, axum `multipart`), `crates/api/src/estado.rs` (`arquivos: Arc<dyn ObjectStore>`; `Estado::novo` usa `InMemory`), `crates/api/src/config.rs` + `main.rs` (`S3_ENDPOINT`, `S3_BUCKET`, `S3_REGIAO`, `S3_ACESSO`, `S3_SEGREDO`; obrigatórios no binário), `docker-compose.yml` (serviço `minio` em `127.0.0.1:9000/9001` e `minio-init` com `mc mb --ignore-existing`), `.env.example`, `crates/api/src/lib.rs`
- Test: `crates/api/tests/documentos.rs`

**Interfaces — Produces:**
- `arquivos::tipo_real(bytes: &[u8]) -> Option<&'static str>` — pelos bytes iniciais: `%PDF-` → pdf, `\x89PNG` → png, `\xFF\xD8\xFF` → jpeg, `<?xml` (após BOM/espaços) → xml.
- `POST /documentos` multipart: campos `entidade`, `entidade_id`, `tipo`, `validade` (opcional, `aaaa-mm-dd`), `arquivo`. Limite de corpo **11 MB** só nesta rota; arquivo > 10 MB → 413 `ARQUIVO_GRANDE_DEMAIS`; vazio ou `tipo_real` desconhecido → 422 campo `arquivo`; `nome_arquivo` guardado só para exibição (sem barras, ≤ 200 chars). Grava o objeto em `"{empresa_id}/{id}"` **antes** do commit; se o commit falhar, apaga o objeto. → 201 `DocumentoSaida`, auditado (`acao = "criar"`, `entidade = "documento"`, sem o conteúdo).
- `GET /documentos?entidade=&entidade_id=` → não removidos, mais novos primeiro; `GET /documentos/vencendo?dias=30` (1–365) → documentos de parceiro com validade até hoje + dias (fornecedor.ver).
- `GET /documentos/{id}/conteudo` → corpo com `Content-Type` gravado, `Content-Disposition: attachment; filename="<nome saneado>"`, `X-Content-Type-Options: nosniff`; grava auditoria `acao = "baixar"` (commit antes de responder).
- `DELETE /documentos/{id}` → 204, marca `removido_em`/`removido_por`, auditado `excluir`.
- Permissões conforme Global Constraints; nota de outra filial → 404 (mesma regra de `GET /notas/{id}`).

- [ ] **Step 1: Testes que falham** (com `InMemory`): `envia_lista_e_baixa_pdf` (sha256 confere; download devolve os mesmos bytes; linha `baixar`), `nome_malicioso_nao_vira_chave` (`../../etc/passwd.pdf` → `chave_objeto == "{empresa}/{id}"`, nome exibido sem barras), `conteudo_falso_rejeitado` (bytes `MZ...` com content-type pdf → 422 campo `arquivo`), `vazio_rejeitado`, `grande_demais_413` (10 MB + 1), `nota_de_outra_filial_404` (metadado e conteúdo; nenhuma linha `baixar`), `outra_empresa_404`, `remover_esconde_e_audita`, `vencendo_lista_so_no_prazo`, `estoquista_nao_envia_documento_de_parceiro` (403).
- [ ] **Step 2:** FAIL. **Step 3:** implementar; compose + `.env.example`; README menciona MinIO em “Rodando em 5 minutos”. **Step 4:** PASS; `docker compose up -d --build` sobe `minio` e a API envia e baixa um PDF de verdade (verificação manual com `curl`, registrada no relatório).
- [ ] **Step 5: Commit** — `feat(api): documentos em S3 com download auditado`

---

### Task 6: App — cliente, situação, condições e produtos fornecidos

**Files:**
- Modify: `crates/app/src/cliente.rs`, `crates/app/src/telas/parceiros.rs`, `crates/app/ui/telas/parceiros.slint`, `crates/app/lang/*`
- Test: `crates/app/tests/ui_fornecedores.rs`

**Interfaces — Produces:**
- `Cliente` += `mudar_situacao`, `produtos_do_fornecedor`, `definir_produtos_do_fornecedor`, `avaliar`, `avaliacoes`, `qualidade`, `historico_qualidade`, `ranking_qualidade`, `config_qualidade`, `definir_config_qualidade`, `documentos`, `documentos_vencendo`, `enviar_documento(entidade, id, tipo, validade, nome, bytes)`, `baixar_documento(id) -> Vec<u8>`, `remover_documento` — um por rota das Tasks 3–5.
- Lista de parceiros: colunas Situação (selo colorido: homologação âmbar, ativo verde, bloqueado vermelho, inativo cinza) e Classe; filtro por situação.
- Detalhe do fornecedor (página com abas, como o editor de notas): **Dados** (cadastro + prazos), **Situação** (botões das transições permitidas pela permissão do usuário; diálogo de motivo quando exigido; motivo atual visível), **Produtos** (lista + busca de produto reutilizando a do editor de itens; salvar substitui o conjunto).

- [ ] **Step 1: Teste que falha** `homologa_bloqueia_e_vincula_produtos` (e2e com API real: cria fornecedor → selo “Em homologação” → homologar → “Ativo” → bloquear sem motivo mostra erro no campo → com motivo “Bloqueado” → vincular 2 produtos e salvar → recarregar mostra os 2) e unitário `botoes_por_situacao_e_permissao` (Estoquista não vê botões; perfil só com `fornecedor.editar` vê homologar/inativar/reativar, sem bloquear).
- [ ] **Step 2:** FAIL. **Step 3:** implementar; PNGs claro/escuro 1200×760 e 960×640 conferidos (exemplo temporário, não versionado). **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(app): situação e produtos do fornecedor`

---

### Task 7: App — qualidade, avaliações, configuração e conferência na nota

**Files:**
- Modify: `crates/app/src/telas/parceiros.rs`, `crates/app/ui/telas/parceiros.slint`, `crates/app/src/telas/empresa.rs`, `crates/app/ui/telas/empresa.slint`, `crates/app/src/telas/notas/editor.rs`, `crates/app/ui/telas/notas.slint`, `crates/app/lang/*`
- Test: `crates/app/tests/ui_qualidade.rs`

**Interfaces — Produces:**
- Aba **Qualidade** do fornecedor: nota final, classe (selo A verde, B âmbar, C vermelho; “Sem dados” quando nula), notas automática e manual, contagens, aviso “Sugerimos avaliar o bloqueio” quando `sugerir_bloqueio`; histórico de 12 meses como barras simples (retângulos Slint, altura proporcional à nota, sem biblioteca de gráfico); lista de avaliações e diálogo “Nova avaliação” (três seletores 1–5 + comentário).
- Coluna Classe na lista de parceiros alimentada por `ranking_qualidade` (uma chamada por carga da lista).
- Tela Empresa: seção “Qualidade de fornecedores” (peso automático, janela, limites A/B/alerta) visível com `empresa.editar`, erros por campo.
- Editor de nota de entrada: bloco **Conferência** (data prevista preenchida com emissão + prazo do fornecedor e recalculada ao trocar parceiro ou emissão, data recebida = hoje, dois checkboxes, observação); detalhe da nota mostra a conferência e a nota dela.

- [ ] **Step 1: Teste que falha** `conferencia_e_avaliacao_mudam_classe` (e2e: fornecedor ativo com prazo 5 → nota de entrada pelo app com data prevista sugerida conferida no campo → aba Qualidade mostra nota automática → nova avaliação 5/5/5 → nota final e classe atualizadas) e unitário `barras_do_historico` (mês sem nota vira barra vazia; altura proporcional).
- [ ] **Step 2:** FAIL. **Step 3:** implementar; PNGs conferidos. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(app): qualidade de fornecedores e conferência de entrada`

---

### Task 8: App — documentos de fornecedor e anexos de nota

**Files:**
- Create: `crates/app/src/telas/documentos.rs`, `crates/app/ui/telas/documentos.slint`
- Modify: `crates/app/Cargo.toml` (`rfd`), telas de parceiros e notas, `crates/app/lang/*`, README (dependências de sistema do `rfd` no Linux, se houver)
- Test: `crates/app/tests/ui_documentos.rs`

**Interfaces — Produces:**
- Componente reutilizável `PainelDocumentos` (lista: tipo, nome, tamanho legível, validade com selo “Vence em N dias”/“Vencido”, enviado por, data; botões Enviar, Baixar, Remover conforme permissão) usado na aba **Documentos** do fornecedor e no detalhe da nota.
- Seleção e gravação de arquivo por trait `Arquivos { fn escolher(&self) -> Option<PathBuf>; fn salvar_como(&self, nome: &str) -> Option<PathBuf> }` — implementação `rfd` no app, falsa nos testes; leitura do arquivo fora da thread da UI; > 10 MB recusado no app antes de enviar (mesma mensagem do 413).
- Remover pede confirmação.

- [ ] **Step 1: Teste que falha** `envia_baixa_e_remove_documento` (e2e com API usando `InMemory`: envia PDF pelo `Arquivos` falso → aparece na lista com validade → baixa e os bytes gravados conferem → remove com confirmação → some) e unitário `tamanho_legivel` (`1536` → “1,5 KB”, `10485760` → “10 MB”).
- [ ] **Step 2:** FAIL. **Step 3:** implementar; PNGs conferidos. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(app): documentos de fornecedores e anexos de notas`

---

### Task 9: README e fechamento

**Files:** Modify `README.md`, `crates/app/lang/*`

- [ ] **Step 1:** README: em “Funcionalidades”, seção **Fornecedores** (situação com bloqueio motivado, conferência a cada entrada, avaliações, nota A/B/C com pesos configuráveis e histórico, documentos com validade e download auditado); em “Decisões técnicas”, um item: “Qualidade calculada na leitura por funções puras (sem nota materializada para desatualizar)” e um sobre arquivos (“metadados no banco, conteúdo em S3; chave gerada pela API e tipo conferido pelos bytes”). “Rodando em 5 minutos” cita o console do MinIO (`127.0.0.1:9001`). Roadmap: Plano 4 concluído. Rodapé de direitos reservados por último.
- [ ] **Step 2:** `.pot` regerado, `msgfmt --check` no `.pot` e no `en`; `cargo test --workspace` (padrão e app com `LANG=en_US.UTF-8`), clippy, fmt — PASS.
- [ ] **Step 3: Commit** — `docs: fornecedores no README`
