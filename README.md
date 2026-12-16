# Estoque

Sistema multiempresa de controle de estoque em Rust (API + app desktop), pensado para mostrar como construir um backend multi-tenant seguro: o isolamento entre empresas é garantido pelo próprio PostgreSQL (Row-Level Security), toda escrita de negócio é auditada em uma trilha com detecção de adulteração e o acesso é controlado por permissões por filial.

## Funcionalidades

### Estoque
- **Produtos e parceiros**: cadastro com EAN-13 e NCM validados, unidade, fornecedor principal e estoque mínimo por filial; fornecedores e clientes num só cadastro de parceiros (CPF/CNPJ).
- **Estoque como livro-razão**: todo saldo vem de movimentações imutáveis (entrada, saída, ajuste, transferência, estorno). Nada é editado ou apagado; correção é sempre um estorno que aponta para o lançamento original.
- **Custo médio ponderado** por filial, recalculado a cada entrada; saídas e perdas levam o custo do momento, e o estorno herda o custo do lançamento original.
- **Lote/validade e número de série**: para produto rastreado por lote, a saída sugere o lote que vence primeiro (FEFO); produto serializado é movimentado série a série, e cada série tem histórico próprio.
- **Notas de entrada e saída** (registro, sem emissão fiscal), com chave de NF-e validada e estorno com justificativa.
- **Transferências entre filiais** com estoque em trânsito, recebimento parcial (perda justificada e valorizada) e cancelamento.
- **Ajuste de inventário** e **linha do tempo** do produto (filtrável por série), respeitando as filiais que cada usuário pode ver.

### Fornecedores
- **Situação controlada**: fornecedor novo nasce em homologação e só recebe nota de entrada depois de ativo; bloqueio e desbloqueio exigem permissão própria e motivo, e toda mudança fica na auditoria.
- **Conferência a cada entrada**: quantidade conforme, avaria e prazo (data prevista sugerida pelo prazo de entrega do fornecedor) geram uma nota automática por nota fiscal.
- **Avaliações e classe A/B/C**: avaliações manuais de 1 a 5 combinadas com as conferências por pesos configuráveis por empresa, com histórico de 12 meses, ranking e alerta que sugere bloqueio (a decisão é sempre humana). Nota estornada sai do cálculo.
- **Condições comerciais e produtos fornecidos** por fornecedor.
- **Documentos** (certidões, contratos, XML/DANFE de notas) com validade e aviso de vencimento; cada download é auditado e remover é definitivo no banco.

### RH
- **Colaboradores**: dados pessoais, contrato (CLT, PJ, estágio, temporário), cargo, setor e filial de lotação; afastar, desligar e readmitir com auditoria. Desligar quem tem usuário desativa o acesso e derruba as sessões na mesma transação.
- **Férias só como registro** (sem cálculo CLT nem aprovação): integral, fracionada, coletiva e abono pecuniário; cancelamento com motivo e definitivo; a situação “em férias” é calculada na leitura.
- **Documentos do colaborador** (contrato, RG, CTPS, atestados) no mesmo armazenamento S3 dos fornecedores.
- **LGPD**: CPF completo, RG, salário, dados bancários e documentos só com `rh.dados_sensiveis`; nas listagens o CPF aparece mascarado e a busca por CPF exige a mesma permissão. Limite conhecido: como o CPF é único por empresa, quem pode cadastrar colaborador descobre, por tentativa, se um CPF já existe (cada tentativa fica na auditoria). No app os dados sensíveis ficam ocultos até o clique em “Mostrar” e somem ao sair da aba.
- **Usuário vinculado**: o login é criado a partir de um colaborador já cadastrado (ou de nome e CPF); usuário de colaborador desligado não pode ser reativado.

### Relatórios e dashboard
- **Dashboard no Início**: produtos abaixo do mínimo, lotes vencendo em 30 dias, transferências a receber, documentos de fornecedor vencendo e fornecedores classe C; cada cartão abre a tela correspondente e só aparece para quem pode ver aquele dado.
- **Sete relatórios** com prévia no app: posição de estoque (por filial ou em todas as permitidas), movimentações por período, abaixo do mínimo, lotes perto do vencimento, histórico de item/série, ranking de fornecedores e trilha de auditoria.
- **Exportação CSV e PDF**, registrada na auditoria (quem, qual relatório, filtros e quantas linhas). Limite de 10 000 linhas por relatório; datas e horas no fuso de Brasília.

### Fundação

- **Multiempresa com RLS**: cada requisição roda numa transação com o contexto da empresa; o banco recusa linhas de outros tenants mesmo se a aplicação errar.
- **Auditoria encadeada por hash**: trilha append-only (SHA-256 encadeado por empresa) com endpoint de consulta e de verificação de integridade. Limite: sem âncora externa, a remoção das últimas linhas ou o recálculo da cadeia por um superusuário não são detectados.
- **Permissões por filial**: perfis com permissões atribuídos globalmente ou a uma filial; permissões de nível empresa exigem atribuição global. `usuario.gerenciar` equivale a administrador (quem a tem pode se conceder qualquer permissão) — conceda só a administradores.
- **Sessões opacas**: tokens aleatórios (só o hash é guardado), logout, bloqueio por tentativas e revogação ao desativar usuário.
- Cadastros de empresa, filiais, perfis e usuários; documentos (CPF/CNPJ/EAN-13/NF-e) validados no domínio; OpenAPI com Swagger UI.

## Decisões técnicas

- **Saldo mantido pelo banco**: a API só insere movimentações; um trigger `SECURITY DEFINER` atualiza saldo, lote e custo médio. Para a API as tabelas de saldo são só leitura.
- **Saldo negativo é impossível**: `CHECK (quantidade >= 0)` com trava de linha no trigger; duas saídas simultâneas não passam do saldo, e a violação vira `ESTOQUE_SALDO_INSUFICIENTE`.
- **Qualidade calculada na leitura**: nota e classe saem de funções puras do domínio sobre as conferências e avaliações da janela; não há nota materializada que possa ficar desatualizada.
- **Arquivos fora do banco**: metadados e SHA-256 no Postgres, conteúdo no S3 (MinIO local). A chave do objeto é gerada pela API e o tipo é conferido pelos bytes, nunca pelo nome ou cabeçalho enviados.
- **Dado sensível fora da resposta comum**: CPF completo, salário e conta bancária só saem por uma rota própria, e cada leitura vira um registro `ver_sensivel` na auditoria. A trilha guarda apenas quais campos mudaram (nunca o salário ou a conta), e documentos de colaborador entram nela sem nome de arquivo, para que `auditoria.ver` não vire acesso a dado pessoal.
- **Sobreposição de férias barrada pelo banco**: `EXCLUDE USING gist` com `daterange` impede dois períodos ativos que se cruzem, mesmo com requisições simultâneas.
- **Uma tabela, três saídas**: cada relatório é montado uma vez como tabela genérica na API; a prévia do app, o CSV e o PDF saem dela. O PDF é gerado à mão (Helvetica, A4 paisagem, cabeçalho repetido e “Página N de M”), sem biblioteca, para não trazer um motor de layout inteiro de dependência.
- **CSV seguro para planilha**: UTF-8 com BOM e `;` para abrir direto no Excel em português, e célula que começa com `=`, `+`, `-` ou `@` recebe `'` na frente, para a planilha não executar fórmula vinda de um cadastro.
- **Decimais como string no JSON** (`"10.5000"`): quantidades e valores nunca passam por ponto flutuante, da tabela à tela.

## Stack

Rust (edição 2024), axum, sqlx (consultas em runtime), PostgreSQL 18, argon2, utoipa, Docker Compose.

## Rodando em 5 minutos

Requer Docker com Compose.

```sh
docker compose up -d --build   # sobe Postgres e MinIO, aplica as migrations e inicia a API

# cria a primeira empresa e o administrador (a senha é pedida no terminal, mín. 10 caracteres)
docker compose run --rm migrate estoque-cli criar-empresa \
  --razao-social "Acme Ltda" --nome-fantasia Acme --cnpj 11222333000181 \
  --admin-nome "Ada Admin" --admin-cpf 11144477735 --admin-email ada@acme.com

# login e primeira chamada autenticada
TOKEN=$(curl -s -X POST localhost:8080/auth/login -H 'content-type: application/json' \
  -d '{"cnpj":"11222333000181","email":"ada@acme.com","senha":"SUA_SENHA"}' | jq -r .token)
curl -s localhost:8080/auth/eu -H "authorization: Bearer $TOKEN"
```

Os documentos (certidões, contratos, XML/PDF de notas) ficam no MinIO do compose, compatível com S3, no bucket privado `estoque` criado pelo serviço `minio-init`; o console fica em <http://localhost:9001> (usuário `estoque`, senha `dev_minio_123`, só para desenvolvimento). A API lê `S3_ENDPOINT`, `S3_BUCKET`, `S3_REGIAO`, `S3_ACESSO` e `S3_SEGREDO` (obrigatórias). Exemplo de envio e download:

```sh
curl -s localhost:8080/documentos -H "authorization: Bearer $TOKEN" \
  -F entidade=parceiro -F entidade_id=ID_DO_PARCEIRO -F tipo=certidao -F arquivo=@certidao.pdf
curl -s localhost:8080/documentos/ID_DO_DOCUMENTO/conteudo -H "authorization: Bearer $TOKEN" -o certidao.pdf
```

Papéis do banco: `estoque_owner` é o dono (migrations e `estoque-cli`, via o serviço `migrate`); a API conecta como `estoque_api`, sujeita ao RLS. Nenhum dos dois é superusuário.

Documentação interativa da API: <http://localhost:8080/docs> (servida só com `API_DOCS=1`, que o compose define para desenvolvimento).

Para scripts, a senha pode vir da variável `ESTOQUE_ADMIN_SENHA` (em vez do prompt). Existe também a flag `--admin-senha`, mas **evite-a**: o valor fica visível em `ps` e no histórico do shell.

### Segurança em produção

- O compose publica Postgres e API só em `127.0.0.1`. Exponha a API por um proxy reverso (nginx, Caddy, Traefik) que termine o TLS; a API fala HTTP puro.
- Deixe `API_DOCS` desligado: sem ele a API não serve `/docs` nem `/openapi.json`.
- As senhas do `docker-compose.yml` e de `docker/postgres/init.sql` são para uso local; troque-as antes de qualquer implantação.
- Documentos: use um bucket **privado** (sem acesso público nem listagem anônima), com credenciais exclusivas da API limitadas a esse bucket (ler, gravar, apagar), e troque-as periodicamente. Os downloads passam sempre pela API, que confere a permissão e audita cada um; nunca exponha o bucket diretamente. Não publique as portas 9000/9001 do MinIO.
- 2FA (TOTP, opcional por usuário): a API cifra os segredos com `API_CHAVE_2FA` (32 bytes em hex, `openssl rand -hex 32`). A chave do compose é só para desenvolvimento: gere outra, guarde-a fora do repositório e do banco e não a troque depois (segredos cifrados com a anterior deixam de abrir; o administrador teria de remover o 2FA de cada usuário). Sem a chave, ativar 2FA responde `INDISPONIVEL` e quem já tem 2FA não consegue entrar.
- Atrás do proxy, o IP gravado na auditoria (e usado no limite de tentativas de login) é o do proxy: a API ainda não lê `X-Forwarded-For`. Como todos os clientes passam a dividir um IP, limite o login no proxy e desligue o da API com `API_LOGIN_POR_MINUTO=0` (padrão: 10 por IP por minuto).

## Testes

Com o Postgres do compose no ar e `DATABASE_URL`/`API_DATABASE_URL` definidos (veja `.env.example`; nos testes `DATABASE_URL` é o superusuário, pois cada `#[sqlx::test]` cria o próprio banco):

```sh
cargo test --workspace
```

## Roadmap

1. Plano 1 — Fundação: multiempresa, RLS, auditoria, auth, permissões, cadastros (concluído).
2. Plano 2 — App desktop (Slint): configuração do servidor, login, escolha de filial, menu, tema claro/escuro, i18n, telas de cadastro e auditoria (concluído).
3. Plano 3 — Produtos e estoque: produtos, parceiros, notas de entrada/saída (registro), livro-razão, custo médio, transferências, lote/validade/série (concluído).
4. Plano 4 — Fornecedores: status, conferência no recebimento, avaliações, classificação A/B/C, documentos (MinIO/S3) (concluído).
5. Plano 5 — RH: cadastro completo de colaboradores, férias, documentos, LGPD (concluído).
6. Plano 6 — Relatórios e dashboard, exportação CSV/PDF (concluído).
7. Plano 7 — Entrega: dados de demonstração, instaladores (cargo-packager), release, 2FA opcional, troca e redefinição de senha com revogação de sessões, login por empresa (e-mail único por empresa), âncora externa da trilha de auditoria (HMAC).

Fora do escopo: emissão de NF-e/SEFAZ, financeiro, pedidos de compra/venda.

## App desktop

Cliente desktop em [Slint](https://slint.dev) (`crates/app`). Com a API no ar:

```sh
cargo run -p app
```

No Linux, a compilação exige bibliotecas de sistema:

- Debian/Ubuntu: `sudo apt-get install libfontconfig1-dev libxkbcommon-dev libwayland-dev`
- Arch/Manjaro: `sudo pacman -S fontconfig libxkbcommon wayland`

Os diálogos de abrir e salvar arquivo (documentos e anexos) usam o `xdg-desktop-portal` do desktop, sem bibliotecas extras na compilação. Ele já vem no GNOME e no KDE; em outros ambientes, instale o portal da sua interface (ex.: `xdg-desktop-portal-gtk`).

Na primeira execução o app pergunta o endereço do servidor (padrão `http://localhost:8080`). Para trocá-lo depois, use "Configurar servidor" na tela de login. A configuração (servidor e tema) fica em:

- Linux: `~/.config/estoque-app/config.json`
- Windows: `%APPDATA%\estoque\estoque-app\config\config.json`
- macOS: `~/Library/Application Support/br.estoque.estoque-app/config.json`

### Traduções

Os textos usam `@tr()` (fonte em pt-BR) e há um catálogo em inglês. Para regenerar o modelo `.pot` a partir das telas:

```sh
cargo install slint-tr-extractor
slint-tr-extractor $(find crates/app/ui -name "*.slint" | sort) -o crates/app/lang/estoque.pot
```

Para adicionar um idioma, copie o `.pot` para `crates/app/lang/<idioma>/LC_MESSAGES/app.po`, preencha os `msgstr` e ajuste o cabeçalho `Language`. Os catálogos são embutidos no binário pelo `build.rs`; um teste confere que o catálogo `en` cobre todo o `.pot`.

<!-- capturas de tela: Plano 7 -->

© Luiz Vigiato. Todos os direitos reservados. O código é público apenas para avaliação.
