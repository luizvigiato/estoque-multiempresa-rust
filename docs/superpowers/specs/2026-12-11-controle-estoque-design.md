# Controle de Estoque Multiempresa — Design

Data: 2026-12-11 · Status: aguardando aprovação (revisado após checagem do construtor)

## 1. Intenção

Projeto de **portfólio público** (GitHub), avaliado por **recrutadores e tech leads**. Não é comercial.
Deve demonstrar domínio de Rust de ponta a ponta: arquitetura, segurança, multi-tenancy, auditoria,
testes e uma interface nativa bonita. Quem avalia precisa conseguir subir tudo em poucos minutos e
encontrar o sistema já populado.

## 2. Objetivos, não-objetivos, anti-objetivos

**Objetivos**
- Várias empresas (tenants) isoladas no mesmo servidor, cada uma com filiais.
- Usuários com permissões configuráveis por filial.
- Tudo auditável; estoque como livro-razão imutável.
- Cadastro completo de colaboradores (RH básico), fornecedores (com status e qualidade), produtos e notas.
- App desktop 100% Rust nativo, instalável em Windows, Linux e macOS.
- Interface em pt-BR com todos os textos em arquivos de tradução.

**Não-objetivos (fora do escopo)**
- Emitir NF-e / integrar com SEFAZ (notas são apenas registradas).
- Fluxo de férias (solicitar/aprovar/cálculo CLT) — só registro.
- Pedidos de compra/venda, financeiro (contas a pagar/receber).
- App web ou mobile.
- Modo offline no app.

**Anti-objetivos (seria um fracasso mesmo funcionando)**
- Qualquer caminho em que uma empresa veja dados de outra.
- Registro de auditoria editável ou apagável pela aplicação.
- Saldo de estoque editável diretamente.
- Repositório difícil de rodar ou sem README claro.
- Interface com cara de “painel de debug”.

## 3. Restrições

- Linguagem: Rust em tudo (API, app, CLI).
- Banco: PostgreSQL, com Row-Level Security.
- Arquitetura: app → API → banco. Desenvolvimento em rede local; pronto para ir à internet (HTTPS).
- Licença do projeto: **sem licença open source**; README com “© <autor>. Todos os direitos reservados.
  O código é público apenas para avaliação.” (Decisão do usuário: não pode ser usado livremente.)
- Slint é usado sob a *Slint Royalty-free Desktop License*, que exige crédito visível
  (tela “Sobre” com o widget `AboutSlint`).

## 4. Abordagens consideradas

| Decisão | Considerado | Escolhido | Por quê |
|---|---|---|---|
| Arquitetura | App direto no banco; app → API → banco | **App → API → banco** | Necessário para internet e segurança; escolha do usuário |
| Multi-tenancy | Uma empresa com filiais; várias empresas | **Várias empresas com RLS** | Escolha do usuário; isolamento garantido no banco |
| Interface | Iced, Slint, egui | **Slint** | Escolha do usuário: visual mais bonito e widgets prontos. egui descartado (aparência de ferramenta interna) |
| Protocolo | REST, gRPC | **REST + OpenAPI** | Navegável via Swagger UI por quem avalia |
| Sessão | JWT; token opaco | **Token opaco** | Revogação imediata ao desativar usuário |
| Arquivos | `bytea` no Postgres; armazenamento S3 | **S3 (MinIO local)** | Padrão real de mercado; banco leve |

## 5. Arquitetura

```
┌──────────────┐  HTTPS/JSON   ┌──────────────┐   SQL (RLS)   ┌────────────┐
│ app (Slint)  │ ────────────▶ │ api (axum)   │ ────────────▶ │ PostgreSQL │
└──────────────┘               │              │ ────────────▶ │ MinIO / S3 │
                               └──────────────┘   arquivos    └────────────┘
```

Workspace Cargo:

| Crate | Papel |
|---|---|
| `dominio` | Tipos compartilhados (DTOs), enums, validações (CNPJ, CPF, IE, chave NF-e, EAN). Sem I/O. Usado por `api` e `app`. |
| `api` | Servidor `axum` + `sqlx` + `tokio`. OpenAPI via `utoipa`, Swagger UI em `/docs`. |
| `app` | Cliente desktop Slint + `reqwest`. |
| `cli` | `estoque-cli migrate`, `seed-demo`, `criar-admin`. |

Infra local: `docker compose up` sobe Postgres, MinIO e a API.

## 6. Multi-tenancy e segurança

- Toda tabela de negócio tem `empresa_id`. Política RLS: `empresa_id = current_setting('app.empresa_id')::uuid`.
- Cada requisição autenticada abre transação e executa `SET LOCAL app.empresa_id` e `SET LOCAL app.usuario_id`.
- Papéis do banco:
  - `estoque_owner` — dono do schema, roda migrations.
  - `estoque_app` — usado pela API; **sem** `BYPASSRLS`, sem `UPDATE/DELETE` em tabelas de auditoria e de movimentação.
- Teste automatizado obrigatório: usuário da empresa A não lê nem escreve nada da empresa B (inclusive por ID direto).
- Senhas com Argon2id. Sessão por token opaco aleatório (guardado como hash no banco), expiração deslizante;
  desativar usuário revoga sessões imediatamente. Bloqueio temporário após tentativas falhas. 2FA TOTP: opcional (fase final).
- Login identifica a empresa pelo usuário (e-mail único global) por meio de uma função `SECURITY DEFINER` restrita
  (só busca credenciais); usuário escolhe a filial ativa após login.
- **Não existe super-administrador**: empresas são criadas apenas via `estoque-cli criar-empresa` (que também cria o
  primeiro administrador) e `seed-demo`. Nenhum usuário da API/app enxerga mais de uma empresa.
- Falhas de login sem empresa identificável vão para log de aplicação (tracing), não para a auditoria da empresa.
- HTTPS: em produção via proxy reverso (ex.: Caddy); em LAN, HTTP permitido.

## 7. Permissões

- Permissões granulares fixas no código (ex.: `produto.ver`, `produto.editar`, `estoque.entrada`,
  `estoque.saida`, `estoque.ajustar`, `estoque.transferir`, `fornecedor.bloquear`, `rh.ver`,
  `rh.dados_sensiveis`, `usuario.gerenciar`, `auditoria.ver`).
- **Perfis** configuráveis por empresa = conjunto de permissões. Perfis padrão no seed:
  Administrador, Gerente, Estoquista, RH, Consulta.
- Atribuição: usuário × filial × perfil (mesma pessoa pode ter perfis diferentes em filiais diferentes).
- Permissões de nível empresa (ex.: gerenciar usuários) via perfil com escopo “todas as filiais”.
- Checagem na API (fonte da verdade); o app só esconde o que o usuário não pode fazer.

## 8. Auditoria

1. **Estoque como livro-razão**: tabela `movimentacao` é somente inserção. Saldo = soma das movimentações
   (com tabela de saldo materializada atualizada na mesma transação, para desempenho). Correção = movimentação de estorno.
2. **Log de auditoria** (`auditoria`): para toda alteração em qualquer entidade — usuário, empresa, filial,
   IP, data/hora, ação, entidade, id, valores **antes/depois** (JSONB). Gravado na mesma transação.
   Também registra eventos sensíveis de leitura: login, falha de login, download de documento, visualização de dados sensíveis.
3. **Encadeamento por hash**: cada registro guarda `hash = sha256(registro + hash_anterior)` por empresa;
   comando/endpoint de verificação detecta adulteração.

## 9. Módulos e entidades

### 9.1 Empresas e filiais
- Empresa: razão social, nome fantasia, CNPJ (validado), IE, regime tributário, endereço, contatos, logo.
- Filial: CNPJ próprio (mesma raiz da matriz, validado), endereço, ativa/inativa.

### 9.2 Colaboradores (RH) e usuários
- **Colaborador**: nome, CPF, RG, nascimento, contatos, endereço, cargo, setor, filial de lotação,
  tipo de contrato (CLT, PJ, estágio, temporário), data de admissão, data de desligamento, salário,
  dados bancários, situação (ativo, afastado, férias, desligado).
- **Férias**: só registro — tipo (integral, fracionada, coletiva, abono pecuniário), período, dias, observação.
- **Documentos**: upload (contrato, RG, CTPS, atestados etc.), tipo, validade opcional, hash do arquivo, quem enviou.
- **Usuário**: login de sistema, sempre vinculado a um colaborador; e-mail, status, último acesso.
- LGPD: dados sensíveis (CPF completo, salário, dados bancários, documentos) só com `rh.dados_sensiveis`;
  CPF mascarado em listagens; acesso a sensíveis é auditado.

### 9.3 Parceiros: fornecedores e clientes
- Cadastro único de parceiro (CNPJ/CPF, endereço, contatos), com papéis fornecedor e/ou cliente.
- **Fornecedor**:
  - Status: `em_homologacao` (não pode ter entrada), `ativo`, `bloqueado` (motivo obrigatório + permissão),
    `inativo`. Mudanças auditadas.
  - Condições comerciais: prazo de entrega, prazo de pagamento; produtos fornecidos.
  - Documentos (certidões, contrato) com validade e alerta de vencimento.
  - **Qualidade**:
    - Conferência a cada entrada: quantidade conforme? avaria? no prazo (data prevista × data recebida)?
      Data prevista sugerida = data de emissão da nota + prazo de entrega do fornecedor; editável no recebimento.
      Nota automática por entrada = média simples dos três critérios (cada um 0 ou 100).
    - Avaliação periódica manual: notas 1–5 em preço, atendimento, documentação + comentário.
    - Nota final = média ponderada (pesos configuráveis por empresa; padrão 60% automática / 40% manual,
      janela dos últimos 12 meses) → classe **A / B / C**; histórico mensal.
    - Abaixo do limite configurado: alerta sugerindo bloqueio (decisão humana).

### 9.4 Produtos
- Código interno, EAN (validado), descrição, unidade, NCM, categoria, fornecedor principal, custo,
  estoque mínimo por filial, ativo/inativo, foto opcional.
- Rastreio opcional por produto: **lote + validade** (saída sugere FEFO) e/ou **número de série**.
- Quantidades decimais (`NUMERIC`), para KG/L; unidades inteiras validadas pela unidade do produto.

### 9.5 Notas e movimentações
- **Nota** (entrada ou saída): número, série, chave de acesso (44 dígitos, validada), data de emissão,
  parceiro, itens (produto, quantidade, valor unitário, lote/série), totais, XML/PDF anexo opcional.
  Apenas registro, sem emissão.
- **Movimentações**: entrada (com nota), saída (com nota), transferência entre filiais, ajuste de inventário
  (justificativa + `estoque.ajustar`), perda em trânsito, estorno.
- **Transferência**: sai na origem → “em trânsito” (não conta no saldo de nenhuma filial; exibido à parte) →
  entra no destino quando alguém com `estoque.transferir` **na filial de destino** confirma. Recebimento parcial
  permitido: a diferença vira movimentação de *perda em trânsito* com justificativa obrigatória. Cancelamento só
  antes do recebimento (estorna a saída na origem). Lotes e séries viajam com a transferência.
- **Valorização**: estoque valorizado por **custo médio ponderado** por produto e filial. Toda movimentação guarda
  quantidade, custo unitário e valor; o custo médio é recalculado na mesma transação da entrada. Saídas, perdas e
  ajustes saem pelo custo médio vigente. Transferência leva o custo médio da origem.
- Saída não pode deixar saldo negativo.
- Situação do item: saldo por filial/lote/série e linha do tempo completa (nota de entrada → transferências → nota de saída).

### 9.6 Relatórios
- Posição de estoque por filial (quantidade e valor); movimentações por período; abaixo do mínimo; próximos ao vencimento;
  histórico de item/série; ranking de fornecedores por qualidade; trilha de auditoria filtrável.
- Exportação CSV e PDF.

### 9.7 Dashboard inicial (app)
- Cartões: itens abaixo do mínimo, vencendo em 30 dias, transferências pendentes, documentos vencendo,
  fornecedores classe C.

## 10. App (Slint)

- Tema claro/escuro, layout com menu lateral por módulo, listagens com busca/filtro/paginação,
  formulários com validação em tempo real (reusando `dominio`).
- Lógica de estado em Rust separada das telas `.slint`, testável sem interface.
- Tradução: `@tr()` do Slint + gettext (`.po`), `pt_BR` como idioma único inicial.
  A API devolve **códigos** de erro (ex.: `ESTOQUE_SALDO_INSUFICIENTE`) e o app traduz — único sistema de tradução.
- Configuração de servidor na primeira execução (URL da API + teste de conexão), salva no diretório de config do usuário.
- Tela “Sobre” com crédito ao Slint (exigência da licença).

## 11. Qualidade e entrega

- Testes: unitários em `dominio`; integração da API com Postgres real (`#[sqlx::test]`), incluindo testes de RLS,
  permissões e livro-razão; testes da lógica de estado do app.
- CI (GitHub Actions): `fmt`, `clippy -D warnings`, testes, `cargo sqlx prepare --check`. *(Substituído: o projeto usa consultas sqlx em runtime, sem prepare/.sqlx.)*
- Instaladores via `cargo-packager` (`.msi`, `.deb`, `.AppImage`, `.dmg`) publicados em GitHub Releases.
- Execução **somente local**: `docker compose up` (Postgres, MinIO, API) + app via instalador ou `cargo run -p app`.
  Sem demo hospedada.
- Instaladores **não assinados** (sem certificados pagos); README explica como liberar no Windows (SmartScreen)
  e macOS (Gatekeeper).
- `seed-demo`: 2 empresas fictícias, filiais, usuários de cada perfil (senhas no README), produtos,
  fornecedores com qualidades variadas e ~6 meses de movimentações.
- README: prints/GIF, diagrama de arquitetura, “como rodar em 5 minutos”, decisões técnicas (ADRs curtos).

## 12. Deixado para quem construir

- Desenho exato do schema SQL e nomes de colunas.
- Formato de paginação e filtros da API.
- Biblioteca de PDF e de cliente S3.
- Visual detalhado das telas (seguindo o tom: moderno, limpo, empresarial).
- Ordem das fases de implementação.
