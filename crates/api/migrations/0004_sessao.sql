CREATE TABLE sessao (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    usuario_id uuid NOT NULL,
    token_hash bytea UNIQUE NOT NULL,
    criada_em timestamptz NOT NULL DEFAULT now(),
    ultimo_uso timestamptz NOT NULL DEFAULT now(),
    expira_em timestamptz NOT NULL,
    revogada boolean NOT NULL DEFAULT false,
    FOREIGN KEY (empresa_id, usuario_id) REFERENCES usuario (empresa_id, id)
);
ALTER TABLE sessao ENABLE ROW LEVEL SECURITY;
CREATE POLICY isolamento ON sessao TO estoque_app
    USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id());
GRANT SELECT, INSERT, UPDATE ON sessao TO estoque_app;
