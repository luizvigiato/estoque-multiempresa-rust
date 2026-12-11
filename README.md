# Estoque

API multiempresa de controle de estoque em Rust, pensada para mostrar como construir um backend multi-tenant seguro: o isolamento entre empresas é garantido pelo próprio PostgreSQL (Row-Level Security), toda escrita de negócio é auditada em uma trilha à prova de adulteração e o acesso é controlado por permissões por filial.

## Funcionalidades (Plano 1 — Fundação)

- **Multiempresa com RLS**: cada requisição roda numa transação com o contexto da empresa; o banco recusa linhas de outros tenants mesmo se a aplicação errar.
- **Auditoria encadeada por hash**: trilha append-only (SHA-256 encadeado por empresa) com endpoint de consulta e de verificação de integridade.
- **Permissões por filial**: perfis com permissões atribuídos globalmente ou a uma filial; permissões de nível empresa exigem atribuição global.
- **Sessões opacas**: tokens aleatórios (só o hash é guardado), logout, bloqueio por tentativas e revogação ao desativar usuário.
- Cadastros de empresa, filiais, perfis e usuários; documentos (CPF/CNPJ/EAN-13/NF-e) validados no domínio; OpenAPI com Swagger UI.

## Stack

Rust (edição 2024), axum, sqlx (consultas em runtime), PostgreSQL 18, argon2, utoipa, Docker Compose.

## Rodando em 5 minutos

Requer Docker com Compose.

```sh
docker compose up -d --build   # sobe o Postgres, aplica as migrations e inicia a API

# cria a primeira empresa e o administrador (a senha é pedida no terminal, mín. 10 caracteres)
docker compose run --rm migrate estoque-cli criar-empresa \
  --razao-social "Acme Ltda" --nome-fantasia Acme --cnpj 11222333000181 \
  --admin-nome "Ada Admin" --admin-cpf 11144477735 --admin-email ada@acme.com

# login e primeira chamada autenticada
TOKEN=$(curl -s -X POST localhost:8080/auth/login -H 'content-type: application/json' \
  -d '{"email":"ada@acme.com","senha":"SUA_SENHA"}' | jq -r .token)
curl -s localhost:8080/auth/eu -H "authorization: Bearer $TOKEN"
```

Documentação interativa da API: <http://localhost:8080/docs>

Para uso em scripts, a senha pode vir da variável `ESTOQUE_ADMIN_SENHA` (em vez do prompt).

## Testes

Com o Postgres do compose no ar e `DATABASE_URL`/`API_DATABASE_URL` definidos (veja `.env.example`):

```sh
cargo test --workspace
```

## Roadmap

1. Plano 1 — Fundação: multiempresa, RLS, auditoria, auth, permissões, cadastros (concluído).
2. Plano 2 — Catálogo de produtos, categorias e unidades.
3. Plano 3 — Fornecedores e compras.
4. Plano 4 — Movimentações de estoque (entrada, saída, ajuste, transferência entre filiais).
5. Plano 5 — Colaboradores e RH (dados sensíveis protegidos).
6. Plano 6 — Relatórios e indicadores.
7. Plano 7 — Notas fiscais (NF-e) e acabamento para produção.

© Luiz Vigiato. Todos os direitos reservados. O código é público apenas para avaliação.
