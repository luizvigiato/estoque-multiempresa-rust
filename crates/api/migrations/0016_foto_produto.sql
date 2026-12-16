-- Foto do produto: documento com entidade 'produto', tipo 'foto', PNG ou JPEG ate 2 MB,
-- sem validade e no maximo uma ativa por produto (enviar outra remove a anterior).
ALTER TABLE documento
    DROP CONSTRAINT documento_entidade_check,
    ADD CONSTRAINT documento_entidade_check
        CHECK (entidade IN ('parceiro', 'nota', 'colaborador', 'produto')),
    ADD CONSTRAINT documento_foto_produto
        CHECK (entidade <> 'produto' OR (tipo = 'foto'
            AND content_type IN ('image/png', 'image/jpeg')
            AND tamanho <= 2097152 AND validade IS NULL));

CREATE UNIQUE INDEX documento_foto_ativa ON documento (entidade_id)
    WHERE entidade = 'produto' AND removido_em IS NULL;
