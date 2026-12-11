-- Papeis (spec §6): estoque_owner e dono do banco e roda migrations/CLI;
-- estoque_api (membro de estoque_app) e o unico papel usado pela API.
CREATE ROLE estoque_app NOLOGIN;
CREATE ROLE estoque_api LOGIN PASSWORD 'dev_api' IN ROLE estoque_app;
CREATE ROLE estoque_owner LOGIN PASSWORD 'dev_owner';
CREATE DATABASE estoque OWNER estoque_owner;
