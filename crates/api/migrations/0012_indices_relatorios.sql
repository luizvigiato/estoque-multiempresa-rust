-- Relatorio de movimentacoes por filial e periodo (`GET /relatorios/movimentacoes`).
CREATE INDEX movimentacao_filial_periodo_idx ON movimentacao (filial_id, criado_em);
