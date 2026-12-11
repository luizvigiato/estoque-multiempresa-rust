DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'estoque_app') THEN
        CREATE ROLE estoque_app NOLOGIN;
    END IF;
END $$;

GRANT USAGE ON SCHEMA public TO estoque_app;

CREATE FUNCTION app_empresa_id() RETURNS uuid LANGUAGE sql STABLE AS
$$ SELECT NULLIF(current_setting('app.empresa_id', true), '')::uuid $$;

CREATE FUNCTION app_usuario_id() RETURNS uuid LANGUAGE sql STABLE AS
$$ SELECT NULLIF(current_setting('app.usuario_id', true), '')::uuid $$;

GRANT EXECUTE ON FUNCTION app_empresa_id(), app_usuario_id() TO estoque_app;
