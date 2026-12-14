-- Fornecedores: situacao, condicoes comerciais, produtos fornecidos, conferencia de
-- recebimento, avaliacoes manuais, configuracao da qualidade e documentos anexos.

ALTER TABLE parceiro
    ADD COLUMN situacao_fornecedor text
        CHECK (situacao_fornecedor IN ('em_homologacao', 'ativo', 'bloqueado', 'inativo')),
    ADD COLUMN motivo_bloqueio text,
    ADD COLUMN prazo_entrega_dias int CHECK (prazo_entrega_dias BETWEEN 0 AND 365),
    ADD COLUMN prazo_pagamento_dias int CHECK (prazo_pagamento_dias BETWEEN 0 AND 365);

-- Fornecedores existentes ja recebiam notas: entram como ativos.
UPDATE parceiro SET situacao_fornecedor = 'ativo' WHERE fornecedor;

ALTER TABLE parceiro
    ADD CONSTRAINT parceiro_situacao_fornecedor
        CHECK (fornecedor = (situacao_fornecedor IS NOT NULL)),
    ADD CONSTRAINT parceiro_motivo_bloqueio
        CHECK (situacao_fornecedor <> 'bloqueado' OR motivo_bloqueio IS NOT NULL);

CREATE TABLE produto_fornecedor (
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    parceiro_id uuid NOT NULL,
    produto_id uuid NOT NULL,
    PRIMARY KEY (parceiro_id, produto_id),
    FOREIGN KEY (empresa_id, parceiro_id) REFERENCES parceiro (empresa_id, id),
    FOREIGN KEY (empresa_id, produto_id) REFERENCES produto (empresa_id, id)
);
CREATE INDEX produto_fornecedor_produto_idx ON produto_fornecedor (produto_id);

-- Uma conferencia por nota de entrada, gravada junto com a nota; so-insercao.
CREATE TABLE conferencia (
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    nota_id uuid PRIMARY KEY,
    data_prevista date NOT NULL,
    data_recebida date NOT NULL,
    quantidade_conforme boolean NOT NULL,
    sem_avaria boolean NOT NULL,
    observacao text,
    nota numeric(5, 2) NOT NULL CHECK (nota BETWEEN 0 AND 100),
    FOREIGN KEY (empresa_id, nota_id) REFERENCES nota (empresa_id, id)
);

CREATE TABLE avaliacao_fornecedor (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    parceiro_id uuid NOT NULL,
    preco smallint NOT NULL CHECK (preco BETWEEN 1 AND 5),
    atendimento smallint NOT NULL CHECK (atendimento BETWEEN 1 AND 5),
    documentacao smallint NOT NULL CHECK (documentacao BETWEEN 1 AND 5),
    nota numeric(5, 2) NOT NULL CHECK (nota BETWEEN 0 AND 100),
    comentario text,
    avaliado_por uuid NOT NULL,
    criado_em timestamptz NOT NULL DEFAULT now(),
    UNIQUE (empresa_id, id),
    FOREIGN KEY (empresa_id, parceiro_id) REFERENCES parceiro (empresa_id, id),
    FOREIGN KEY (empresa_id, avaliado_por) REFERENCES usuario (empresa_id, id)
);
CREATE INDEX avaliacao_fornecedor_parceiro_idx ON avaliacao_fornecedor (parceiro_id, criado_em);

-- Sem linha = padroes de `ConfigQualidade::default`. CHECKs espelham `ConfigQualidade::validar`.
CREATE TABLE config_qualidade (
    empresa_id uuid PRIMARY KEY REFERENCES empresa (id),
    peso_automatico smallint NOT NULL CHECK (peso_automatico BETWEEN 0 AND 100),
    janela_meses smallint NOT NULL CHECK (janela_meses BETWEEN 1 AND 36),
    limite_a numeric(5, 2) NOT NULL CHECK (limite_a BETWEEN 0 AND 100),
    limite_b numeric(5, 2) NOT NULL CHECK (limite_b BETWEEN 0 AND 100),
    limite_alerta numeric(5, 2) NOT NULL CHECK (limite_alerta BETWEEN 0 AND 100),
    CHECK (limite_a > limite_b)
);

-- Metadados de arquivos guardados no object store. `entidade_id` e polimorfico
-- (parceiro ou nota) e por isso sem FK: a API confere a existencia na empresa.
-- `filial_id` e a filial da nota (documento de parceiro nao tem filial).
-- Remover = marcar `removido_em`; o objeto e a linha ficam.
CREATE TABLE documento (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    entidade text NOT NULL CHECK (entidade IN ('parceiro', 'nota')),
    entidade_id uuid NOT NULL,
    filial_id uuid,
    tipo text NOT NULL,
    nome_arquivo text NOT NULL,
    content_type text NOT NULL,
    tamanho bigint NOT NULL CHECK (tamanho > 0),
    sha256 char(64) NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    validade date,
    chave_objeto text NOT NULL UNIQUE,
    enviado_por uuid NOT NULL,
    criado_em timestamptz NOT NULL DEFAULT now(),
    removido_em timestamptz,
    removido_por uuid,
    UNIQUE (empresa_id, id),
    CHECK ((entidade = 'nota') = (filial_id IS NOT NULL)),
    CHECK ((removido_em IS NULL) = (removido_por IS NULL)),
    FOREIGN KEY (empresa_id, filial_id) REFERENCES filial (empresa_id, id),
    FOREIGN KEY (empresa_id, enviado_por) REFERENCES usuario (empresa_id, id),
    FOREIGN KEY (empresa_id, removido_por) REFERENCES usuario (empresa_id, id)
);
CREATE INDEX documento_entidade_idx ON documento (entidade, entidade_id);

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['produto_fornecedor', 'conferencia', 'avaliacao_fornecedor',
                             'config_qualidade', 'documento'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('CREATE POLICY isolamento ON %I TO estoque_app
            USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id())', t);
    END LOOP;
END $$;

GRANT SELECT, INSERT, DELETE ON produto_fornecedor TO estoque_app;
-- Conferencia e avaliacao sao imutaveis.
GRANT SELECT, INSERT ON conferencia, avaliacao_fornecedor TO estoque_app;
GRANT SELECT, INSERT, UPDATE ON config_qualidade TO estoque_app;
GRANT SELECT, INSERT, UPDATE (removido_em, removido_por) ON documento TO estoque_app;

-- Remocao de documento e definitiva.
CREATE FUNCTION documento_remocao_definitiva() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'remocao de documento nao pode ser desfeita'
        USING ERRCODE = '23514', CONSTRAINT = 'documento_remocao_definitiva';
END $$;

CREATE TRIGGER documento_remocao_definitiva BEFORE UPDATE ON documento
    FOR EACH ROW WHEN (OLD.removido_em IS NOT NULL)
    EXECUTE FUNCTION documento_remocao_definitiva();
