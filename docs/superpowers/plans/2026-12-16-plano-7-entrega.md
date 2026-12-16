# Plano 7 — Entrega: contas mais seguras, âncora da auditoria, demonstração e instaladores — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fechar o roadmap: login por empresa (e-mail único por empresa), troca e redefinição de senha com revogação de sessões, 2FA TOTP opcional, âncora externa da trilha de auditoria (HMAC), foto do produto, `seed-demo` com duas empresas populadas, instaladores do app via `cargo-packager` publicados por GitHub Actions e o README final com capturas de tela e diagrama.

**Architecture:** O login passa a receber o CNPJ da empresa; a função `SECURITY DEFINER` de busca de credenciais filtra por empresa e o índice único de e-mail vira `(empresa_id, lower(email))`. Senha e 2FA ficam em `auth/`: troca exige a senha atual e revoga as outras sessões; redefinição pelo administrador gera senha temporária com troca obrigatória no próximo login; 2FA usa TOTP (RFC 6238) com segredo cifrado no banco (chave da API) e códigos de recuperação com hash. A âncora é um comando da CLI que assina com HMAC-SHA256 o último elo da cadeia de cada empresa e outro que confere uma âncora salva fora do banco. A foto do produto reusa `documento` (entidade `produto`, só imagem). O `seed-demo` grava pela mesma lógica da API (com auditoria e cadeia válida), com datas retroativas para seis meses de movimentação. Instaladores: `cargo-packager` no crate `app` e workflow de release disparado por tag.

**Tech Stack:** Rust 1.99 (edition 2024), axum 0.8, sqlx 0.8, PostgreSQL 18, `hmac`/`sha1`/`sha2` (RustCrypto, já no lock), `chacha20poly1305` (cifrar segredo 2FA), `qrcode` no app (só se for Rust puro e pequeno; senão mostrar a chave em texto), Slint 1.19, `cargo-packager`, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-11-controle-estoque-design.md` (§6 sessões/2FA/login, §8.3 encadeamento, §9.4 “foto opcional”, §11 instaladores, `seed-demo`, README). Planos anteriores: `docs/superpowers/plans/2026-12-16-plano-6-relatorios.md` (padrões).

## Global Constraints

- Tudo em pt-BR; identificadores sem acento. Commits pt-BR **sem** linhas de assinatura/coautoria.
- **Limite de RAM do usuário: 16 GB** — cargo só via `.superpowers/dcargo` (teto 16 GB, `CARGO_BUILD_JOBS=4`, um build por vez; `cargo test -j 4`); nada em `/tmp`. Dependência nova só Rust puro, sem lib de sistema; reportar `cargo audit`.
- **Tudo auditável**: trocar senha, redefinir senha, ativar/desativar 2FA, usar código de recuperação, login com 2FA (sucesso/falha) e foto do produto gravam auditoria na mesma transação; **nunca** senha, hash, segredo TOTP nem código de recuperação na auditoria ou em log. Testes conferem conteúdo.
- **Login por empresa**: `PedidoLogin { cnpj, email, senha }`; e-mail único por empresa (o mesmo e-mail pode existir em duas empresas); resposta de erro idêntica para CNPJ inexistente, e-mail inexistente e senha errada (`CREDENCIAIS_INVALIDAS`), com tempo parecido (rodar Argon2 contra hash fictício quando não há usuário). Limitador por IP continua; o bloqueio por tentativas continua por usuário.
- **Senha**: mínimo 10 caracteres (regra atual), máximo 128. `POST /auth/senha` (própria): exige senha atual, revoga **todas as outras** sessões do usuário. `POST /usuarios/{id}/senha` (usuario.gerenciar global): define senha temporária, marca `trocar_senha = true`, revoga **todas** as sessões. Com `trocar_senha`, o login devolve sessão limitada que só acessa `POST /auth/senha`, `POST /auth/logout` e `GET /auth/eu` (demais → `SENHA_EXPIRADA` 403).
- **2FA TOTP** (opcional por usuário): SHA-1, 6 dígitos, passo 30 s, tolerância ±1 passo, código não reutilizável dentro da janela (guardar último passo usado). Segredo de 20 bytes cifrado com XChaCha20-Poly1305 e chave `API_CHAVE_2FA` (32 bytes em hex, obrigatória só se algum usuário tiver 2FA; ausente → ativar 2FA dá `INDISPONIVEL`). Ativar: `POST /auth/2fa/iniciar` → segredo base32 + URI `otpauth://`; `POST /auth/2fa/confirmar {codigo}` → ativa e devolve 8 códigos de recuperação (mostrados uma vez, guardados com hash). Login com 2FA: resposta `{ desafio }` (token curto, 5 min, uso único) e `POST /auth/2fa {desafio, codigo}` → sessão; código de recuperação aceito no lugar do TOTP (uso único). Desativar: própria (exige senha) ou pelo administrador (`POST /usuarios/{id}/2fa/remover`). Tentativas de código contam no bloqueio do usuário.
- **Âncora**: `estoque-cli ancorar` → uma linha JSON por empresa `{empresa_id, cnpj, auditoria_id, hash, em, hmac}` com `hmac = HMAC-SHA256(AUDITORIA_CHAVE_ANCORA, empresa_id|auditoria_id|hash|em)`; `estoque-cli verificar-ancora <arquivo>` confere HMAC, que a linha `auditoria_id` ainda tem aquele `hash` e que a cadeia até ela verifica; saída com código ≠ 0 em qualquer divergência. README explica guardar o arquivo fora do servidor (e-mail, outro storage) — isso fecha o limite hoje documentado.
- **Foto do produto**: `documento` com `entidade = 'produto'`, tipo `foto`, só `image/png`/`image/jpeg`, até 2 MB, uma ativa por produto (enviar outra remove a anterior logicamente); ver com produto.ver, enviar/remover com produto.editar (globais, como produtos).
- **seed-demo**: `estoque-cli seed-demo` (recusa se já existir empresa com os CNPJs de demonstração); 2 empresas fictícias com 2–3 filiais, um usuário por perfil padrão (senhas no README, só demonstração), ~40 produtos (alguns com lote/validade e série), 8 fornecedores com qualidades variadas (A/B/C e um bloqueado), colaboradores com férias, ~6 meses de notas, transferências e ajustes com datas retroativas; tudo com auditoria e `GET /auditoria/verificar` válido ao final. Nomes e CNPJs fictícios válidos (gerados), sem marcas reais.
- **Instaladores**: `cargo-packager` no crate `app` (`.deb`, `.AppImage`, `.msi`, `.dmg`), ícone existente; workflow `.github/workflows/release.yml` em tag `v*` (matriz ubuntu/windows/macos, artefatos anexados ao release, `permissions: contents: write` só nesse job); não assinados (README explica SmartScreen e Gatekeeper). Verificação local: só `.deb` (e `.AppImage` se o container permitir).
- Nenhum texto visível no app sem `@tr`; códigos de erro novos com mensagem e `en`; `msgfmt --check` passa. Nenhum comentário `//` logo acima de linha com `@tr`.
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace -j 4` passam antes de cada commit.
- Fora deste plano: envio de e-mail (redefinição é pelo administrador), WebAuthn, assinatura de código dos instaladores, demo hospedada.

## Review Focus

1. **Enumeração no login**: CNPJ inexistente, e-mail de outra empresa e senha errada → mesma resposta e código; nada na auditoria de uma empresa por tentativa com CNPJ de outra (Task 1).
2. **Sessão com troca obrigatória** não acessa nenhuma rota além de senha/logout/eu, inclusive rotas novas (teste varre o roteador ou um conjunto representativo de GET/POST) (Task 2).
3. **Reuso de código TOTP e de recuperação**: o mesmo código duas vezes na janela → recusado; código de recuperação usado uma vez some; desafio expirado ou reutilizado → recusado (Task 3).
4. **Âncora adulterada**: alterar `hash` de uma linha anterior à âncora, apagar as últimas linhas ou trocar a chave → `verificar-ancora` falha com mensagem clara (Task 5).
5. **seed-demo rodado duas vezes** → segunda recusa sem tocar em nada; ao final da primeira, `verificar` da cadeia de cada empresa passa e o login de cada perfil funciona (Task 7).

---

### Task 1: Login por empresa

**Files:** migration `0013_login_por_empresa.sql` (índice único `(empresa_id, lower(email))`; `auth_buscar_usuario(p_cnpj text, p_email text)` substitui a antiga; grants); `crates/dominio/src/auth.rs` (`PedidoLogin.cnpj`); `crates/api/src/auth/rotas.rs`; `crates/cli/src/lib.rs` (criar-empresa: e-mail único só na empresa); app: tela de login com campo CNPJ (máscara, lembrado na config junto da URL), `crates/app/lang/*`; testes `crates/api/tests/auth*.rs`, app `ui_login`.

- [ ] **Step 1: Testes que falham:** `mesmo_email_em_duas_empresas` (cada um entra na sua), `cnpj_errado_igual_senha_errada` (Review Focus 1: mesmo status, corpo e código; nenhuma linha de auditoria criada na empresa B por tentativa com CNPJ da A), `cnpj_com_mascara_aceito`, app: login com CNPJ lembrado.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar; ajustar helpers de teste (`comum::login`) para enviar o CNPJ. **Step 4:** PASS. **Step 5: Commit** — `feat: login por empresa`

### Task 2: Troca e redefinição de senha

**Files:** migration `0014_senha_2fa.sql` (usuario += `trocar_senha bool NOT NULL DEFAULT false`, `senha_alterada_em`; colunas de 2FA da Task 3 entram aqui também para uma migration só); `crates/api/src/auth/{rotas,extrator}.rs`; `crates/api/src/rotas/usuarios.rs`; dominio (`TrocaSenha {atual, nova}`, `NovaSenha {senha}`, `CodigoErro::SenhaExpirada`); app: tela “Trocar senha” (menu do usuário no topo) e obrigatória após login com `trocar_senha`; “Redefinir senha” na tela Usuários; testes.

- [ ] **Step 1: Testes que falham:** `trocar_propria_revoga_outras` (sessão A troca → sessão B 401, A continua), `senha_atual_errada` (conta no bloqueio), `redefinir_pelo_admin` (todas as sessões do alvo 401; login seguinte com `trocar_senha`), `sessao_limitada` (Review Focus 2), auditoria sem senha (busca textual), app: troca obrigatória após login.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar. **Step 4:** PASS. **Step 5: Commit** — `feat: troca e redefinição de senha`

### Task 3: 2FA TOTP na API

**Files:** `crates/api/src/auth/totp.rs` (RFC 6238 com `hmac`+`sha1`, base32 próprio ou crate pequena), `crates/api/src/auth/cifra.rs`, rotas `/auth/2fa/*` e `/usuarios/{id}/2fa/remover`, `config.rs` (`API_CHAVE_2FA`), `.env.example`, compose; testes `crates/api/tests/dois_fatores.rs`, unitários (vetores do RFC 6238 apêndice B para SHA-1).

- [ ] **Step 1: Testes que falham:** vetores RFC 6238; `ativar_e_entrar` (iniciar → confirmar com código calculado no teste → login devolve desafio → código → sessão), `codigo_reusado_recusado`, `recuperacao_uso_unico`, `desafio_expirado_ou_reusado` (Review Focus 3), `sem_chave_indisponivel`, `admin_remove_2fa`, auditoria sem segredo/códigos.
- [ ] **Step 2:** FAIL. **Step 3:** Implementar. **Step 4:** PASS. **Step 5: Commit** — `feat(api): autenticação em dois fatores`

### Task 4: 2FA no app

**Files:** app: passo de código no login (campo de 6 dígitos ou “usar código de recuperação”), tela “Segurança da conta” (ativar com QR/chave + confirmação, mostrar os códigos de recuperação uma vez com aviso, desativar com senha), “Remover 2FA” na tela Usuários; `crates/app/lang/*`; teste `crates/app/tests/ui_dois_fatores.rs`.

- [ ] **Step 1: Teste e2e que falha:** ativa 2FA (código calculado no teste), sai, entra com código, entra com código de recuperação. **Step 2:** FAIL. **Step 3:** Implementar; PNGs em `.superpowers/pngs/p7-t4/`. **Step 4:** PASS. **Step 5: Commit** — `feat(app): dois fatores e segurança da conta`

### Task 5: Âncora externa da auditoria

**Files:** `crates/cli/src/{main,lib}.rs` (`ancorar`, `verificar-ancora`), reusar a verificação da cadeia da API (`auditoria::verificar`) sem duplicar; testes `crates/cli/tests/ancora.rs`.

- [ ] **Step 1: Testes que falham:** `ancora_valida`, `hash_adulterado_antes_da_ancora`, `ultimas_linhas_apagadas`, `chave_errada` (Review Focus 4), `ancora_de_empresa_sem_auditoria`. **Step 2:** FAIL. **Step 3:** Implementar. **Step 4:** PASS. **Step 5: Commit** — `feat(cli): âncora externa da trilha de auditoria`

### Task 6: Foto do produto

**Files:** `crates/api/src/rotas/documentos.rs` (entidade `produto`, regras de tipo/tamanho/uma ativa), migration (CHECK de `documento.entidade` += `'produto'`), dominio (`TipoEntidadeDocumento::Produto`), app: foto no detalhe/editor do produto (enviar, trocar, remover; miniatura com `slint::Image` a partir dos bytes), testes.

- [ ] **Step 1: Testes que falham:** `foto_so_imagem` (PDF → 422), `foto_2mb`, `nova_foto_substitui` (anterior com `removido_em`, auditada), permissões; app: envia e mostra a foto. **Step 2:** FAIL. **Step 3:** Implementar; PNGs em `.superpowers/pngs/p7-t6/`. **Step 4:** PASS. **Step 5: Commit** — `feat: foto do produto`

### Task 7: seed-demo

**Files:** `crates/cli/src/demo.rs` (+ `main.rs`), dados fictícios em código; testes `crates/cli/tests/seed_demo.rs`.

- [ ] **Step 1: Testes que falham:** `seed_cria_duas_empresas` (contagens mínimas, classes A/B/C presentes, um fornecedor bloqueado, férias registradas, movimentações nos últimos 6 meses), `cadeia_valida_ao_final`, `login_de_cada_perfil`, `segunda_execucao_recusada` (Review Focus 5). **Step 2:** FAIL. **Step 3:** Implementar (reusar funções da API/CLI; movimentações via o mesmo trigger, `criado_em` retroativo). Medir tempo (meta < 60 s). **Step 4:** PASS. **Step 5: Commit** — `feat(cli): dados de demonstração`

### Task 8: Instaladores e release

**Files:** `crates/app/Cargo.toml` (`[package.metadata.packager]`), ícones nos tamanhos exigidos, `.github/workflows/release.yml`.

- [ ] **Step 1:** Configurar `cargo-packager`; gerar `.deb` no container (e `.AppImage` se possível) e conferir com `dpkg-deb --info/--contents`. **Step 2:** Workflow de release (tag `v*`): build por SO, `cargo packager --release`, anexar ao release com `gh release` ou action oficial; validar YAML com `actionlint` se disponível. **Step 3: Commit** — `build: instaladores e workflow de release`

### Task 9: README final

**Files:** `README.md`, `docs/imagens/*.png` (capturas reais das telas com os dados do `seed-demo`, renderizadas headless; claro e escuro), diagrama de arquitetura (Mermaid no README).

- [ ] Rodar em 5 minutos atualizado (compose + `seed-demo` + login de demonstração com CNPJ), tabela de usuários de demonstração por perfil, capturas de tela, diagrama, seção “Instalar o app” (SmartScreen/Gatekeeper), seção de segurança (2FA, âncora, senha), roadmap “Plano 7 … (concluído)”, remover o comentário `<!-- capturas de tela: Plano 7 -->`. **Commit** — `docs: README final com capturas e demonstração`
