-- Desafios do 2FA nao se acumulam: emitir um novo apaga os anteriores do mesmo usuario
-- (vencidos, usados ou ainda vivos), entao fica no maximo um por usuario.
GRANT DELETE ON desafio_2fa TO estoque_app;
CREATE INDEX desafio_2fa_usuario ON desafio_2fa (usuario_id);
