-- Login por empresa: o e-mail passa a ser unico dentro da empresa (o mesmo e-mail pode
-- existir em duas empresas) e a busca de credenciais exige o CNPJ da empresa.
DROP INDEX usuario_email_unico;
CREATE UNIQUE INDEX usuario_empresa_email_unico ON usuario (empresa_id, lower(email));

DROP FUNCTION auth_buscar_usuario(text);

-- SECURITY DEFINER como em 0006 (roda antes de existir contexto de empresa). O CNPJ e
-- comparado pelos digitos: a mascara (. / - e espacos) sai; qualquer outro caractere
-- faz a busca nao achar nada. `bpchar` sem tamanho nao trunca (char(14) truncaria).
CREATE FUNCTION auth_buscar_usuario(p_cnpj text, p_email text)
RETURNS TABLE (id uuid, empresa_id uuid, senha_hash text, ativo bool,
               tentativas_falhas int, bloqueado_ate timestamptz)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public AS $$
    SELECT u.id, u.empresa_id, u.senha_hash, u.ativo, u.tentativas_falhas, u.bloqueado_ate
    FROM public.usuario u
    JOIN public.empresa e ON e.id = u.empresa_id
    WHERE e.cnpj = regexp_replace(p_cnpj, '[./[:space:]-]', '', 'g')::bpchar
      AND lower(u.email) = lower(p_email)
$$;

REVOKE ALL ON FUNCTION auth_buscar_usuario(text, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION auth_buscar_usuario(text, text) TO estoque_app;
