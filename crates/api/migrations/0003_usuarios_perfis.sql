CREATE TABLE colaborador (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    nome text NOT NULL,
    cpf char(11) NOT NULL,
    UNIQUE (empresa_id, cpf),
    UNIQUE (empresa_id, id)
);

CREATE TABLE usuario (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    colaborador_id uuid NOT NULL UNIQUE,
    email text NOT NULL,
    senha_hash text NOT NULL,
    ativo boolean NOT NULL DEFAULT true,
    tentativas_falhas int NOT NULL DEFAULT 0,
    bloqueado_ate timestamptz,
    ultimo_acesso timestamptz,
    UNIQUE (empresa_id, id),
    FOREIGN KEY (empresa_id, colaborador_id) REFERENCES colaborador (empresa_id, id)
);
CREATE UNIQUE INDEX usuario_email_unico ON usuario (lower(email));

CREATE TABLE perfil (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    nome text NOT NULL,
    UNIQUE (empresa_id, nome),
    UNIQUE (empresa_id, id)
);

CREATE TABLE perfil_permissao (
    perfil_id uuid NOT NULL,
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    permissao text NOT NULL,
    PRIMARY KEY (perfil_id, permissao),
    FOREIGN KEY (empresa_id, perfil_id) REFERENCES perfil (empresa_id, id) ON DELETE CASCADE
);

CREATE TABLE atribuicao (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    usuario_id uuid NOT NULL,
    filial_id uuid, -- null = todas as filiais
    perfil_id uuid NOT NULL,
    FOREIGN KEY (empresa_id, usuario_id) REFERENCES usuario (empresa_id, id),
    FOREIGN KEY (empresa_id, filial_id) REFERENCES filial (empresa_id, id),
    FOREIGN KEY (empresa_id, perfil_id) REFERENCES perfil (empresa_id, id)
);
CREATE UNIQUE INDEX atribuicao_unica ON atribuicao
    (usuario_id, coalesce(filial_id, '00000000-0000-0000-0000-000000000000'), perfil_id);

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['colaborador', 'usuario', 'perfil', 'perfil_permissao', 'atribuicao'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('CREATE POLICY isolamento ON %I TO estoque_app
            USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id())', t);
    END LOOP;
END $$;

GRANT SELECT, INSERT, UPDATE ON colaborador, usuario, perfil TO estoque_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON perfil_permissao, atribuicao TO estoque_app;
