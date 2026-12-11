CREATE TABLE auditoria (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    usuario_id uuid,
    filial_id uuid,
    ip inet,
    acao text NOT NULL,
    entidade text NOT NULL,
    entidade_id text NOT NULL,
    antes jsonb,
    depois jsonb,
    criado_em timestamptz NOT NULL,
    hash_anterior bytea NOT NULL,
    hash bytea NOT NULL,
    FOREIGN KEY (empresa_id, filial_id) REFERENCES filial (empresa_id, id)
);
CREATE INDEX auditoria_empresa_id_idx ON auditoria (empresa_id, id);
ALTER TABLE auditoria ENABLE ROW LEVEL SECURITY;
CREATE POLICY isolamento ON auditoria TO estoque_app
    USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id());
-- Imutavel para a aplicacao: sem UPDATE/DELETE.
GRANT SELECT, INSERT ON auditoria TO estoque_app;
