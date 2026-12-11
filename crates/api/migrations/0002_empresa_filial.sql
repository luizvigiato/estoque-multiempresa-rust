CREATE TABLE empresa (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    razao_social text NOT NULL,
    nome_fantasia text NOT NULL,
    cnpj char(14) UNIQUE NOT NULL,
    inscricao_estadual text,
    regime_tributario text NOT NULL CHECK (regime_tributario IN ('simples', 'presumido', 'real')),
    endereco jsonb NOT NULL DEFAULT '{}',
    contatos jsonb NOT NULL DEFAULT '{}',
    criado_em timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE empresa ENABLE ROW LEVEL SECURITY;
CREATE POLICY isolamento ON empresa TO estoque_app
    USING (id = app_empresa_id()) WITH CHECK (id = app_empresa_id());
GRANT SELECT, INSERT, UPDATE ON empresa TO estoque_app;

CREATE TABLE filial (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    nome text NOT NULL,
    cnpj char(14) UNIQUE NOT NULL,
    endereco jsonb NOT NULL DEFAULT '{}',
    matriz boolean NOT NULL DEFAULT false,
    ativa boolean NOT NULL DEFAULT true,
    UNIQUE (empresa_id, id)
);
CREATE UNIQUE INDEX filial_matriz_unica ON filial (empresa_id) WHERE matriz;
ALTER TABLE filial ENABLE ROW LEVEL SECURITY;
CREATE POLICY isolamento ON filial TO estoque_app
    USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id());
GRANT SELECT, INSERT, UPDATE ON filial TO estoque_app;
