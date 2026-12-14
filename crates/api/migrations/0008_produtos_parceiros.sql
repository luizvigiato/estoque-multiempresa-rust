-- Cadastro unico de parceiros (fornecedor e/ou cliente) e de produtos.

CREATE TABLE parceiro (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    documento varchar(14) NOT NULL,
    tipo_documento text NOT NULL CHECK (tipo_documento IN ('cpf', 'cnpj')),
    nome text NOT NULL,
    fornecedor boolean NOT NULL DEFAULT false,
    cliente boolean NOT NULL DEFAULT false,
    endereco jsonb NOT NULL DEFAULT '{}',
    contatos jsonb NOT NULL DEFAULT '{}',
    ativo boolean NOT NULL DEFAULT true,
    criado_em timestamptz NOT NULL DEFAULT now(),
    UNIQUE (empresa_id, documento),
    UNIQUE (empresa_id, id),
    CHECK (fornecedor OR cliente),
    CHECK (documento ~ CASE tipo_documento WHEN 'cpf' THEN '^[0-9]{11}$' ELSE '^[0-9]{14}$' END)
);

CREATE TABLE produto (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    codigo text NOT NULL,
    ean char(13) CHECK (ean ~ '^[0-9]{13}$'),
    descricao text NOT NULL,
    unidade text NOT NULL CHECK (unidade IN ('UN', 'CX', 'PC', 'KG', 'G', 'L', 'ML', 'M')),
    ncm char(8) CHECK (ncm ~ '^[0-9]{8}$'),
    categoria text,
    fornecedor_principal_id uuid,
    rastreio text NOT NULL DEFAULT 'nenhum' CHECK (rastreio IN ('nenhum', 'lote', 'serie')),
    ativo boolean NOT NULL DEFAULT true,
    criado_em timestamptz NOT NULL DEFAULT now(),
    UNIQUE (empresa_id, codigo),
    UNIQUE (empresa_id, ean),
    UNIQUE (empresa_id, id),
    FOREIGN KEY (empresa_id, fornecedor_principal_id) REFERENCES parceiro (empresa_id, id)
);

CREATE TABLE produto_minimo (
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    filial_id uuid NOT NULL,
    produto_id uuid NOT NULL,
    quantidade numeric(18, 4) NOT NULL CHECK (quantidade >= 0),
    PRIMARY KEY (filial_id, produto_id),
    FOREIGN KEY (empresa_id, filial_id) REFERENCES filial (empresa_id, id),
    FOREIGN KEY (empresa_id, produto_id) REFERENCES produto (empresa_id, id)
);

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['parceiro', 'produto', 'produto_minimo'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('CREATE POLICY isolamento ON %I TO estoque_app
            USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id())', t);
    END LOOP;
END $$;

GRANT SELECT, INSERT, UPDATE ON parceiro, produto TO estoque_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON produto_minimo TO estoque_app;
