CREATE ROLE estoque_app NOLOGIN;
CREATE ROLE estoque_api LOGIN PASSWORD 'dev_api' IN ROLE estoque_app;
CREATE DATABASE estoque;
