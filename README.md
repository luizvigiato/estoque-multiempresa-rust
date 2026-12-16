# Estoque

Sistema multiempresa de controle de estoque em Rust: uma API (axum + PostgreSQL) e um app desktop (Slint). O projeto mostra como construir um backend multi-tenant seguro. O isolamento entre empresas fica no próprio PostgreSQL (Row-Level Security), toda escrita de negócio entra numa trilha de auditoria encadeada por hash com âncora externa, e o acesso é controlado por permissões por filial.

Cobre produtos, estoque como livro-razão (com lote, validade e número de série), notas, transferências entre filiais, fornecedores com classificação A/B/C, RH com dados sensíveis protegidos, relatórios em CSV e PDF, 2FA e instaladores para Linux, Windows e macOS.

![Estoque da filial Matriz: saldos, mínimo, custo médio e valor em estoque](docs/imagens/estoque.png)

| | |
|---|---|
| ![Login com CNPJ da empresa, e-mail e senha](docs/imagens/login.png) | ![Início com os cartões do painel](docs/imagens/inicio.png) |
| Login por empresa (CNPJ + e-mail + senha), com 2FA opcional | Início: painel de alertas da filial ativa |
| ![Edição de produto com foto](docs/imagens/produtos.png) | ![Aba Qualidade de um fornecedor classe A](docs/imagens/fornecedor-qualidade.png) |
| Produto com foto (enviada para a captura; o seed não cria fotos), EAN-13 e NCM validados e estoque mínimo por filial | Qualidade do fornecedor: conferências, avaliações e histórico de 12 meses |
| ![Prévia do relatório de posição de estoque](docs/imagens/relatorios.png) | ![Trilha de auditoria no tema escuro, com a verificação "Trilha íntegra"](docs/imagens/auditoria-escuro.png) |
| Prévia de relatório na tela, exportação em CSV e PDF | Trilha de auditoria (tema escuro) depois de “Verificar integridade” |

As capturas são do app real, com os dados do `seed-demo`, renderizadas sem tela pelo renderizador de software do Slint.

## Sumário

- [Funcionalidades](#funcionalidades)
- [Segurança](#segurança)
- [Arquitetura](#arquitetura)
- [Rodando em 5 minutos](#rodando-em-5-minutos)
- [Usuários de demonstração](#usuários-de-demonstração)
- [App desktop](#app-desktop)
- [Instalar o app](#instalar-o-app)
- [Linha de comando (`estoque-cli`)](#linha-de-comando-estoque-cli)
- [Segurança em produção](#segurança-em-produção)
- [Testes e qualidade](#testes-e-qualidade)
- [Limites conhecidos](#limites-conhecidos)
- [Roadmap](#roadmap)

## Funcionalidades

### Estoque
- **Produtos e parceiros**: cadastro com EAN-13 e NCM validados, unidade, fornecedor principal, estoque mínimo por filial e foto (PNG ou JPEG até 2 MB, tipo conferido pelos bytes); fornecedores e clientes num só cadastro de parceiros (CPF/CNPJ).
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
- **LGPD**: veja [Segurança](#segurança).
- **Usuário vinculado**: o login é criado a partir de um colaborador já cadastrado (ou de nome e CPF); usuário de colaborador desligado não pode ser reativado.

### Relatórios e dashboard
- **Dashboard no Início**: produtos abaixo do mínimo, lotes vencendo em 30 dias, transferências a receber, documentos de fornecedor vencendo e fornecedores classe C; cada cartão abre a tela correspondente e só aparece para quem pode ver aquele dado.
- **Sete relatórios** com prévia no app: posição de estoque (por filial ou em todas as permitidas), movimentações por período, abaixo do mínimo, lotes perto do vencimento, histórico de item/série, ranking de fornecedores e trilha de auditoria.
- **Exportação CSV e PDF**, registrada na auditoria (quem, qual relatório, filtros e quantas linhas). Limite de 10 000 linhas por relatório; datas e horas no fuso de Brasília.

### Contas e administração
- Cadastros de empresa, filiais, perfis e usuários; documentos (CPF/CNPJ/EAN-13/NF-e) validados no domínio; OpenAPI com Swagger UI.
- **Permissões por filial**: perfis com permissões atribuídos globalmente ou a uma filial; permissões de nível empresa exigem atribuição global, e quem tem atribuição global escolhe qualquer filial ativa no seletor do app. `usuario.gerenciar` equivale a administrador (quem a tem pode se conceder qualquer permissão), então conceda só a administradores.
- **Senha e 2FA no app**: trocar a própria senha, “Segurança da conta” com QR do TOTP e códigos de recuperação, e, para o administrador, redefinir senha e remover o 2FA de outro usuário.
- App com tema claro e escuro, interface em português e catálogo em inglês.

## Segurança

- **Multiempresa com RLS**: cada requisição roda numa transação com o contexto da empresa, e o banco recusa linhas de outros tenants mesmo se a aplicação errar. A API conecta com um papel sem privilégio de dono (`estoque_api`); migrations e CLI usam o dono (`estoque_owner`). Nenhum dos dois é superusuário.
- **Login por empresa**: o login pede CNPJ, e-mail e senha, e o mesmo e-mail pode existir em empresas diferentes. CNPJ inexistente, e-mail inexistente e senha errada recebem a mesma resposta (`CREDENCIAIS_INVALIDAS`) em tempo parecido, porque o Argon2 roda contra um hash fictício quando não há usuário. Há limite de logins por IP e bloqueio de 15 minutos na 5ª falha seguida do usuário. Durante o bloqueio a senha continua sendo conferida: só quem acerta a senha recebe `USUARIO_BLOQUEADO`; senha errada recebe a mesma `CREDENCIAIS_INVALIDAS` de um e-mail inexistente, para o bloqueio não revelar quais contas existem.
- **Senhas**: Argon2id, de 10 a 128 caracteres, com um semáforo que limita quantos hashes rodam ao mesmo tempo. Trocar a própria senha exige a atual e derruba as outras sessões. O administrador redefine com uma senha temporária, o que derruba todas as sessões e obriga a troca no próximo login; até lá a sessão só pode trocar a senha, consultar `/auth/eu` ou sair (`SENHA_EXPIRADA`).
- **2FA TOTP opcional** (RFC 6238: SHA-1, 6 dígitos, passo de 30 s, ±1 passo): um código aceito não vale de novo na mesma janela. O segredo fica cifrado no banco com XChaCha20-Poly1305 (chave `API_CHAVE_2FA`, com o id do usuário como dado associado). Os 8 códigos de recuperação têm 80 bits e só o SHA-256 deles é guardado. No login, a senha certa devolve um desafio de 5 minutos e uso único, e só o código gera a sessão. Códigos errados contam no bloqueio do usuário.
- **Sessões opacas**: tokens aleatórios com validade de 30 dias, dos quais só o hash é guardado. Logout, troca e redefinição de senha e desativação do usuário revogam sessões.
- **Auditoria encadeada por hash**: trilha append-only, com SHA-256 encadeado por empresa, consulta e verificação de integridade pela API e pelo app. Toda escrita grava sua linha na mesma transação, e falhas relevantes também ficam registradas (login, troca de senha, código 2FA). Senha, hash, segredo TOTP e código de recuperação nunca entram na trilha nem no log.
- **Âncora externa**: só a cadeia não detecta um superusuário do banco que apague as últimas linhas ou recalcule tudo. `estoque-cli ancorar` assina com HMAC-SHA256 o último elo de cada empresa, e `verificar-ancora` confere depois se aquele elo ainda existe com o mesmo hash e se a cadeia até ele está íntegra. O arquivo de âncoras vai para fora do servidor (e-mail, outro storage) e a chave fica longe do banco. Veja [como usar](#âncora-da-auditoria).
- **Dados sensíveis (LGPD)**: CPF completo, RG, salário, dados bancários e documentos do colaborador só aparecem com `rh.dados_sensiveis`. Nas listagens o CPF vem mascarado, e a busca por CPF exige a mesma permissão. Esses dados saem por uma rota própria, e cada leitura gera um registro `ver_sensivel` na auditoria. A trilha guarda só quais campos mudaram (nunca o salário ou a conta), e documento de colaborador entra nela sem nome de arquivo. No app, os dados sensíveis ficam ocultos até o clique em “Mostrar” e somem ao sair da aba.
- **Arquivos**: o tipo é conferido pelos bytes, nunca pelo nome ou pelo cabeçalho enviado. A chave do objeto é gerada pela API, o bucket é privado e o download passa pela API, que confere a permissão, audita e responde com `Cache-Control: no-store` e CSP `sandbox`.

## Arquitetura

```mermaid
flowchart LR
    app["App desktop<br/>(Slint, estoque-app)"]
    api["API<br/>(axum)"]
    pg[("PostgreSQL 18<br/>RLS por empresa")]
    s3[("MinIO / S3<br/>bucket privado")]
    cli["estoque-cli"]
    fora[("Arquivo de âncoras<br/>fora do servidor")]

    app -- "HTTP(S) · token opaco · X-Filial-Id" --> api
    api -- "papel estoque_api (sujeito ao RLS)" --> pg
    api -- "documentos e fotos" --> s3
    cli -- "papel estoque_owner: migrations,<br/>criar-empresa, seed-demo, ancorar" --> pg
    cli -. "âncoras HMAC (JSONL)" .-> fora
```

| Crate | O que é |
|---|---|
| `crates/dominio` | Tipos e regras puras: DTOs, validações (CPF, CNPJ, EAN-13, NF-e), permissões, qualidade de fornecedor, relatórios, CSV. Sem I/O. |
| `crates/api` | API HTTP (axum, sqlx). Migrations em `crates/api/migrations`, auditoria, autenticação, 2FA, PDF. |
| `crates/app` | App desktop em Slint. Fala só com a API, e nenhuma ação altera dados sem passar por ela. |
| `crates/cli` | `estoque-cli`: migrations, criar empresa, dados de demonstração, âncora da auditoria. |

### Decisões técnicas

- **Saldo mantido pelo banco**: a API só insere movimentações, e um trigger `SECURITY DEFINER` atualiza saldo, lote e custo médio. Para a API, as tabelas de saldo são só leitura.
- **Saldo negativo é impossível**: `CHECK (quantidade >= 0)` com trava de linha no trigger. Duas saídas simultâneas não passam do saldo, e a violação vira `ESTOQUE_SALDO_INSUFICIENTE`.
- **Qualidade calculada na leitura**: nota e classe saem de funções puras do domínio sobre as conferências e avaliações da janela. Não há nota materializada que possa ficar desatualizada.
- **Arquivos fora do banco**: metadados e SHA-256 ficam no Postgres e o conteúdo no S3 (MinIO local). Uma foto ativa por produto é garantida por um índice único parcial.
- **Sobreposição de férias barrada pelo banco**: `EXCLUDE USING gist` com `daterange` impede dois períodos ativos que se cruzem, mesmo com requisições simultâneas.
- **Uma tabela, três saídas**: cada relatório é montado uma vez como tabela genérica na API, e a prévia do app, o CSV e o PDF saem dela. O PDF é gerado à mão (Helvetica, A4 paisagem, cabeçalho repetido e “Página N de M”), sem biblioteca, para não trazer um motor de layout inteiro como dependência.
- **CSV seguro para planilha**: UTF-8 com BOM e `;`, para abrir direto no Excel em português. Célula que começa com `=`, `+`, `-` ou `@` recebe `'` na frente, para a planilha não executar fórmula vinda de um cadastro.
- **Decimais como string no JSON** (`"10.5000"`): quantidades e valores nunca passam por ponto flutuante, da tabela à tela.
- **Dados de demonstração pelas regras reais**: o `seed-demo` movimenta o estoque pela mesma função da API e grava a auditoria com datas retroativas em ordem cronológica, por isso a cadeia de hashes da demonstração verifica.

### Stack

Rust 1.99 (edição 2024), axum, sqlx (consultas em runtime), PostgreSQL 18, Argon2, RustCrypto (HMAC, SHA, XChaCha20-Poly1305), object_store (S3), utoipa (OpenAPI), Slint, cargo-packager, Docker Compose, GitHub Actions.

## Rodando em 5 minutos

Requer Docker com Compose. Para o app, também o Rust 1.99 ou um [instalador](#instalar-o-app).

```sh
docker compose up -d --build   # Postgres, MinIO, migrations e API em http://localhost:8080

# duas empresas fictícias com seis meses de movimento; a senha de TODOS os usuários de
# demonstração é a que você escolher aqui (10 a 128 caracteres)
export SEED_SENHA='escolha-uma-senha-longa'
docker compose run --rm -e SEED_SENHA migrate estoque-cli seed-demo

cargo run -p app               # ou o app instalado (estoque-app)
```

No app, entre com o CNPJ **99.999.999/0001-91**, o e-mail **admin@pontoexemplo.example** e a senha do `SEED_SENHA`. O `seed-demo` leva poucos segundos e só roda num banco sem nenhuma empresa. Para começar de novo, `docker compose down -v` apaga os volumes.

Pela API:

```sh
TOKEN=$(curl -s -X POST localhost:8080/auth/login -H 'content-type: application/json' \
  -d "{\"cnpj\":\"99999999000191\",\"email\":\"admin@pontoexemplo.example\",\"senha\":\"$SEED_SENHA\"}" | jq -r .token)
curl -s localhost:8080/auth/eu -H "authorization: Bearer $TOKEN"
curl -s localhost:8080/auditoria/verificar -H "authorization: Bearer $TOKEN"   # {"valida":true,"primeiro_invalido":null}
```

A documentação interativa da API fica em <http://localhost:8080/docs> (servida só com `API_DOCS=1`, que o compose define para desenvolvimento).

### Empresa própria, sem dados de demonstração

```sh
# cria a empresa, a filial matriz, os perfis padrão e o administrador
# (a senha é pedida no terminal, mín. 10 caracteres)
docker compose run --rm migrate estoque-cli criar-empresa \
  --razao-social "Acme Ltda" --nome-fantasia Acme --cnpj 11222333000181 \
  --admin-nome "Ada Admin" --admin-cpf 11144477735 --admin-email ada@acme.com
```

Para scripts, a senha pode vir da variável `ESTOQUE_ADMIN_SENHA`, em vez do prompt. Existe também a flag `--admin-senha`, mas **evite-a**: o valor fica visível em `ps` e no histórico do shell.

### Documentos e fotos

Ficam no MinIO do compose (compatível com S3), no bucket privado `estoque` criado pelo serviço `minio-init`. O console fica em <http://localhost:9001> (usuário `estoque`, senha `dev_minio_123`, só para desenvolvimento). A API lê `S3_ENDPOINT`, `S3_BUCKET`, `S3_REGIAO`, `S3_ACESSO` e `S3_SEGREDO`, todas obrigatórias.

```sh
curl -s localhost:8080/documentos -H "authorization: Bearer $TOKEN" \
  -F entidade=parceiro -F entidade_id=ID_DO_PARCEIRO -F tipo=certidao -F arquivo=@certidao.pdf
curl -s localhost:8080/documentos/ID_DO_DOCUMENTO/conteudo -H "authorization: Bearer $TOKEN" -o certidao.pdf
```

## Usuários de demonstração

O `seed-demo` cria duas empresas fictícias com CNPJs gerados, nomes inventados e e-mails no domínio reservado `.example`. Cada empresa tem um usuário por perfil padrão, todos com atribuição em todas as filiais, sem troca obrigatória de senha e sem 2FA. **A senha de todos é a do `SEED_SENHA`.** Nenhuma senha fica no repositório.

| Empresa (CNPJ) | Perfil | E-mail |
|---|---|---|
| Ponto Exemplo Papelaria (99.999.999/0001-91) | Administrador | `admin@pontoexemplo.example` |
| | Gerente | `gerente@pontoexemplo.example` |
| | Estoquista | `estoquista@pontoexemplo.example` |
| | RH | `rh@pontoexemplo.example` |
| | Consulta | `consulta@pontoexemplo.example` |
| Ferragens Modelo (87.654.321/0001-98) | Administrador | `admin@ferragensmodelo.example` |
| | Gerente | `gerente@ferragensmodelo.example` |
| | Estoquista | `estoquista@ferragensmodelo.example` |
| | RH | `rh@ferragensmodelo.example` |
| | Consulta | `consulta@ferragensmodelo.example` |

Para cada empresa, o seed cria:

- a matriz e mais duas filiais na papelaria, ou mais uma na ferragens;
- 40 ou 36 produtos, alguns com lote e validade e outros com número de série;
- 8 fornecedores: três classe A, dois B, um C, um bloqueado no meio do período e um em homologação;
- clientes e 10 colaboradores, com férias passadas, em curso e futuras;
- cerca de seis meses de notas de entrada e saída com conferência;
- transferências (uma ainda a receber), ajustes, estoque mínimo e um lote vencendo em 20 dias.

Tudo é gravado com auditoria, e `GET /auditoria/verificar` dá válido nas duas empresas. Entre nas duas empresas para ver o isolamento: cada uma só enxerga os próprios dados.

## App desktop

Cliente desktop em [Slint](https://slint.dev) (`crates/app`, binário `estoque-app`). Com a API no ar:

```sh
cargo run -p app
```

No Linux, a compilação exige bibliotecas de sistema:

- Debian/Ubuntu: `sudo apt-get install libfontconfig1-dev libxkbcommon-dev libwayland-dev`
- Arch/Manjaro: `sudo pacman -S fontconfig libxkbcommon wayland`

Os diálogos de abrir e salvar arquivo (documentos, fotos e exportações) usam o `xdg-desktop-portal` do desktop, sem bibliotecas extras na compilação. Ele já vem no GNOME e no KDE. Em outros ambientes, instale o portal da sua interface (ex.: `xdg-desktop-portal-gtk`).

Na primeira execução o app pergunta o endereço do servidor (padrão `http://localhost:8080`). Para trocá-lo depois, use “Configurar servidor” na tela de login. A configuração (servidor, último CNPJ usado e tema) fica em:

- Linux: `~/.config/estoque-app/config.json`
- Windows: `%APPDATA%\estoque\estoque-app\config\config.json`
- macOS: `~/Library/Application Support/br.estoque.estoque-app/config.json`

### Traduções

Os textos usam `@tr()` (fonte em pt-BR) e há um catálogo em inglês. Para regenerar o modelo `.pot` a partir das telas:

```sh
cargo install slint-tr-extractor
slint-tr-extractor $(find crates/app/ui -name "*.slint" | sort) -o crates/app/lang/estoque.pot
```

Para adicionar um idioma, copie o `.pot` para `crates/app/lang/<idioma>/LC_MESSAGES/app.po`, preencha os `msgstr` e ajuste o cabeçalho `Language`. Os catálogos são embutidos no binário pelo `build.rs`, e um teste confere que o catálogo `en` cobre todo o `.pot`.

## Instalar o app

Os instaladores são gerados pelo [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) e publicados pelo GitHub Actions (`.github/workflows/release.yml`) quando uma tag `v*` é enviada:

| Sistema | Formato | Observação |
|---|---|---|
| Linux | `.deb`, `.AppImage` | O `.deb` instala `/usr/bin/estoque-app`, o atalho “Estoque” e os ícones. |
| Windows | `.msi` | Gerado com WiX. |
| macOS | `.dmg` | Gerado no `macos-latest` (Apple Silicon). Não há build Intel. |

Os instaladores **não são assinados**, então o sistema avisa na primeira execução:

- **Windows (SmartScreen)**: “O Windows protegeu o computador”. Clique em **Mais informações** e depois em **Executar assim mesmo**.
- **macOS (Gatekeeper)**: “não pode ser aberto porque o desenvolvedor não pode ser verificado”. Clique no app com o botão direito, escolha **Abrir** e confirme. Outra opção: **Ajustes do Sistema → Privacidade e Segurança → Abrir Mesmo Assim**.
- **Linux**: `sudo apt install ./estoque-app_0.1.0_amd64.deb` (o pacote se chama `estoque` e depende de `ca-certificates`). Para o AppImage: `chmod +x` e execute.

Para gerar localmente, na raiz do repositório:

```sh
cargo install cargo-packager --version 0.11.8 --locked
cargo packager --release -p app -o dist
```

**Publicar uma versão**: suba `version` em `crates/app/Cargo.toml`, faça o commit, espere o CI ficar verde nesse commit e só então envie a tag correspondente (`git tag v0.2.0 && git push origin v0.2.0`). O workflow de release não roda os testes (eles precisam do Postgres, que só sobe em runner Linux): **marque só commits com CI verde**. Ele confere se a tag bate com a versão do crate, gera os pacotes nos três sistemas e cria um release **em rascunho** com os arquivos anexados. Se um sistema falhar, o rascunho sai com os formatos que deram certo.

**Ensaio sem tag**: em **Actions → Release → Run workflow** o mesmo workflow gera os instaladores e os deixa como artefatos da execução, sem conferir tag nem criar release.

Só o `.deb` foi testado de ponta a ponta: instalado num Debian limpo, sem bibliotecas faltando, e aberto sob Xvfb. Os demais formatos saem do CI e não foram testados em máquina real.

## Linha de comando (`estoque-cli`)

Usa `DATABASE_URL` com o papel dono do banco. No compose, rode como `docker compose run --rm migrate estoque-cli <comando>`. Com Rust instalado, `cargo run -p cli -- <comando>` lê o `.env`.

| Comando | O que faz |
|---|---|
| `migrate` | Aplica as migrations. |
| `criar-empresa ...` | Cria empresa, filial matriz, perfis padrão e o administrador. |
| `seed-demo` | Popula um banco **vazio** com as duas empresas de demonstração (senha por `SEED_SENHA`). |
| `ancorar` | Imprime uma âncora HMAC (JSON) por empresa. |
| `verificar-ancora <arquivo>` | Confere um arquivo de âncoras contra o banco. Sai com código 1 se algo não bater. |

### Âncora da auditoria

A chave vem só de `AUDITORIA_CHAVE_ANCORA` (32 bytes ou mais em hex, `openssl rand -hex 32`), nunca de flag. Guarde-a longe do banco e do servidor: quem tem a chave consegue refazer âncoras. O valor do `.env.example` é só para desenvolvimento.

```sh
export AUDITORIA_CHAVE_ANCORA=...   # a sua chave

# periodicamente (ex.: cron diário): acrescente as âncoras e copie o arquivo para fora do servidor
docker compose run --rm -T -e AUDITORIA_CHAVE_ANCORA migrate estoque-cli ancorar >> ancoras.jsonl

# a qualquer momento: confere cada âncora contra o banco atual
docker compose run --rm -T -e AUDITORIA_CHAVE_ANCORA -v "$PWD/ancoras.jsonl:/ancoras.jsonl:ro" \
  migrate estoque-cli verificar-ancora /ancoras.jsonl
```

Cada linha traz `{empresa_id, cnpj, auditoria_id, hash, em, hmac}`. A verificação, linha a linha, responde `OK` ou `FALHA` com o motivo:

- HMAC não confere: chave errada ou arquivo alterado;
- a linha ancorada não existe mais: trilha truncada;
- o hash difere do ancorado;
- a cadeia está quebrada antes da âncora.

`ancorar` recusa assinar se a cadeia de alguma empresa já estiver quebrada.

## Segurança em produção

- O compose publica Postgres e API só em `127.0.0.1`. Exponha a API por um proxy reverso (nginx, Caddy, Traefik) que termine o TLS, porque a API fala HTTP puro.
- Deixe `API_DOCS` desligado. Sem ele a API não serve `/docs` nem `/openapi.json`.
- As senhas do `docker-compose.yml`, do `.env.example` e de `docker/postgres/init.sql`, e as chaves de desenvolvimento, servem só para uso local. Troque-as antes de qualquer implantação.
- Documentos: use um bucket **privado** (sem acesso público nem listagem anônima), com credenciais exclusivas da API limitadas a esse bucket (ler, gravar, apagar), e troque-as periodicamente. Nunca exponha o bucket diretamente, nem as portas 9000/9001 do MinIO.
- 2FA: a API cifra os segredos com `API_CHAVE_2FA` (32 bytes em hex, `openssl rand -hex 32`). Gere a sua, guarde-a fora do repositório e do banco e não a troque depois. Segredos cifrados com a chave anterior deixam de abrir, e o administrador teria de remover o 2FA de cada usuário. Sem a chave, ativar 2FA responde `INDISPONIVEL` e quem já tem 2FA não consegue entrar.
- Âncora: rode `estoque-cli ancorar` periodicamente e guarde o arquivo e a `AUDITORIA_CHAVE_ANCORA` fora do servidor do banco.
- Atrás do proxy, o IP gravado na auditoria (e usado no limite de logins) é o do proxy, porque a API ainda não lê `X-Forwarded-For`. Como todos os clientes passam a dividir um IP, limite o login no proxy e desligue o da API com `API_LOGIN_POR_MINUTO=0` (padrão: 10 por IP por minuto).
- Não rode `seed-demo` em produção. Ele cria usuários com uma senha conhecida e só existe para demonstração.

## Testes e qualidade

Com o Postgres do compose no ar e `DATABASE_URL`/`API_DATABASE_URL` definidos (veja `.env.example`):

```sh
cargo test --workspace
```

Nos testes, `DATABASE_URL` é o superusuário, porque cada `#[sqlx::test]` cria o próprio banco e aplica as migrations. Os testes de API sobem o roteador real contra esse banco. Os do app sobem a API em processo e dirigem a interface Slint sem tela (`i-slint-backend-testing`), clicando pelos rótulos acessíveis.

- **506 testes** em 55 binários de teste (domínio, API, app e CLI), todos passando (`cargo test --workspace`, 16/12/2026). Entre eles: isolamento entre empresas, permissões por filial, concorrência no saldo, auditoria conferida linha a linha em cada rota de escrita, adulteração detectada pela âncora, 2FA com TOTP calculado e o seed com a cadeia válida.
- **Clippy pedante** no workspace inteiro (`clippy::pedantic`), com `-D warnings` no CI.
- **`cargo audit`** no CI. Dois avisos são ignorados de propósito: vêm só dos drivers MySQL/SQLite opcionais do sqlx, que aparecem no `Cargo.lock` mas não são compilados.
- **CI** (GitHub Actions, Rust 1.99 fixo, actions de terceiros fixadas por SHA de commit): `cargo fmt --check`, clippy, testes contra PostgreSQL 18 e `msgfmt --check` nos catálogos de tradução.

## Limites conhecidos

- **Sem envio de e-mail**: não há “esqueci minha senha”. A redefinição é feita pelo administrador, que repassa a senha temporária por fora.
- **Chave do 2FA sem rotação**: trocar `API_CHAVE_2FA` invalida os segredos existentes, e não há recifragem.
- **Bloqueio por tentativas usado contra o dono**: quem tem uma sessão roubada (ou sabe a senha) consegue provocar o bloqueio de 15 minutos com senhas atuais erradas na troca de senha.
- **IP atrás de proxy**: `X-Forwarded-For` não é lido (veja [Segurança em produção](#segurança-em-produção)).
- **CPF por tentativa**: como o CPF é único por empresa, quem pode cadastrar colaborador descobre por tentativa se um CPF já existe. Cada tentativa fica na auditoria.
- **Âncora**: cobre a trilha só até o último elo ancorado. O que veio depois depende da verificação da cadeia e da próxima âncora, e a periodicidade fica a cargo de quem opera.
- **Relatórios**: o PDF sai sem compressão (Helvetica, sem fontes embutidas), o CSV não traz a linha de totais e o limite é de 10 000 linhas.
- **Foto do produto**: cada abertura do diálogo de um produto com foto grava um `baixar` na auditoria. No app, a foto só aparece para quem pode editar o produto ou o estoque mínimo.
- **Instaladores**: não são assinados (veja [Instalar o app](#instalar-o-app)). `.AppImage`, `.msi` e `.dmg` não foram testados localmente, e o `.dmg` é só para Apple Silicon.
- **Dados de demonstração**: o seed não cria documentos nem fotos, porque eles exigem o storage. O cartão “documentos vencendo” fica em 0.

Fora do escopo: emissão de NF-e/SEFAZ, financeiro, pedidos de compra/venda, WebAuthn, assinatura de código dos instaladores e demonstração hospedada.

## Roadmap

1. Plano 1 — Fundação: multiempresa, RLS, auditoria, auth, permissões, cadastros (concluído).
2. Plano 2 — App desktop (Slint): configuração do servidor, login, escolha de filial, menu, tema claro/escuro, i18n, telas de cadastro e auditoria (concluído).
3. Plano 3 — Produtos e estoque: produtos, parceiros, notas de entrada/saída (registro), livro-razão, custo médio, transferências, lote/validade/série (concluído).
4. Plano 4 — Fornecedores: status, conferência no recebimento, avaliações, classificação A/B/C, documentos (MinIO/S3) (concluído).
5. Plano 5 — RH: cadastro completo de colaboradores, férias, documentos, LGPD (concluído).
6. Plano 6 — Relatórios e dashboard, exportação CSV/PDF (concluído).
7. Plano 7 — Entrega: login por empresa, troca e redefinição de senha com revogação de sessões, 2FA opcional, âncora externa da auditoria, foto do produto, dados de demonstração, instaladores e release (concluído).

© Luiz Vigiato. Todos os direitos reservados. O código é público apenas para avaliação.
