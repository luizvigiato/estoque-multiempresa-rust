# Plano 2 — App desktop (Slint) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** App desktop nativo em Slint que consome a API do Plano 1: configuração do servidor, login, escolha de filial, menu lateral por permissão, tema claro/escuro, textos traduzíveis, e as telas de Empresa, Filiais, Usuários, Perfis, Auditoria e Sobre.

**Architecture:** Crate `app` com três camadas: `cliente` (HTTP assíncrono, tipos do `dominio`), `estado` (lógica pura e testável: sessão, menu, mapeamento de erros, formulários) e `ui/*.slint` (somente apresentação). Um runtime tokio roda em thread própria; callbacks da UI disparam tarefas e devolvem resultados com `slint::Weak::upgrade_in_event_loop`. Nenhuma mudança na API.

**Tech Stack:** Rust 1.99, Slint 1.19 (`slint`, `slint-build`, `i-slint-backend-testing` em testes), reqwest (rustls, json), tokio, directories, serde_json. Traduções: `@tr()` + gettext via `slint_build::CompilerConfiguration::with_bundled_translations`.

**Spec:** `docs/superpowers/specs/2026-12-11-controle-estoque-design.md` (§10 App)

## Global Constraints

- Nenhum endpoint novo ou alterado na API (pedido do usuário). O app usa só o que existe.
- Todo texto visível em `.slint` passa por `@tr("...")`, com o texto-fonte em pt-BR. Mensagens de erro vêm do **código** (`CodigoErro`) e são traduzidas no `.slint` (global `Mensagens`), nunca texto livre da API.
- Tipos de requisição/resposta vêm de `dominio` (nunca redefinir DTOs no app).
- Token de sessão só em memória (nunca gravado em disco). Arquivo de config guarda só `url_api` e `tema`.
- Tela “Sobre” com o widget `AboutSlint` (exigência da licença royalty-free do Slint).
- Visual: moderno, limpo, empresarial. Paleta via global `Tema` (claro/escuro), cantos arredondados, espaçamento consistente (múltiplos de 4 px), fonte padrão do sistema.
- Itens de menu e botões de escrita só aparecem se o usuário tiver a permissão (a API continua sendo a fonte da verdade).
- Commits em pt-BR, sem trailers de assinatura/coautoria. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` passam ao fim de cada tarefa.

## Review Focus

1. **API fora do ar / URL errada**: tela mostra mensagem traduzível de falha de conexão e não trava a UI → teste `erro_de_rede_vira_erro_cliente_rede` (Task 2) + `mensagem_para_erro` (Task 3).
2. **Sessão expirada no meio do uso (401)**: app volta para o login preservando a URL → teste `nao_autenticado_encerra_sessao` (Task 3).
3. **Usuário sem nenhuma permissão de menu**: tela inicial vazia amigável, sem crash → teste `menu_sem_permissoes_so_tem_inicio` (Task 3).
4. **Arquivo de config ausente ou corrompido**: app abre com padrões (`http://localhost:8080`, tema claro) → teste `config_corrompida_usa_padrao` (Task 1).
5. **Duplo clique em “Salvar”**: uma requisição por vez por formulário → estado `ocupado` testado em `formulario_ocupado_bloqueia_envio` (Task 3).

---

## Estrutura de arquivos

```
crates/app/
  Cargo.toml  build.rs
  src/main.rs            # inicia runtime tokio + janela
  src/lib.rs             # pub mod config, cliente, estado; (ui gerada via slint::include_modules!)
  src/config.rs          # Config { url_api, tema } em <config_dir>/config.json
  src/cliente.rs         # Cliente HTTP
  src/estado/{mod.rs, sessao.rs, menu.rs, erros.rs, formulario.rs}
  src/telas/{mod.rs, shell.rs, empresa.rs, filiais.rs, usuarios.rs, perfis.rs, auditoria.rs}  # ligação Rust↔Slint
  ui/app.slint           # AppWindow (exporta tudo)
  ui/tema.slint          # global Tema (cores claro/escuro), global Mensagens (códigos → @tr)
  ui/componentes/*.slint # Botao, CampoTexto, Tabela, Cartao, Dialogo, Aviso
  ui/telas/*.slint       # configuracao, login, inicio, empresa, filiais, usuarios, perfis, auditoria, sobre
  lang/estoque.pot       # template gerado pelo slint-tr-extractor
  tests/cliente.rs       # cliente contra a API real em processo
  tests/ui.rs            # smoke com i-slint-backend-testing
```

---

### Task 1: Crate `app`, build Slint, traduções e config

**Files:** Create `crates/app/{Cargo.toml,build.rs,src/main.rs,src/lib.rs,src/config.rs,ui/app.slint,ui/tema.slint,lang/estoque.pot}`; Modify `.github/workflows/ci.yml` (instalar `libfontconfig1-dev libxkbcommon-dev` antes do build).

**Interfaces:**
- Produces: `app::config::{Config { pub url_api: String, pub tema: Tema }, Tema { Claro, Escuro }}` com `Config::carregar_de(caminho: &Path) -> Config` (ausente/corrompido → `Config::default()`), `Config::salvar_em(&self, caminho: &Path) -> io::Result<()>`, `Config::caminho_padrao() -> PathBuf` (`directories::ProjectDirs::from("br", "estoque", "estoque-app")`, arquivo `config.json`). Default: `url_api = "http://localhost:8080"`, `tema = Claro`.
- `ui/tema.slint`: `export global Tema { in-out property <bool> escuro; out property <color> fundo, superficie, borda, texto, texto-suave, primaria, primaria-texto, perigo, sucesso; }` (valores derivados de `escuro`); `export global Mensagens { pure public function erro(codigo: string) -> string }` cobrindo todos os `CodigoErro` + `"REDE"` + `"INESPERADO"` com `@tr`.
- `build.rs`: `slint_build::compile_with_config("ui/app.slint", CompilerConfiguration::new().with_bundled_translations("lang"))`.

- [ ] **Step 1: Testes que falham** (`config.rs`): `config_ausente_usa_padrao`, `config_corrompida_usa_padrao` (arquivo com `{lixo`), `salvar_e_carregar_ida_e_volta` (tempdir; `tema = Escuro`, url custom).
- [ ] **Step 2:** rodar → FAIL. **Step 3:** implementar; `AppWindow` mínima (título `@tr("Estoque")`) abre via `cargo run -p app`.
- [ ] **Step 4:** `cargo test -p app` PASS; `cargo build -p app` ok; gerar `lang/estoque.pot` com `slint-tr-extractor` (documentar o comando no README de desenvolvimento).
- [ ] **Step 5: Commit** — `feat(app): crate Slint com tema, mensagens traduzíveis e configuração`

---

### Task 2: Cliente HTTP

**Files:** Create `crates/app/src/cliente.rs`, `crates/app/tests/cliente.rs`.

**Interfaces:**
- `pub enum ErroCliente { Api { codigo: CodigoErro, campo: Option<String> }, Rede, Inesperado(u16) }` (`Display` = código em texto, ex. `"REDE"`, `"CREDENCIAIS_INVALIDAS"` — é a chave passada a `Mensagens.erro`).
- `#[derive(Clone)] pub struct Cliente` (reqwest com timeout 10 s) com `pub fn novo(url_api: &str) -> Cliente`, `pub fn com_token(&self, token: String) -> Cliente`, `pub fn com_filial(&self, filial: Option<Uuid>) -> Cliente` e métodos `async` (retornam `Result<_, ErroCliente>`, tipos do `dominio`):
  `saude() -> ()`, `login(&PedidoLogin) -> RespostaLogin`, `logout()`, `eu() -> RespostaEu`, `empresa() -> EmpresaSaida`, `atualizar_empresa(&EmpresaEntrada) -> EmpresaSaida`, `filiais() -> Vec<FilialSaida>`, `criar_filial(&FilialEntrada) -> FilialSaida`, `atualizar_filial(Uuid, &FilialAtualizacao) -> FilialSaida`, `perfis() -> Vec<PerfilSaida>`, `criar_perfil(&PerfilEntrada) -> PerfilSaida`, `atualizar_perfil(Uuid, &PerfilEntrada) -> PerfilSaida`, `excluir_perfil(Uuid)`, `usuarios() -> Vec<UsuarioSaida>`, `criar_usuario(&UsuarioEntrada) -> UsuarioSaida`, `atualizar_atribuicoes(Uuid, &AtribuicoesEntrada) -> UsuarioSaida`, `desativar_usuario(Uuid)`, `reativar_usuario(Uuid)`, `auditoria(&FiltroAuditoria) -> PaginaAuditoria`, `verificar_auditoria() -> ResultadoVerificacao`.
  (Confira os tipos de retorno exatos nos handlers da API e ajuste; não mude a API.)
- Corpo de erro JSON da API → `Api{codigo,campo}`; falha de conexão/timeout → `Rede`; status sem corpo JSON reconhecível → `Inesperado(status)`.

- [ ] **Step 1: Testes que falham** (`tests/cliente.rs`, `#[sqlx::test(migrations = "../api/migrations")]`; sobe `api::app(Estado{pool})` com `axum::serve` em `127.0.0.1:0` numa task; usa helpers equivalentes aos de `crates/api/tests/comum` — copie só o necessário para criar empresa/usuário):
  `login_e_eu_ok`, `credenciais_invalidas_vira_erro_api` (codigo `CredenciaisInvalidas`), `erro_de_rede_vira_erro_cliente_rede` (URL `http://127.0.0.1:1`), `cria_e_lista_filial`, `conflito_e_campo_preservados` (CNPJ repetido → `Api{Conflito,..}`; CNPJ inválido → `campo == Some("cnpj")`), `filial_header_enviado` (usuário só com atribuição na filial X: `com_filial(Some(Y))` → `FilialSemAcesso`).
- [ ] **Step 2:** FAIL. **Step 3:** implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(app): cliente HTTP tipado com erros por código`

---

### Task 3: Estado da aplicação (lógica pura)

**Files:** Create `crates/app/src/estado/{mod.rs,sessao.rs,menu.rs,erros.rs,formulario.rs}`.

**Interfaces:**
- `pub enum Tela { Configuracao, Login, Inicio, Empresa, Filiais, Usuarios, Perfis, Auditoria, Sobre }`.
- `pub struct Sessao { pub token: String, pub eu: RespostaEu, pub filial_ativa: Option<Uuid> }` com `fn permissoes(&self) -> HashSet<Permissao>` (globais ∪ filial ativa — mesma regra da API) e `fn permissoes_globais(&self) -> HashSet<Permissao>`; `fn filiais_disponiveis(&self) -> Vec<(Option<Uuid>, String)>` (global → “Todas as filiais”/None primeiro).
- `pub fn itens_menu(s: &Sessao) -> Vec<Tela>`: sempre `Inicio`, `Sobre`; `Empresa` e `Filiais` sempre (leitura liberada a autenticados); `Usuarios` e `Perfis` se `usuario.gerenciar` global; `Auditoria` se `auditoria.ver` global. Ordem: Inicio, Empresa, Filiais, Usuarios, Perfis, Auditoria, Sobre.
- `pub fn pode_editar_empresa(s) -> bool` (`empresa.editar` global).
- `pub enum Efeito { Nenhum, EncerrarSessao }` e `pub fn tratar_erro(e: &ErroCliente) -> (String /*chave p/ Mensagens*/, Option<String> /*campo*/, Efeito)`: `Api{NaoAutenticado}` → `EncerrarSessao`.
- `pub struct Formulario { ocupado: bool }` com `fn iniciar_envio(&mut self) -> bool` (false se já ocupado) e `fn concluir(&mut self)`.

- [ ] **Step 1: Testes que falham:** `menu_admin_completo` (todas as permissões globais → 7 telas na ordem), `menu_estoquista` (perfil Estoquista global → Inicio, Empresa, Filiais, Sobre), `menu_sem_permissoes_so_tem_inicio` (→ Inicio, Empresa, Filiais, Sobre), `permissao_de_filial_nao_libera_menu_global` (`usuario.gerenciar` só na filial X com filial ativa X → sem Usuarios), `nao_autenticado_encerra_sessao`, `mensagem_para_erro` (`Rede` → `"REDE"`), `formulario_ocupado_bloqueia_envio`.
- [ ] **Step 2:** FAIL. **Step 3:** implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(app): estado da sessão, menu por permissão e tratamento de erros`

---

### Task 4: Shell — configuração, login, escolha de filial, menu, tema, Sobre

**Files:** Create `ui/componentes/{botao,campo_texto,cartao,aviso,dialogo}.slint`, `ui/telas/{configuracao,login,inicio,sobre}.slint`, `src/telas/{mod.rs,shell.rs}`, `tests/ui.rs`; Modify `ui/app.slint`, `src/main.rs`.

**Comportamento:**
- Primeira execução (sem config salva) ou URL inválida → tela Configuração (campo URL, botão “Testar conexão” chama `saude`, “Salvar”). Depois → Login (e-mail, senha, “Entrar”; link “Configurar servidor”).
- Após login: `eu()`; se o usuário tiver atribuição global, filial ativa inicial = None (“Todas as filiais”); senão, a primeira filial atribuída. Seletor de filial no cabeçalho (ComboBox) troca `filial_ativa` e recalcula menu.
- Layout: menu lateral fixo (ícone + rótulo, item ativo destacado), cabeçalho com nome fantasia da empresa, seletor de filial, nome do usuário, alternador de tema (☀/☾, persiste em config) e “Sair” (chama `logout`, volta ao Login).
- Erros mostrados em `Aviso` (faixa no topo, cor `perigo`) com `Mensagens.erro(chave)`; `EncerrarSessao` → volta ao Login com aviso de sessão expirada.
- Início: cartões de boas-vindas (nome do usuário, empresa, filial ativa, perfis) — dashboard real vem no Plano 6.
- Sobre: nome/versão do app (`env!("CARGO_PKG_VERSION")`), aviso de direitos reservados, `AboutSlint`.
- Toda chamada de rede: botão desabilitado + indicador “carregando” enquanto `Formulario` ocupado.

- [ ] **Step 1: Teste que falha** (`tests/ui.rs`, `i_slint_backend_testing::init_no_event_loop()`): `janela_inicia_na_configuracao` (AppWindow criada, `tela-atual` == Configuração quando sem config), `tema_escuro_alterna` (setar `Tema.escuro` muda `fundo`).
- [ ] **Step 2:** FAIL. **Step 3:** implementar UI + ligação. **Step 4:** PASS; `cargo build -p app` ok.
- [ ] **Step 5: Commit** — `feat(app): shell com configuração, login, filial, menu lateral, tema e Sobre`

---

### Task 5: Telas Empresa e Filiais

**Files:** Create `ui/componentes/tabela.slint` (cabeçalho + linhas clicáveis com `StandardTableView` ou ListView estilizado), `ui/telas/{empresa,filiais}.slint`, `src/telas/{empresa,filiais}.rs`.

**Comportamento:**
- Empresa: cartão com razão social, nome fantasia, CNPJ formatado (`Cnpj` Display), IE, regime (ComboBox `simples|presumido|real` com rótulos traduzidos). Campos editáveis só se `pode_editar_empresa`; “Salvar” → `atualizar_empresa`; erro com `campo` destaca o campo.
- Filiais: tabela (nome, CNPJ formatado, Matriz sim/não, Ativa sim/não); botão “Nova filial” (diálogo: nome, CNPJ com máscara visual, sem endereço complexo — `endereco` enviado como `{}`) e “Editar” (nome, ativa). Botões só com `empresa.editar` global. Matriz não pode ser desativada: checkbox desabilitado para a matriz.
- Recarregar lista após salvar.

- [ ] **Step 1:** testes de ligação em `src/telas/filiais.rs` para funções puras de conversão (`linha_da_filial(&FilialSaida) -> LinhaFilial` com CNPJ formatado e rótulos) — `linha_formata_cnpj`, `matriz_nao_desativavel`.
- [ ] **Step 2:** FAIL. **Step 3:** implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(app): telas de empresa e filiais`

---

### Task 6: Telas Usuários e Perfis

**Files:** Create `ui/telas/{usuarios,perfis}.slint`, `src/telas/{usuarios,perfis}.rs`.

**Comportamento:**
- Perfis: lista; diálogo criar/editar com nome e **checkboxes agrupados por módulo** (prefixo antes do ponto: empresa, usuario, auditoria, produto, estoque, fornecedor, rh, relatorio) com rótulos traduzidos via `@tr` (global `Rotulos.permissao(codigo)`); excluir com confirmação (409 → mensagem “perfil em uso”).
- Usuários: tabela (nome, e-mail, ativo, perfis/filiais resumidos); “Novo usuário” (nome, CPF, e-mail, senha ≥ 10 com contador, atribuições: lista de pares filial|“Todas as filiais” × perfil); “Atribuições” (editar lista); “Desativar/Reativar” com confirmação. Não oferece desativar o próprio usuário.
- Erros de campo (cpf, email, senha, atribuicoes, permissoes) destacam o campo.

- [ ] **Step 1:** testes puros: `agrupar_permissoes_por_modulo` (16 permissões → 8 grupos, ordem estável), `resumo_atribuicoes` (global + 1 filial → texto “Administrador (todas) · Estoquista (Filial X)”), `nao_oferece_desativar_a_si_mesmo`.
- [ ] **Step 2:** FAIL. **Step 3:** implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(app): telas de usuários e perfis`

---

### Task 7: Tela Auditoria

**Files:** Create `ui/telas/auditoria.slint`, `src/telas/auditoria.rs`.

**Comportamento:** filtros (entidade, período de/até como texto `AAAA-MM-DD`, convertido para RFC 3339 início/fim do dia em UTC), tabela (data/hora local formatada, usuário e-mail ou “sistema”, ação traduzida, entidade, id), painel de detalhe com `antes`/`depois` (JSON indentado, diferença destacada por chave), botão “Carregar mais” (cursor `proximo`), botão “Verificar integridade” → cartão verde “Trilha íntegra” ou vermelho “Adulteração detectada no registro N”.

- [ ] **Step 1:** testes puros: `data_para_intervalo_utc` (`"2026-12-11"` → de `00:00:00` e até `23:59:59.999999`), `data_invalida_rejeitada`, `diferenca_por_chave` (antes `{a:1,b:2}` depois `{a:1,b:3,c:4}` → mudou b, adicionou c), `rotulo_acao` (`"criar"` → chave de tradução).
- [ ] **Step 2:** FAIL. **Step 3:** implementar. **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(app): tela de auditoria com detalhe e verificação`

---

### Task 8: Traduções, README e verificação final

**Files:** Modify `lang/estoque.pot` (regerado), `README.md`, `.github/workflows/ci.yml`.

- [ ] **Step 1:** regenerar `lang/estoque.pot` com `slint-tr-extractor ui/**/*.slint`; teste `todas_mensagens_de_erro_cobertas` (para cada variante de `CodigoErro` + `REDE` + `INESPERADO`, `Mensagens.erro` não retorna string vazia — via `i-slint-backend-testing`).
- [ ] **Step 2:** README: seção “App desktop” (`cargo run -p app`, dependências de sistema no Linux, como trocar o servidor, como gerar o `.pot`), espaço para prints (Plano 7 preenche).
- [ ] **Step 3:** `cargo test --workspace`, clippy, fmt — PASS.
- [ ] **Step 4: Commit** — `docs(app): traduções extraídas e instruções do app`
