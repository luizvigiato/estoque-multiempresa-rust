-- Estoque como livro-razao: `movimentacao` e so-insercao; `saldo` e `saldo_lote`
-- sao escritos apenas pelo trigger `aplicar_movimentacao` (dono do schema).

CREATE TABLE lote (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    produto_id uuid NOT NULL,
    codigo text NOT NULL,
    validade date,
    UNIQUE (empresa_id, produto_id, codigo),
    UNIQUE (empresa_id, id),
    -- Alvo das FKs (empresa_id, produto_id, lote_id): lote sempre do mesmo produto.
    UNIQUE (empresa_id, produto_id, id),
    FOREIGN KEY (empresa_id, produto_id) REFERENCES produto (empresa_id, id)
);

CREATE TABLE serie (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    produto_id uuid NOT NULL,
    numero text NOT NULL,
    filial_id uuid,
    situacao text NOT NULL CHECK (situacao IN ('em_estoque', 'em_transito', 'baixada')),
    UNIQUE (empresa_id, produto_id, numero),
    UNIQUE (empresa_id, id),
    UNIQUE (empresa_id, produto_id, id),
    CHECK (situacao <> 'em_estoque' OR filial_id IS NOT NULL),
    FOREIGN KEY (empresa_id, produto_id) REFERENCES produto (empresa_id, id),
    FOREIGN KEY (empresa_id, filial_id) REFERENCES filial (empresa_id, id)
);

CREATE TABLE nota (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    filial_id uuid NOT NULL,
    tipo text NOT NULL CHECK (tipo IN ('entrada', 'saida')),
    numero text NOT NULL,
    serie text NOT NULL,
    chave char(44) CHECK (chave ~ '^[0-9]{44}$'),
    emissao date NOT NULL,
    parceiro_id uuid NOT NULL,
    observacao text,
    total numeric(18, 2) NOT NULL CHECK (total >= 0),
    estornada boolean NOT NULL DEFAULT false,
    criado_por uuid NOT NULL,
    criado_em timestamptz NOT NULL DEFAULT now(),
    UNIQUE (empresa_id, parceiro_id, tipo, serie, numero),
    UNIQUE (empresa_id, chave),
    UNIQUE (empresa_id, id),
    FOREIGN KEY (empresa_id, filial_id) REFERENCES filial (empresa_id, id),
    FOREIGN KEY (empresa_id, parceiro_id) REFERENCES parceiro (empresa_id, id),
    FOREIGN KEY (empresa_id, criado_por) REFERENCES usuario (empresa_id, id)
);

CREATE TABLE nota_item (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    nota_id uuid NOT NULL,
    produto_id uuid NOT NULL,
    lote_id uuid,
    quantidade numeric(18, 4) NOT NULL CHECK (quantidade > 0),
    valor_unitario numeric(18, 6) NOT NULL CHECK (valor_unitario >= 0),
    UNIQUE (empresa_id, id),
    FOREIGN KEY (empresa_id, nota_id) REFERENCES nota (empresa_id, id),
    FOREIGN KEY (empresa_id, produto_id) REFERENCES produto (empresa_id, id),
    FOREIGN KEY (empresa_id, produto_id, lote_id) REFERENCES lote (empresa_id, produto_id, id)
);

CREATE TABLE transferencia (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    origem_id uuid NOT NULL,
    destino_id uuid NOT NULL CHECK (destino_id <> origem_id),
    situacao text NOT NULL DEFAULT 'pendente'
        CHECK (situacao IN ('pendente', 'recebida', 'cancelada')),
    observacao text,
    justificativa_perda text,
    criado_por uuid NOT NULL,
    criado_em timestamptz NOT NULL DEFAULT now(),
    recebido_por uuid,
    recebido_em timestamptz,
    UNIQUE (empresa_id, id),
    FOREIGN KEY (empresa_id, origem_id) REFERENCES filial (empresa_id, id),
    FOREIGN KEY (empresa_id, destino_id) REFERENCES filial (empresa_id, id),
    FOREIGN KEY (empresa_id, criado_por) REFERENCES usuario (empresa_id, id),
    FOREIGN KEY (empresa_id, recebido_por) REFERENCES usuario (empresa_id, id)
);

CREATE TABLE transferencia_item (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    transferencia_id uuid NOT NULL,
    produto_id uuid NOT NULL,
    lote_id uuid,
    quantidade numeric(18, 4) NOT NULL CHECK (quantidade > 0),
    quantidade_recebida numeric(18, 4)
        CHECK (quantidade_recebida >= 0 AND quantidade_recebida <= quantidade),
    custo_unitario numeric(18, 6) NOT NULL CHECK (custo_unitario >= 0),
    UNIQUE (empresa_id, id),
    FOREIGN KEY (empresa_id, transferencia_id) REFERENCES transferencia (empresa_id, id),
    FOREIGN KEY (empresa_id, produto_id) REFERENCES produto (empresa_id, id),
    FOREIGN KEY (empresa_id, produto_id, lote_id) REFERENCES lote (empresa_id, produto_id, id)
);

-- custo_unitario e valor podem vir nulos no INSERT; o trigger sempre os preenche.
CREATE TABLE movimentacao (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    filial_id uuid NOT NULL,
    produto_id uuid NOT NULL,
    lote_id uuid,
    tipo text NOT NULL CHECK (tipo IN ('entrada', 'saida', 'ajuste', 'transferencia_saida',
                                       'transferencia_entrada', 'perda_transito', 'estorno')),
    quantidade numeric(18, 4) NOT NULL CHECK (quantidade <> 0),
    custo_unitario numeric(18, 6) NOT NULL CHECK (custo_unitario >= 0),
    valor numeric(18, 2) NOT NULL,
    nota_id uuid,
    transferencia_id uuid,
    estorna_id uuid,
    justificativa text,
    usuario_id uuid NOT NULL,
    criado_em timestamptz NOT NULL DEFAULT now(),
    UNIQUE (empresa_id, id),
    UNIQUE (empresa_id, produto_id, id),
    CONSTRAINT movimentacao_sinal_do_tipo CHECK (CASE
        WHEN tipo IN ('entrada', 'transferencia_entrada') THEN quantidade > 0
        WHEN tipo IN ('saida', 'transferencia_saida', 'perda_transito') THEN quantidade < 0
        ELSE true END),
    CONSTRAINT movimentacao_estorno CHECK ((tipo = 'estorno') = (estorna_id IS NOT NULL)),
    FOREIGN KEY (empresa_id, filial_id) REFERENCES filial (empresa_id, id),
    FOREIGN KEY (empresa_id, produto_id) REFERENCES produto (empresa_id, id),
    FOREIGN KEY (empresa_id, produto_id, lote_id) REFERENCES lote (empresa_id, produto_id, id),
    FOREIGN KEY (empresa_id, nota_id) REFERENCES nota (empresa_id, id),
    FOREIGN KEY (empresa_id, transferencia_id) REFERENCES transferencia (empresa_id, id),
    FOREIGN KEY (empresa_id, estorna_id) REFERENCES movimentacao (empresa_id, id),
    FOREIGN KEY (empresa_id, usuario_id) REFERENCES usuario (empresa_id, id)
);
-- Uma movimentacao so pode ser estornada uma vez.
CREATE UNIQUE INDEX movimentacao_estorno_unico ON movimentacao (estorna_id);
CREATE INDEX movimentacao_kardex_idx ON movimentacao (produto_id, filial_id, id);
CREATE INDEX movimentacao_linha_do_tempo_idx ON movimentacao (produto_id, criado_em);
CREATE INDEX movimentacao_nota_idx ON movimentacao (nota_id) WHERE nota_id IS NOT NULL;
CREATE INDEX movimentacao_transferencia_idx ON movimentacao (transferencia_id)
    WHERE transferencia_id IS NOT NULL;
CREATE INDEX nota_item_nota_idx ON nota_item (nota_id);
-- nota_item.id e o id da movimentacao que realizou o item (gravada antes do item).
ALTER TABLE nota_item ADD FOREIGN KEY (empresa_id, id) REFERENCES movimentacao (empresa_id, id);
CREATE INDEX transferencia_item_transferencia_idx ON transferencia_item (transferencia_id);

-- produto_id nas FKs: a serie e do mesmo produto da movimentacao.
CREATE TABLE movimentacao_serie (
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    produto_id uuid NOT NULL,
    movimentacao_id uuid NOT NULL,
    serie_id uuid NOT NULL,
    PRIMARY KEY (movimentacao_id, serie_id),
    FOREIGN KEY (empresa_id, produto_id, movimentacao_id)
        REFERENCES movimentacao (empresa_id, produto_id, id),
    FOREIGN KEY (empresa_id, produto_id, serie_id) REFERENCES serie (empresa_id, produto_id, id)
);

CREATE TABLE saldo (
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    filial_id uuid NOT NULL,
    produto_id uuid NOT NULL,
    quantidade numeric(18, 4) NOT NULL,
    custo_medio numeric(18, 6) NOT NULL,
    PRIMARY KEY (filial_id, produto_id),
    CONSTRAINT saldo_nao_negativo CHECK (quantidade >= 0),
    FOREIGN KEY (empresa_id, filial_id) REFERENCES filial (empresa_id, id),
    FOREIGN KEY (empresa_id, produto_id) REFERENCES produto (empresa_id, id)
);

CREATE TABLE saldo_lote (
    empresa_id uuid NOT NULL REFERENCES empresa (id),
    filial_id uuid NOT NULL,
    lote_id uuid NOT NULL,
    quantidade numeric(18, 4) NOT NULL,
    PRIMARY KEY (filial_id, lote_id),
    CONSTRAINT saldo_lote_nao_negativo CHECK (quantidade >= 0),
    FOREIGN KEY (empresa_id, filial_id) REFERENCES filial (empresa_id, id),
    FOREIGN KEY (empresa_id, lote_id) REFERENCES lote (empresa_id, id)
);

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['lote', 'serie', 'nota', 'nota_item', 'transferencia',
                             'transferencia_item', 'movimentacao', 'movimentacao_serie',
                             'saldo', 'saldo_lote'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('CREATE POLICY isolamento ON %I TO estoque_app
            USING (empresa_id = app_empresa_id()) WITH CHECK (empresa_id = app_empresa_id())', t);
    END LOOP;
END $$;

GRANT SELECT, INSERT ON lote, nota_item, movimentacao, movimentacao_serie TO estoque_app;
GRANT SELECT, INSERT, UPDATE (filial_id, situacao) ON serie TO estoque_app;
-- Nota e imutavel: so o estorno marca a flag.
GRANT SELECT, INSERT, UPDATE (estornada) ON nota TO estoque_app;
GRANT SELECT, INSERT, UPDATE (situacao, justificativa_perda, recebido_por, recebido_em)
    ON transferencia TO estoque_app;
GRANT SELECT, INSERT, UPDATE (quantidade_recebida) ON transferencia_item TO estoque_app;
GRANT SELECT ON saldo, saldo_lote TO estoque_app;

-- Aplica a movimentacao ao saldo. SECURITY DEFINER: o dono escreve em saldo/saldo_lote
-- (estoque_app so le) e ignora RLS, por isso a empresa e conferida contra o contexto.
-- Tabelas e funcoes qualificadas com `public.` (tabela temporaria nao as sombreia).
CREATE FUNCTION aplicar_movimentacao() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public AS $$
DECLARE
    v_quantidade numeric;
    v_custo_medio numeric;
    v_rastreio text;
    v_original public.movimentacao;
BEGIN
    IF NEW.empresa_id IS DISTINCT FROM public.app_empresa_id() THEN
        RAISE EXCEPTION 'movimentacao fora da empresa do contexto' USING ERRCODE = '42501';
    END IF;
    IF NEW.usuario_id IS NULL THEN
        NEW.usuario_id := public.app_usuario_id();
    ELSIF NEW.usuario_id IS DISTINCT FROM public.app_usuario_id() THEN
        RAISE EXCEPTION 'usuario da movimentacao difere do contexto' USING ERRCODE = '42501';
    END IF;

    -- Conferido antes de travar qualquer saldo (as FKs so checam ao fim do comando).
    SELECT p.rastreio INTO v_rastreio FROM public.produto p
     WHERE p.empresa_id = NEW.empresa_id AND p.id = NEW.produto_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'produto inexistente na empresa' USING ERRCODE = '23503';
    END IF;
    IF (v_rastreio = 'lote') <> (NEW.lote_id IS NOT NULL) THEN
        RAISE EXCEPTION 'lote_id incompativel com o rastreio do produto'
            USING ERRCODE = '23514', CONSTRAINT = 'movimentacao_lote_rastreio';
    END IF;
    IF NEW.lote_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.lote l
         WHERE l.empresa_id = NEW.empresa_id AND l.produto_id = NEW.produto_id
           AND l.id = NEW.lote_id) THEN
        RAISE EXCEPTION 'lote inexistente para o produto' USING ERRCODE = '23503';
    END IF;

    -- Estorno: espelho exato de uma movimentacao original (que nao e estorno).
    IF NEW.estorna_id IS NOT NULL THEN
        SELECT * INTO v_original FROM public.movimentacao m
         WHERE m.empresa_id = NEW.empresa_id AND m.id = NEW.estorna_id;
        IF NOT FOUND OR v_original.tipo = 'estorno'
           OR v_original.filial_id <> NEW.filial_id
           OR v_original.produto_id <> NEW.produto_id
           OR v_original.lote_id IS DISTINCT FROM NEW.lote_id
           OR v_original.quantidade <> -NEW.quantidade THEN
            RAISE EXCEPTION 'estorno nao corresponde a movimentacao original'
                USING ERRCODE = '23514', CONSTRAINT = 'estorno_invalido';
        END IF;
    END IF;

    INSERT INTO public.saldo (empresa_id, filial_id, produto_id, quantidade, custo_medio)
    VALUES (NEW.empresa_id, NEW.filial_id, NEW.produto_id, 0, 0)
    ON CONFLICT (filial_id, produto_id) DO NOTHING;
    -- A trava serializa movimentacoes concorrentes do mesmo produto/filial. A linha
    -- existe e e da empresa: o produto foi conferido e a FK de saldo amarra a filial.
    SELECT s.quantidade, s.custo_medio INTO v_quantidade, v_custo_medio
      FROM public.saldo s
     WHERE s.filial_id = NEW.filial_id AND s.produto_id = NEW.produto_id
       FOR UPDATE;

    -- O custo nao vem da API: saida sai pelo custo medio vigente; estorno, pelo
    -- custo da original; entrada sem custo, pelo custo medio. Perda em transito
    -- informada sai pelo custo da origem (o mesmo com que a mercadoria entrou).
    IF NEW.estorna_id IS NOT NULL THEN
        NEW.custo_unitario := coalesce(NEW.custo_unitario, v_original.custo_unitario);
    ELSIF (NEW.quantidade < 0 AND NEW.tipo <> 'perda_transito') OR NEW.custo_unitario IS NULL THEN
        NEW.custo_unitario := v_custo_medio;
    END IF;
    IF NEW.quantidade > 0 THEN
        v_custo_medio := round((v_quantidade * v_custo_medio + NEW.quantidade * NEW.custo_unitario)
                               / (v_quantidade + NEW.quantidade), 6);
    ELSIF NEW.estorna_id IS NOT NULL OR NEW.tipo = 'perda_transito' THEN
        -- Estorno de entrada (e perda em transito) desfaz a contribuicao ao custo medio.
        v_custo_medio := CASE WHEN v_quantidade + NEW.quantidade = 0 THEN v_custo_medio
            ELSE greatest(round((v_quantidade * v_custo_medio + NEW.quantidade * NEW.custo_unitario)
                                / (v_quantidade + NEW.quantidade), 6), 0) END;
    END IF;
    NEW.valor := round(abs(NEW.quantidade) * NEW.custo_unitario, 2);

    -- saldo_nao_negativo barra a saida sem saldo.
    UPDATE public.saldo
       SET quantidade = quantidade + NEW.quantidade, custo_medio = v_custo_medio
     WHERE filial_id = NEW.filial_id AND produto_id = NEW.produto_id;

    IF NEW.lote_id IS NOT NULL THEN
        INSERT INTO public.saldo_lote (empresa_id, filial_id, lote_id, quantidade)
        VALUES (NEW.empresa_id, NEW.filial_id, NEW.lote_id, 0)
        ON CONFLICT (filial_id, lote_id) DO NOTHING;
        UPDATE public.saldo_lote SET quantidade = quantidade + NEW.quantidade
         WHERE filial_id = NEW.filial_id AND lote_id = NEW.lote_id;
    END IF;
    RETURN NEW;
END $$;

REVOKE EXECUTE ON FUNCTION aplicar_movimentacao() FROM PUBLIC;

CREATE TRIGGER aplicar_movimentacao BEFORE INSERT ON movimentacao
    FOR EACH ROW EXECUTE FUNCTION aplicar_movimentacao();

-- Estorno de nota e definitivo.
CREATE FUNCTION nota_estorno_irreversivel() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'estorno de nota nao pode ser desfeito'
        USING ERRCODE = '23514', CONSTRAINT = 'nota_estorno_irreversivel';
END $$;

CREATE TRIGGER nota_estorno_irreversivel BEFORE UPDATE OF estornada ON nota
    FOR EACH ROW WHEN (OLD.estornada AND NOT NEW.estornada)
    EXECUTE FUNCTION nota_estorno_irreversivel();
