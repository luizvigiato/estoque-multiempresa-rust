-- RH: cadastro completo do colaborador, registro de ferias e documentos de colaborador.

-- Colunas novas anulaveis: colaboradores minimos (Plano 1, CLI) continuam validos.
-- `endereco` segue o formato de empresa/filial (objeto jsonb), mas NULL = sem endereco
-- (`Option<Endereco>` no dominio).
-- Sensiveis (LGPD, so com rh.dados_sensiveis): cpf, rg, salario, banco, agencia, conta, pix.
ALTER TABLE colaborador
    ADD COLUMN nascimento date,
    ADD COLUMN email text,
    ADD COLUMN telefone text,
    ADD COLUMN endereco jsonb CHECK (jsonb_typeof(endereco) = 'object'),
    ADD COLUMN cargo text,
    ADD COLUMN setor text,
    ADD COLUMN filial_id uuid,
    ADD COLUMN tipo_contrato text CHECK (tipo_contrato IN ('clt', 'pj', 'estagio', 'temporario')),
    ADD COLUMN admissao date,
    ADD COLUMN desligamento date,
    -- `ferias` nao e gravada: e derivada na leitura.
    ADD COLUMN situacao text NOT NULL DEFAULT 'ativo'
        CHECK (situacao IN ('ativo', 'afastado', 'desligado')),
    ADD COLUMN rg text,
    ADD COLUMN salario numeric(12, 2) CHECK (salario > 0),
    ADD COLUMN banco text,
    ADD COLUMN agencia text,
    ADD COLUMN conta text,
    ADD COLUMN pix text,
    ADD CONSTRAINT colaborador_desligamento
        CHECK ((situacao = 'desligado') = (desligamento IS NOT NULL)),
    ADD CONSTRAINT colaborador_desligamento_apos_admissao
        CHECK (desligamento IS NULL OR admissao IS NULL OR desligamento >= admissao),
    ADD FOREIGN KEY (empresa_id, filial_id) REFERENCES filial (empresa_id, id);
CREATE INDEX colaborador_filial_idx ON colaborador (filial_id);

-- Necessaria para combinar `=` (uuid) e `&&` (daterange) no EXCLUDE. Extensao confiavel
-- (PG13+): o dono do banco instala sem superusuario.
CREATE EXTENSION IF NOT EXISTS btree_gist;

-- Ferias sao so registro: inserir e cancelar com motivo. Periodos nao cancelados do
-- mesmo colaborador nao se sobrepoem (intervalo fechado).
CREATE TABLE ferias (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    colaborador_id uuid NOT NULL,
    tipo text NOT NULL CHECK (tipo IN ('integral', 'fracionada', 'coletiva', 'abono_pecuniario')),
    inicio date NOT NULL,
    fim date NOT NULL,
    dias int GENERATED ALWAYS AS (fim - inicio + 1) STORED,
    observacao text,
    registrado_por uuid NOT NULL,
    criado_em timestamptz NOT NULL DEFAULT now(),
    cancelada_em timestamptz,
    cancelada_por uuid,
    motivo_cancelamento text,
    UNIQUE (empresa_id, id),
    CHECK (fim >= inicio),
    CHECK ((cancelada_em IS NULL) = (motivo_cancelamento IS NULL)),
    CHECK ((cancelada_em IS NULL) = (cancelada_por IS NULL)),
    FOREIGN KEY (empresa_id, colaborador_id) REFERENCES colaborador (empresa_id, id),
    FOREIGN KEY (empresa_id, registrado_por) REFERENCES usuario (empresa_id, id),
    FOREIGN KEY (empresa_id, cancelada_por) REFERENCES usuario (empresa_id, id),
    CONSTRAINT ferias_sem_sobreposicao EXCLUDE USING gist
        (colaborador_id WITH =, daterange(inicio, fim, '[]') WITH &&)
        WHERE (cancelada_em IS NULL)
);

ALTER TABLE ferias ENABLE ROW LEVEL SECURITY;
CREATE POLICY isolamento ON ferias TO estoque_app
    USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id());

GRANT SELECT, INSERT, UPDATE (cancelada_em, cancelada_por, motivo_cancelamento)
    ON ferias TO estoque_app;

-- Cancelamento e definitivo.
CREATE FUNCTION ferias_cancelamento_definitivo() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'cancelamento de ferias nao pode ser desfeito'
        USING ERRCODE = '23514', CONSTRAINT = 'ferias_cancelamento_definitivo';
END $$;

CREATE TRIGGER ferias_cancelamento_definitivo BEFORE UPDATE ON ferias
    FOR EACH ROW WHEN (OLD.cancelada_em IS NOT NULL)
    EXECUTE FUNCTION ferias_cancelamento_definitivo();

-- Documento de colaborador: sem filial (o CHECK nota <=> filial_id ja garante).
ALTER TABLE documento
    DROP CONSTRAINT documento_entidade_check,
    ADD CONSTRAINT documento_entidade_check
        CHECK (entidade IN ('parceiro', 'nota', 'colaborador'));
