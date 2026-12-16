-- Troca e redefinicao de senha (Plano 7, Task 2) e o esquema do 2FA TOTP (Task 3), numa
-- migration so. `usuario` ja tem RLS e GRANT de tabela inteira (0003): as colunas novas
-- herdam os dois.
ALTER TABLE usuario
    -- Senha temporaria definida pelo administrador: a sessao so troca a senha ou sai.
    ADD COLUMN trocar_senha boolean NOT NULL DEFAULT false,
    ADD COLUMN senha_alterada_em timestamptz,
    -- Segredo TOTP cifrado (XChaCha20-Poly1305, nonce de 24 bytes). Segredo sem
    -- `totp_ativado_em` = ativacao iniciada e ainda nao confirmada.
    ADD COLUMN totp_segredo bytea,
    ADD COLUMN totp_nonce bytea,
    ADD COLUMN totp_ativado_em timestamptz,
    -- Ultimo passo de 30 s aceito: o mesmo codigo nao vale duas vezes.
    ADD COLUMN totp_ultimo_passo bigint,
    ADD CONSTRAINT usuario_totp_cifrado CHECK (
        (totp_segredo IS NULL) = (totp_nonce IS NULL)
        AND (totp_nonce IS NULL OR octet_length(totp_nonce) = 24)
    ),
    ADD CONSTRAINT usuario_totp_ativado CHECK (totp_ativado_em IS NULL OR totp_segredo IS NOT NULL);

-- Codigos de recuperacao do 2FA: so o hash, uso unico.
CREATE TABLE recuperacao_2fa (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    usuario_id uuid NOT NULL,
    hash bytea NOT NULL,
    usado_em timestamptz,
    FOREIGN KEY (empresa_id, usuario_id) REFERENCES usuario (empresa_id, id)
);
CREATE INDEX recuperacao_2fa_usuario ON recuperacao_2fa (usuario_id);
ALTER TABLE recuperacao_2fa ENABLE ROW LEVEL SECURITY;
CREATE POLICY isolamento ON recuperacao_2fa TO estoque_app
    USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id());
-- DELETE: desativar o 2FA ou gerar codigos novos descarta os antigos.
GRANT SELECT, INSERT, DELETE ON recuperacao_2fa TO estoque_app;
GRANT UPDATE (usado_em) ON recuperacao_2fa TO estoque_app;

-- Desafio do login com 2FA: token opaco (so o SHA-256 aqui), curto e de uso unico.
CREATE TABLE desafio_2fa (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    usuario_id uuid NOT NULL,
    token_hash bytea UNIQUE NOT NULL,
    criado_em timestamptz NOT NULL DEFAULT now(),
    expira_em timestamptz NOT NULL,
    usado_em timestamptz,
    FOREIGN KEY (empresa_id, usuario_id) REFERENCES usuario (empresa_id, id)
);
ALTER TABLE desafio_2fa ENABLE ROW LEVEL SECURITY;
CREATE POLICY isolamento ON desafio_2fa TO estoque_app
    USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id());
GRANT SELECT, INSERT ON desafio_2fa TO estoque_app;
GRANT UPDATE (usado_em) ON desafio_2fa TO estoque_app;

-- O desafio chega sem sessao, como o token em `auth_buscar_sessao` (0006): SECURITY DEFINER
-- so para descobrir empresa e usuario de um desafio vivo; consumir fica com a API, sob RLS.
CREATE FUNCTION auth_buscar_desafio(p_token_hash bytea)
RETURNS TABLE (desafio_id uuid, usuario_id uuid, empresa_id uuid)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public AS $$
    SELECT d.id, d.usuario_id, d.empresa_id
    FROM public.desafio_2fa d
    JOIN public.usuario u ON u.empresa_id = d.empresa_id AND u.id = d.usuario_id
    WHERE d.token_hash = p_token_hash
      AND d.usado_em IS NULL
      AND d.expira_em > now()
      AND u.ativo
$$;

REVOKE ALL ON FUNCTION auth_buscar_desafio(bytea) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION auth_buscar_desafio(bytea) TO estoque_app;
