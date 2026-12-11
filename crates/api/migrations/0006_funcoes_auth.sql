-- Funcoes de autenticacao: rodam antes de existir contexto de empresa, por isso
-- SECURITY DEFINER (dono ignora RLS). Tabelas qualificadas com `public.` para
-- que tabelas temporarias nao possam sombrea-las.

CREATE FUNCTION auth_buscar_usuario(p_email text)
RETURNS TABLE (id uuid, empresa_id uuid, senha_hash text, ativo bool,
               tentativas_falhas int, bloqueado_ate timestamptz)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public AS $$
    SELECT u.id, u.empresa_id, u.senha_hash, u.ativo, u.tentativas_falhas, u.bloqueado_ate
    FROM public.usuario u
    WHERE lower(u.email) = lower(p_email)
$$;

CREATE FUNCTION auth_buscar_sessao(p_token_hash bytea)
RETURNS TABLE (sessao_id uuid, usuario_id uuid, empresa_id uuid)
LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = public AS $$
    UPDATE public.sessao s SET ultimo_uso = now()
    FROM public.usuario u
    WHERE s.token_hash = p_token_hash
      AND NOT s.revogada
      AND s.expira_em > now()
      AND s.ultimo_uso > now() - interval '8 hours'
      AND u.empresa_id = s.empresa_id AND u.id = s.usuario_id AND u.ativo
    RETURNING s.id, s.usuario_id, s.empresa_id
$$;

REVOKE ALL ON FUNCTION auth_buscar_usuario(text), auth_buscar_sessao(bytea) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION auth_buscar_usuario(text), auth_buscar_sessao(bytea) TO estoque_app;
