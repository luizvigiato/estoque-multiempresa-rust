# Plano 1 — Fundação (multiempresa, auth, permissões, auditoria) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** API funcional com empresas isoladas por RLS, filiais, usuários, perfis/permissões por filial, sessões e auditoria encadeada por hash, operada via CLI e documentada em `/docs`.

**Architecture:** Workspace Cargo (`dominio`, `api`, `cli`; `app` entra no Plano 2). Toda requisição autenticada roda numa transação que faz `SET LOCAL ROLE estoque_app` e define `app.empresa_id`/`app.usuario_id`; as políticas RLS do Postgres fazem o isolamento. Auditoria gravada na mesma transação, encadeada por SHA-256 por empresa.

**Tech Stack:** Rust 1.99 (edition 2024), axum, tokio, sqlx (postgres, `query!` + modo offline), utoipa + utoipa-swagger-ui, argon2, sha2, rand, chrono, uuid, serde, thiserror, tracing, clap. PostgreSQL 18 (para `uuidv7()`), Docker Compose.

**Spec:** `docs/superpowers/specs/2026-12-11-controle-estoque-design.md`

## Roteiro (planos seguintes, cada um com seu documento)

1. **Fundação** (este plano)
2. **App base (Slint)**: configuração do servidor, login, escolha de filial, menu lateral, tema claro/escuro, i18n gettext, telas de empresa/filiais/usuários/perfis/auditoria, tela Sobre.
3. **Produtos e estoque**: produtos, parceiros (básico), notas de entrada/saída, livro-razão, custo médio, transferências, lote/validade/série, telas.
4. **Fornecedores**: status, conferência no recebimento, avaliações, nota A/B/C, documentos com validade (MinIO/S3), telas.
5. **RH**: colaborador completo, férias, documentos, LGPD (mascaramento, `rh.dados_sensiveis`), telas.
6. **Relatórios e dashboard**: endpoints + telas, CSV/PDF.
7. **Entrega**: `seed-demo`, empacotamento `cargo-packager`, release CI, README com prints, ADRs, 2FA opcional.

## Global Constraints

- Código, identificadores de domínio, mensagens de commit e docs em **pt-BR** (sem acentos em identificadores Rust/SQL).
- Commits **sem** linhas de assinatura/coautoria.
- Nenhuma licença open source. README contém: `© Luiz Vigiato. Todos os direitos reservados. O código é público apenas para avaliação.`
- Dependências adicionadas com `cargo add` (versão mais recente estável); não fixar versões à mão.
- IDs `uuid` gerados no banco com `uuidv7()`. Datas `timestamptz` ↔ `chrono::DateTime<Utc>`.
- Erros da API sempre como JSON `{"codigo": "CODIGO_EM_MAIUSCULAS"}` + status HTTP; nunca texto livre para o usuário final.
- Toda escrita de negócio grava auditoria na mesma transação.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` passam ao fim de cada tarefa.

## Review Focus

1. **Requisição sem contexto de empresa** (bug esquecendo `SET LOCAL`): deve ver **zero** linhas, nunca todas → teste `sem_contexto_nao_ve_nada` (Tarefa 3).
2. **Acesso por ID direto a recurso de outra empresa** (`GET /filiais/{id_da_outra}`): deve responder 404, não 403 (não vazar existência) → teste `filial_de_outra_empresa_404` (Tarefa 8).
3. **Usuário desativado com sessão aberta**: próxima requisição responde 401 → teste `desativar_revoga_sessao` (Tarefa 9).
4. **Header `X-Filial-Id` de filial onde o usuário não tem atribuição** (ou de outra empresa): 403 `FILIAL_SEM_ACESSO` → teste `filial_sem_atribuicao_403` (Tarefa 7).
5. **Gravações concorrentes de auditoria na mesma empresa**: cadeia continua válida → teste `auditoria_concorrente_cadeia_valida` (Tarefa 4).

---

## Estrutura de arquivos

```
Cargo.toml                      # workspace
.gitignore  .env.example  README.md
docker-compose.yml
docker/postgres/init.sql        # cria papéis de login de dev
.github/workflows/ci.yml
crates/dominio/src/{lib.rs, documentos.rs, permissoes.rs, erros.rs}
crates/api/src/
  main.rs  lib.rs  config.rs  erro.rs  estado.rs  openapi.rs
  db/{mod.rs, tenant.rs}        # transação com contexto RLS
  auditoria.rs                  # registrar + verificar cadeia
  auth/{mod.rs, senha.rs, sessao.rs, extrator.rs, rotas.rs}
  rotas/{mod.rs, empresa.rs, filiais.rs, perfis.rs, usuarios.rs, auditoria.rs, saude.rs}
crates/api/migrations/0001_papeis.sql ... 0005_auditoria.sql
crates/api/tests/{comum/mod.rs, rls.rs, auditoria.rs, auth.rs, permissoes.rs, empresa.rs, usuarios.rs}
crates/cli/src/main.rs
```

---

### Task 1: Workspace, Docker e CI

**Files:**
- Create: `Cargo.toml`, `.gitignore`, `.env.example`, `README.md`, `docker-compose.yml`, `docker/postgres/init.sql`, `.github/workflows/ci.yml`, `crates/{dominio,api,cli}/Cargo.toml` + `src/lib.rs`/`src/main.rs` mínimos

**Interfaces:**
- Produces: variáveis `DATABASE_URL` (superusuário `postgres`, usada por migrations, testes e `query!`) e `API_DATABASE_URL` (login `estoque_api`); Postgres em `localhost:5432`, banco `estoque`.

- [ ] **Step 1:** Workspace com `resolver = "3"`, `members = ["crates/*"]`, `[workspace.package] edition = "2024"`, `[workspace.lints.clippy] pedantic = "warn"` (com `module_name_repetitions = "allow"`). `.gitignore`: `/target`, `.env`, `.ai-jail`.
- [ ] **Step 2:** `docker-compose.yml` com serviço `postgres` (`postgres:18`, senha `postgres`, volume nomeado, healthcheck `pg_isready`) montando `docker/postgres/init.sql`, que cria:
  ```sql
  CREATE ROLE estoque_app NOLOGIN;
  CREATE ROLE estoque_api LOGIN PASSWORD 'dev_api' IN ROLE estoque_app;
  CREATE DATABASE estoque;
  ```
  (Serviço `api` e MinIO entram em tarefas/planos seguintes.)
- [ ] **Step 3:** `.env.example`:
  ```
  DATABASE_URL=postgres://postgres:postgres@localhost:5432/estoque
  API_DATABASE_URL=postgres://estoque_api:dev_api@localhost:5432/estoque
  API_ENDERECO=0.0.0.0:8080
  ```
- [ ] **Step 4:** CI: job em `ubuntu-latest` com service `postgres:18` (env `POSTGRES_PASSWORD=postgres`), passo que executa `init.sql` via `psql`, instala `sqlx-cli` (`--no-default-features --features postgres`), roda `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo sqlx prepare --workspace --check`, `cargo test --workspace`. *(Substituído: o projeto usa consultas sqlx em runtime, sem prepare/.sqlx.)*
- [ ] **Step 5:** README inicial: título, uma frase do projeto, “Como rodar” (`cp .env.example .env && docker compose up -d`), aviso de direitos reservados (texto exato em Global Constraints).
- [ ] **Step 6: Verificar** — `docker compose up -d && cargo build --workspace` → compila; `docker compose exec postgres psql -U postgres -c '\du'` lista `estoque_app` e `estoque_api`.
- [ ] **Step 7: Commit** — `git commit -m "chore: workspace, docker compose e CI"`

---

### Task 2: `dominio` — validação de documentos brasileiros

**Files:**
- Create: `crates/dominio/src/documentos.rs`
- Modify: `crates/dominio/src/lib.rs` (`pub mod documentos;`)

**Interfaces:**
- Produces (todas aceitam entrada com ou sem máscara; guardam só dígitos):
  - `pub struct Cpf(String); impl Cpf { pub fn parse(s: &str) -> Result<Cpf, ErroDocumento>; pub fn digitos(&self) -> &str; pub fn mascarado(&self) -> String /* "***.456.789-**" */; }` + `Display` formatado `123.456.789-09`
  - `pub struct Cnpj(String); impl Cnpj { pub fn parse(s) -> Result<Cnpj, ErroDocumento>; pub fn digitos(&self) -> &str; pub fn raiz(&self) -> &str /* 8 primeiros */; }` + `Display` `12.345.678/0001-95`
  - `pub fn validar_ean13(s: &str) -> Result<(), ErroDocumento>`
  - `pub struct ChaveNfe(String); impl ChaveNfe { pub fn parse(s) -> Result<ChaveNfe, ErroDocumento>; }`
  - `#[derive(Debug, PartialEq, thiserror::Error)] pub enum ErroDocumento { Tamanho, DigitoVerificador, Repetido, NaoNumerico }`
  - Todos `Serialize/Deserialize` como string de dígitos (`#[serde(try_from = "String", into = "String")]`).

- [ ] **Step 1: Testes que falham** (em `documentos.rs`, `#[cfg(test)]`):
  ```rust
  #[test] fn cpf_valido() { assert_eq!(Cpf::parse("529.982.247-25").unwrap().digitos(), "52998224725"); }
  #[test] fn cpf_dv_errado() { assert_eq!(Cpf::parse("52998224724"), Err(ErroDocumento::DigitoVerificador)); }
  #[test] fn cpf_repetido() { assert_eq!(Cpf::parse("111.111.111-11"), Err(ErroDocumento::Repetido)); }
  #[test] fn cpf_mascarado() { assert_eq!(Cpf::parse("52998224725").unwrap().mascarado(), "***.982.247-**"); }
  #[test] fn cnpj_valido_e_raiz() { let c = Cnpj::parse("11.222.333/0001-81").unwrap(); assert_eq!(c.raiz(), "11222333"); assert_eq!(c.to_string(), "11.222.333/0001-81"); }
  #[test] fn cnpj_dv_errado() { assert_eq!(Cnpj::parse("11222333000180"), Err(ErroDocumento::DigitoVerificador)); }
  #[test] fn cnpj_tamanho() { assert_eq!(Cnpj::parse("123"), Err(ErroDocumento::Tamanho)); }
  #[test] fn ean_valido() { assert!(validar_ean13("7891000315507").is_ok()); }
  #[test] fn ean_invalido() { assert_eq!(validar_ean13("7891000315508"), Err(ErroDocumento::DigitoVerificador)); }
  #[test] fn chave_nfe_valida() { assert!(ChaveNfe::parse("35200714200166000187550010000000071000000076").is_ok()); }
  #[test] fn chave_nfe_dv_errado() { assert_eq!(ChaveNfe::parse("35200714200166000187550010000000071000000077"), Err(ErroDocumento::DigitoVerificador)); }
  #[test] fn letras_rejeitadas() { assert_eq!(Cpf::parse("5299822472a"), Err(ErroDocumento::NaoNumerico)); }
  ```
  Ao implementar, confirmar a chave NF-e de exemplo calculando o DV (módulo 11, pesos 2..9 da direita p/ esquerda, resto 0/1 → DV 0); se o exemplo não fechar, trocar pelo valor correto calculado e manter o teste do DV+1.
- [ ] **Step 2:** `cargo test -p dominio` → FAIL (não compila).
- [ ] **Step 3:** Implementar. Remover `.`, `-`, `/`, espaços; demais caracteres → `NaoNumerico`. Ordem de checagem: NaoNumerico → Tamanho → Repetido (CPF/CNPJ) → DigitoVerificador. CPF/CNPJ/chave: módulo 11 padrão; EAN-13: pesos 1/3.
- [ ] **Step 4:** `cargo test -p dominio` → PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat(dominio): validação de CPF, CNPJ, EAN-13 e chave NF-e"`

---

### Task 3: Schema base e RLS

**Files:**
- Create: `crates/api/migrations/0001_papeis.sql`, `0002_empresa_filial.sql`, `0003_usuarios_perfis.sql`, `0004_sessao.sql`
- Create: `crates/api/src/db/{mod.rs,tenant.rs}`, `crates/api/tests/comum/mod.rs`, `crates/api/tests/rls.rs`

**Interfaces:**
- Produces (SQL):
  - `empresa(id uuid pk default uuidv7(), razao_social text not null, nome_fantasia text not null, cnpj char(14) unique not null, inscricao_estadual text, regime_tributario text not null check in ('simples','presumido','real'), endereco jsonb not null default '{}', contatos jsonb not null default '{}', criado_em timestamptz not null default now())`
  - `filial(id, empresa_id fk, nome text, cnpj char(14) unique, endereco jsonb, matriz bool not null default false, ativa bool not null default true)` + índice único parcial `(empresa_id) where matriz`
  - `colaborador(id, empresa_id, nome text not null, cpf char(11) not null, unique(empresa_id, cpf))` — mínimo; Plano 5 amplia.
  - `usuario(id, empresa_id, colaborador_id fk unique, email text not null, senha_hash text not null, ativo bool default true, tentativas_falhas int default 0, bloqueado_ate timestamptz, ultimo_acesso timestamptz)` + `unique index on lower(email)` (global)
  - `perfil(id, empresa_id, nome text, unique(empresa_id, nome))`; `perfil_permissao(perfil_id fk on delete cascade, empresa_id, permissao text, pk(perfil_id, permissao))`
  - `atribuicao(id, empresa_id, usuario_id fk, filial_id fk null /* null = todas as filiais */, perfil_id fk)` + unique `(usuario_id, coalesce(filial_id, '00000000-0000-0000-0000-000000000000'), perfil_id)`
  - `sessao(id, empresa_id, usuario_id fk, token_hash bytea unique not null, criada_em, ultimo_uso timestamptz, expira_em timestamptz, revogada bool default false)`
  - Em **toda** tabela acima: `ENABLE ROW LEVEL SECURITY` + policy `USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id())` (em `empresa`: `id = app_empresa_id()`).
  - Função `app_empresa_id() RETURNS uuid LANGUAGE sql STABLE AS $$ SELECT NULLIF(current_setting('app.empresa_id', true), '')::uuid $$`; análoga `app_usuario_id()`.
  - `0001_papeis.sql`: cria `estoque_app` NOLOGIN se não existir (DO block) e `GRANT USAGE ON SCHEMA public`; cada migration concede ao `estoque_app` só o necessário (`SELECT, INSERT, UPDATE` em cadastros; `DELETE` só em `perfil_permissao` e `atribuicao`).
- Produces (Rust, `db/tenant.rs`):
  ```rust
  pub struct Contexto { pub empresa_id: Uuid, pub usuario_id: Option<Uuid> }
  pub async fn iniciar(pool: &PgPool, ctx: &Contexto) -> Result<Transaction<'static, Postgres>, sqlx::Error>
  ```
  Executa `SET LOCAL ROLE estoque_app` e `SELECT set_config('app.empresa_id', $1, true), set_config('app.usuario_id', $2, true)`.
- Produces (testes, `tests/comum/mod.rs`): `pub async fn criar_empresa_teste(pool: &PgPool, cnpj: &str) -> (Uuid /*empresa*/, Uuid /*filial matriz*/)` — insere direto como superusuário. CNPJs de teste válidos: `"11222333000181"` e `"45723174000110"` (confirmar DV ao implementar).

- [ ] **Step 1: Testes que falham** (`tests/rls.rs`, `#[sqlx::test(migrations = "./migrations")]`):
  - `empresa_a_nao_ve_empresa_b`: cria A e B; `iniciar(ctx A)`; `SELECT count(*) FROM filial` == 1 e `SELECT count(*) FROM empresa` == 1.
  - `nao_insere_em_outra_empresa`: com ctx A, `INSERT INTO filial(empresa_id=B, ...)` → erro contendo `row-level security`.
  - `sem_contexto_nao_ve_nada`: transação com `SET LOCAL ROLE estoque_app` e sem `set_config` → `count(*) FROM filial` == 0.
  - `nao_atualiza_outra_empresa`: com ctx A, `UPDATE filial SET nome='x' WHERE id = filial_B` → `rows_affected() == 0`.
- [ ] **Step 2:** `cargo test -p api --test rls` → FAIL.
- [ ] **Step 3:** Escrever migrations e `db/tenant.rs`.
- [ ] **Step 4:** `cargo test -p api --test rls` → PASS (4 testes).
- [ ] **Step 5: Commit** — `git commit -m "feat(api): schema base com isolamento por RLS"`

---

### Task 4: Auditoria encadeada por hash

**Files:**
- Create: `crates/api/migrations/0005_auditoria.sql`, `crates/api/src/auditoria.rs`, `crates/api/tests/auditoria.rs`

**Interfaces:**
- Consumes: `db::tenant::iniciar`, `Contexto`.
- Produces (SQL): `auditoria(id bigint generated always as identity pk, empresa_id uuid not null, usuario_id uuid, filial_id uuid, ip inet, acao text not null, entidade text not null, entidade_id text not null, antes jsonb, depois jsonb, criado_em timestamptz not null, hash_anterior bytea not null, hash bytea not null)`; RLS como as demais; `estoque_app` tem **apenas** `SELECT, INSERT`.
- Produces (Rust):
  ```rust
  pub struct Evento<'a> { pub acao: &'a str, pub entidade: &'a str, pub entidade_id: String,
      pub antes: Option<serde_json::Value>, pub depois: Option<serde_json::Value>,
      pub filial_id: Option<Uuid>, pub ip: Option<IpAddr> }
  pub async fn registrar(tx: &mut PgConnection, ctx: &Contexto, ev: Evento<'_>) -> Result<(), sqlx::Error>
  pub async fn verificar(tx: &mut PgConnection, empresa_id: Uuid) -> Result<Option<i64 /* primeiro id inválido */>, sqlx::Error>
  ```
- Algoritmo de `registrar` (não determinado pela assinatura):
  1. `SELECT pg_advisory_xact_lock(hashtextextended($empresa_id::text, 0))`.
  2. `hash_anterior` = `hash` do último registro da empresa (`ORDER BY id DESC LIMIT 1`) ou 32 bytes zero.
  3. `criado_em = Utc::now()` truncado a microssegundos.
  4. `hash = sha256(texto)` onde `texto` = campos unidos por `\n` nesta ordem: `empresa_id, usuario_id|"", filial_id|"", ip|"", acao, entidade, entidade_id, antes json|"", depois json|"", criado_em.to_rfc3339_opts(Micros, true), hex(hash_anterior)`. JSON serializado por `serde_json::to_string` (sem feature `preserve_order` → chaves ordenadas; garante igualdade após ida e volta pelo JSONB).
  5. `verificar` percorre a empresa por `id` recalculando; retorna o primeiro `id` divergente.

- [ ] **Step 1: Testes que falham:**
  - `cadeia_valida`: 3 `registrar` → `verificar` == `None`.
  - `adulteracao_detectada`: 3 registros; como superusuário `UPDATE auditoria SET depois='{"x":1}' WHERE id = <segundo>` → `verificar` == `Some(<segundo id>)`.
  - `app_nao_altera_auditoria`: com `iniciar`, `UPDATE auditoria ...` e `DELETE FROM auditoria` → erro `permission denied`.
  - `auditoria_concorrente_cadeia_valida`: 20 tarefas `tokio::spawn` registrando em paralelo na mesma empresa (cada uma em sua transação + commit) → `verificar` == `None` e `count` == 20.
- [ ] **Step 2:** `cargo test -p api --test auditoria` → FAIL.
- [ ] **Step 3:** Implementar migration e `auditoria.rs` (`cargo add -p api sha2 hex`).
- [ ] **Step 4:** `cargo test -p api --test auditoria` → PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat(api): auditoria imutável encadeada por hash"`

---

### Task 5: Esqueleto da API — estado, erros, OpenAPI, saúde

**Files:**
- Create: `crates/api/src/{main.rs,lib.rs,config.rs,erro.rs,estado.rs,openapi.rs,rotas/mod.rs,rotas/saude.rs}`, `crates/dominio/src/erros.rs`

**Interfaces:**
- Produces:
  - `dominio::erros::CodigoErro` — enum `Serialize` em `SCREAMING_SNAKE_CASE`: `NaoAutenticado, CredenciaisInvalidas, UsuarioBloqueado, PermissaoNegada, FilialSemAcesso, NaoEncontrado, Conflito, DadosInvalidos, Interno`. (Planos seguintes adicionam variantes.)
  - `api::erro::ErroApi { codigo: CodigoErro, campo: Option<String> }` com `IntoResponse` (status: 401, 401, 423, 403, 403, 404, 409, 422, 500) e corpo `{"codigo": "...", "campo": ...}`; `From<sqlx::Error>` mapeia `RowNotFound`→`NaoEncontrado`, violação unique (`23505`)→`Conflito`, resto→`Interno` com `tracing::error!`.
  - `api::estado::Estado { pub pool: PgPool }` (Clone).
  - `pub fn api::app(estado: Estado) -> axum::Router` — monta rotas, `/docs` (Swagger UI) e `/openapi.json`, `TraceLayer`.
  - `GET /saude` → `200 {"status":"ok"}` após `SELECT 1`.
  - `config.rs`: lê `API_DATABASE_URL`, `API_ENDERECO` do ambiente (`dotenvy`).
- Teste helper (em `tests/comum/mod.rs`): `pub async fn chamar(app: &Router, metodo, uri, token: Option<&str>, filial: Option<Uuid>, corpo: Option<Value>) -> (StatusCode, Value)` via `tower::ServiceExt::oneshot`.

- [ ] **Step 1: Teste que falha** (`tests/saude.rs`): `saude_ok` → `(200, {"status":"ok"})`; `openapi_lista_saude` → `GET /openapi.json` contém `paths["/saude"]`.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar. **Step 4:** PASS; `cargo run -p api` e abrir `http://localhost:8080/docs` mostra Swagger.
- [ ] **Step 5: Commit** — `git commit -m "feat(api): esqueleto axum com erros padronizados e OpenAPI"`

---

### Task 6: Autenticação — login, sessão, logout

**Files:**
- Create: `crates/api/migrations/0006_funcoes_auth.sql`, `crates/api/src/auth/{mod.rs,senha.rs,sessao.rs,extrator.rs,rotas.rs}`, `crates/api/tests/auth.rs`

**Interfaces:**
- Produces (SQL, `SECURITY DEFINER`, `SET search_path = public`, `EXECUTE` só para `estoque_app`):
  - `auth_buscar_usuario(p_email text) RETURNS TABLE(id uuid, empresa_id uuid, senha_hash text, ativo bool, tentativas_falhas int, bloqueado_ate timestamptz)` — busca por `lower(email)`.
  - `auth_buscar_sessao(p_token_hash bytea) RETURNS TABLE(sessao_id uuid, usuario_id uuid, empresa_id uuid)` — só sessões não revogadas, `expira_em > now()`, `ultimo_uso > now() - interval '8 hours'`, usuário ativo; atualiza `ultimo_uso`.
- Produces (Rust):
  - `senha::gerar_hash(senha: &str) -> String` (Argon2id, parâmetros padrão da crate), `senha::conferir(senha: &str, hash: &str) -> bool`.
  - `sessao::novo_token() -> (String /*base64url de 32 bytes aleatórios*/, Vec<u8> /*sha256*/)`.
  - Extrator `Autenticado { pub ctx: Contexto, pub sessao_id: Uuid }` — lê `Authorization: Bearer <token>`; falha → `NaoAutenticado`.
  - Regras: senha errada incrementa `tentativas_falhas`; ao chegar a **5**, `bloqueado_ate = now() + 15 min` e zera contador; login bloqueado → `UsuarioBloqueado`; sucesso zera contador e grava `ultimo_acesso`. Sessão expira em **30 dias** absolutos e **8 h** sem uso.
  - Rotas: `POST /auth/login {email, senha}` → `200 {token, expira_em}`; `POST /auth/logout` → `204` (revoga sessão).
  - Auditoria: `login` (sucesso), `login_falha` (usuário conhecido), `logout`. E-mail desconhecido → só `tracing::warn!`. Resposta para e-mail desconhecido e senha errada é idêntica (`CredenciaisInvalidas`).
- Helper de teste: `pub async fn criar_usuario_teste(pool, empresa_id, email, senha, permissoes: &[&str], filial: Option<Uuid>) -> Uuid` (cria colaborador, usuário, perfil com as permissões e atribuição) e `pub async fn login(app, email, senha) -> String`.

- [ ] **Step 1: Testes que falham** (`tests/auth.rs`):
  - `login_ok_e_eu` (ok após Tarefa 7; aqui: `login_ok` → 200 com `token` não vazio).
  - `senha_errada_401` → `{"codigo":"CREDENCIAIS_INVALIDAS"}`; `email_desconhecido_401` → mesmo corpo.
  - `bloqueia_apos_5_falhas`: 5 erradas, 6ª com senha **certa** → 423 `USUARIO_BLOQUEADO`.
  - `logout_invalida_token`: login, logout 204, `POST /auth/logout` de novo com mesmo token → 401.
  - `sem_token_401`, `token_lixo_401`.
  - `login_gera_auditoria`: após login, `count(*) FROM auditoria WHERE acao='login'` == 1.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar (`cargo add -p api argon2 rand base64`). **Step 4:** PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat(api): login com Argon2, sessões opacas e bloqueio por tentativas"`

---

### Task 7: Permissões e filial ativa

**Files:**
- Create: `crates/dominio/src/permissoes.rs`, `crates/api/src/auth/permissoes.rs`, `crates/api/tests/permissoes.rs`
- Modify: `crates/api/src/auth/extrator.rs`, `crates/api/src/auth/rotas.rs` (`GET /auth/eu`)

**Interfaces:**
- Produces (`dominio::permissoes`):
  - `enum Permissao` serializada como string, com `pub fn todas() -> &'static [Permissao]`: `empresa.editar, usuario.gerenciar, auditoria.ver, produto.ver, produto.editar, estoque.entrada, estoque.saida, estoque.ajustar, estoque.transferir, fornecedor.ver, fornecedor.editar, fornecedor.bloquear, rh.ver, rh.editar, rh.dados_sensiveis, relatorio.ver`.
  - `pub fn perfis_padrao() -> Vec<(&'static str, Vec<Permissao>)>`: **Administrador** = todas; **Gerente** = todas exceto `empresa.editar, usuario.gerenciar, rh.dados_sensiveis`; **Estoquista** = `produto.ver, estoque.entrada, estoque.saida, estoque.transferir, fornecedor.ver`; **RH** = `rh.ver, rh.editar, rh.dados_sensiveis`; **Consulta** = `produto.ver, fornecedor.ver, relatorio.ver`.
- Produces (api): `Autenticado` passa a carregar `filial_ativa: Option<Uuid>` (header `X-Filial-Id`) e `permissoes: HashSet<Permissao>` efetivas = permissões das atribuições com `filial_id IS NULL` ∪ (se houver filial ativa) das atribuições daquela filial. Header com filial sem nenhuma atribuição aplicável (nem global) ou inexistente na empresa → 403 `FILIAL_SEM_ACESSO`.
  - `impl Autenticado { pub fn exigir(&self, p: Permissao) -> Result<(), ErroApi> }` → `PermissaoNegada`.
  - `GET /auth/eu` → `{usuario:{id,email,nome}, empresa:{id,nome_fantasia}, atribuicoes:[{filial_id, filial_nome, perfil, permissoes:[..]}]}`.
  - Permissões gravadas no banco que não existem em `Permissao` são ignoradas (log `warn`).

- [ ] **Step 1: Testes que falham** (`tests/permissoes.rs`, via `GET /auth/eu`; o cálculo das permissões efetivas fica numa função pura `permissoes_efetivas(atribuicoes: &[AtribuicaoCarregada], filial_ativa: Option<Uuid>) -> HashSet<Permissao>` testada por unit test):
  - `perfis_padrao_validos` (unit em `dominio`): todo perfil só contém permissões de `todas()`; Administrador tem `todas().len()` itens.
  - `eu_lista_atribuicoes`: usuário com perfil global e outro na filial X → `atribuicoes.len() == 2`.
  - `filial_sem_atribuicao_403`: usuário só com atribuição na filial X manda `X-Filial-Id: Y` → 403 `FILIAL_SEM_ACESSO`; filial de outra empresa → 403 idem.
  - `permissao_por_filial`: atribuição `estoque.ajustar` só na filial X; `Autenticado` com filial X contém, com filial Y (com outra atribuição) não contém.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat: permissões granulares por filial e endpoint /auth/eu"`

---

### Task 8: Empresa e filiais

**Files:**
- Create: `crates/api/src/rotas/{empresa.rs,filiais.rs}`, `crates/api/tests/empresa.rs`

**Interfaces:**
- Consumes: `Autenticado::exigir`, `auditoria::registrar`, `dominio::documentos::Cnpj`.
- Produces:
  - `GET /empresa` (qualquer autenticado) / `PUT /empresa` (`empresa.editar`) — campos da tabela `empresa` exceto `id, cnpj, criado_em` são editáveis.
  - `GET /filiais` (qualquer autenticado; lista todas da empresa) · `POST /filiais` · `PUT /filiais/{id}` (`empresa.editar`). DTOs `FilialEntrada {nome, cnpj, endereco}` / `FilialSaida {id, nome, cnpj, endereco, matriz, ativa}` em `dominio`.
  - Validação: CNPJ válido (`DadosInvalidos`, `campo:"cnpj"`) e mesma raiz da matriz (`DadosInvalidos`, `campo:"cnpj"`); CNPJ repetido → 409. Desativar a matriz → 422.
  - Toda escrita: auditoria com `antes`/`depois` (entidade `empresa`/`filial`).

- [ ] **Step 1: Testes que falham:**
  - `cria_filial_mesma_raiz`: matriz `11222333000181`; POST filial com `11222333000262` (confirmar DV) → 201; auditoria `acao='criar', entidade='filial'` com `depois.cnpj`.
  - `rejeita_raiz_diferente` → 422 `campo:"cnpj"`.
  - `sem_permissao_403`: usuário Consulta → POST 403 `PERMISSAO_NEGADA`.
  - `filial_de_outra_empresa_404`: `PUT /filiais/{id_empresa_B}` com usuário admin de A → 404.
  - `put_empresa_audita_antes_depois`: altera `nome_fantasia`; auditoria tem `antes.nome_fantasia` antigo e `depois.nome_fantasia` novo.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat(api): cadastro de empresa e filiais com auditoria"`

---

### Task 9: Perfis e usuários

**Files:**
- Create: `crates/api/src/rotas/{perfis.rs,usuarios.rs}`, `crates/api/tests/usuarios.rs`

**Interfaces:**
- Todas exigem `usuario.gerenciar` (atribuição global).
- `GET/POST /perfis`, `PUT /perfis/{id}` — `{nome, permissoes:[...]}`; permissão desconhecida → 422 `campo:"permissoes"`. `DELETE /perfis/{id}` → 409 se houver atribuição usando.
- `GET /usuarios` (com `nome`, `email`, `ativo`, atribuições) · `POST /usuarios {nome, cpf, email, senha, atribuicoes:[{filial_id|null, perfil_id}]}` — cria colaborador mínimo + usuário; senha mínima **10** caracteres (`campo:"senha"`); CPF via `Cpf::parse`.
- `PUT /usuarios/{id}/atribuicoes` (substitui todas) · `POST /usuarios/{id}/desativar` (revoga todas as sessões na mesma transação) · `POST /usuarios/{id}/reativar`.
- Usuário não pode desativar a si mesmo nem remover a própria `usuario.gerenciar` → 422.
- Auditoria em todas as escritas; **senha nunca entra em `antes`/`depois`**.

- [ ] **Step 1: Testes que falham:**
  - `cria_usuario_e_loga`: POST usuário → 201; login com ele → 200.
  - `email_duplicado_409` (inclusive com caixa diferente, `A@x.com` vs `a@x.com`).
  - `desativar_revoga_sessao`: usuário B loga; admin desativa B; `GET /auth/eu` com token de B → 401.
  - `nao_desativa_a_si_mesmo_422`.
  - `auditoria_sem_senha`: após criar usuário, nenhum `depois::text` em `auditoria` contém a senha usada.
  - `perfil_permissao_desconhecida_422`.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat(api): gestão de perfis e usuários"`

---

### Task 10: Consulta e verificação da auditoria

**Files:**
- Create: `crates/api/src/rotas/auditoria.rs`
- Modify: `crates/api/tests/auditoria.rs`

**Interfaces:**
- `GET /auditoria?entidade=&entidade_id=&usuario_id=&de=&ate=&antes_de_id=&limite=` (`auditoria.ver`) → `{itens:[{id, criado_em, usuario_id, usuario_email, acao, entidade, entidade_id, antes, depois, ip}], proximo: Option<i64>}`; paginação por cursor `antes_de_id` decrescente; `limite` padrão 50, máx 200.
- `GET /auditoria/verificar` (`auditoria.ver`) → `{valida: bool, primeiro_invalido: Option<i64>}`; a própria verificação é auditada (`acao='verificar'`).

- [ ] **Step 1: Testes que falham:** `lista_filtrada_por_entidade`; `paginacao_cursor` (60 eventos, limite 50 → 50 itens + `proximo`, segunda página 10 itens e `proximo` nulo); `verificar_endpoint_valida`; `auditoria_sem_permissao_403`.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `git commit -m "feat(api): consulta e verificação da trilha de auditoria"`

---

### Task 11: CLI, imagem Docker da API e README

**Files:**
- Create: `crates/cli/src/main.rs`, `Dockerfile` (multi-stage, build com `SQLX_OFFLINE=true`), `.sqlx/` (gerado) *(Substituído: o projeto usa consultas sqlx em runtime, sem prepare/.sqlx.)*
- Modify: `docker-compose.yml` (serviço `api` dependente do `postgres` saudável), `README.md`

**Interfaces:**
- `estoque-cli migrate` — roda `sqlx::migrate!("../api/migrations")` com `DATABASE_URL`.
- `estoque-cli criar-empresa --razao-social --nome-fantasia --cnpj --regime --admin-nome --admin-cpf --admin-email` — pede senha no terminal (`rpassword`), cria empresa, filial matriz (mesmo CNPJ), os 5 `perfis_padrao()`, colaborador+usuário admin com atribuição global de Administrador, e auditoria `acao='criar', entidade='empresa'` com `usuario_id` nulo. Tudo numa transação.
- Expõe a lógica como `pub async fn criar_empresa(pool: &PgPool, dados: NovaEmpresa) -> anyhow::Result<Uuid>` em `crates/cli/src/lib.rs` para teste.

- [ ] **Step 1: Teste que falha** (`crates/cli/tests/criar_empresa.rs`, `#[sqlx::test(migrations = "../api/migrations")]`): `cria_empresa_completa` → 1 filial `matriz=true`, 5 perfis, 1 usuário, `auditoria::verificar` == `None`; `cnpj_invalido_erro`.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar; gerar `.sqlx` com `cargo sqlx prepare --workspace`. **Step 4:** PASS. *(Substituído: o projeto usa consultas sqlx em runtime, sem prepare/.sqlx.)*
- [ ] **Step 5: Verificação ponta a ponta:** `docker compose up -d --build`; `cargo run -p cli -- migrate`; `cargo run -p cli -- criar-empresa ...`; `curl -X POST localhost:8080/auth/login -d '{...}' -H 'content-type: application/json'` → 200 com token; `curl localhost:8080/auth/eu -H "authorization: Bearer $T"` → JSON com perfil Administrador.
- [ ] **Step 6:** README: seção “Rodando em 5 minutos” com os comandos acima e link para `/docs`.
- [ ] **Step 7: Commit** — `git commit -m "feat(cli): migrate e criar-empresa; API no docker compose"`
