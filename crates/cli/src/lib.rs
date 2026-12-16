//! Logica do CLI administrativo (testavel sem terminal).
pub mod ancora;
pub mod demo;

use anyhow::{Context, bail};
use api::{
    auditoria::{self, Evento},
    auth::senha::gerar_hash,
    db::tenant::Contexto,
};
use chrono::{DateTime, Utc};
use dominio::{
    documentos::{Cnpj, Cpf},
    permissoes::perfis_padrao,
};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

pub struct NovaEmpresa {
    pub razao_social: String,
    pub nome_fantasia: String,
    pub cnpj: String,
    pub regime: String,
    pub admin_nome: String,
    pub admin_cpf: String,
    pub admin_email: String,
    pub admin_senha: String,
}

/// Apara os textos e valida tudo o que nao depende do banco.
fn validar(d: &mut NovaEmpresa) -> anyhow::Result<(Cnpj, Cpf)> {
    let cnpj = Cnpj::parse(&d.cnpj).context("CNPJ invalido")?;
    let cpf = Cpf::parse(&d.admin_cpf).context("CPF invalido")?;
    if d.admin_senha.chars().count() < 10 {
        bail!("a senha deve ter ao menos 10 caracteres");
    }
    for t in [
        &mut d.razao_social,
        &mut d.nome_fantasia,
        &mut d.admin_nome,
        &mut d.admin_email,
    ] {
        *t = t.trim().to_string();
    }
    if !d.admin_email.contains('@') {
        bail!("e-mail do administrador invalido");
    }
    if d.razao_social.is_empty() || d.nome_fantasia.is_empty() || d.admin_nome.is_empty() {
        bail!("razao social, nome fantasia e nome do administrador sao obrigatorios");
    }
    Ok((cnpj, cpf))
}

/// Cria empresa, filial matriz, perfis padrao e o administrador numa unica transacao.
/// Conecta como dono do banco (RLS nao se aplica); e uma ferramenta de administracao.
pub async fn criar_empresa(pool: &PgPool, mut d: NovaEmpresa) -> anyhow::Result<Uuid> {
    let (cnpj, cpf) = validar(&mut d)?;
    let hash = gerar_hash(&d.admin_senha);
    let mut tx = pool.begin().await?;
    let empresa = inserir_empresa(&mut tx, &d, &cnpj, &cpf, &hash, Utc::now()).await?;
    tx.commit().await?;
    Ok(empresa)
}

/// Corpo de `criar_empresa` numa transacao aberta, com o instante `em` (empresa e auditoria).
pub(crate) async fn inserir_empresa(
    tx: &mut PgConnection,
    d: &NovaEmpresa,
    cnpj: &Cnpj,
    cpf: &Cpf,
    senha_hash: &str,
    em: DateTime<Utc>,
) -> anyhow::Result<Uuid> {
    let empresa: Uuid = sqlx::query_scalar(
        "INSERT INTO empresa (razao_social, nome_fantasia, cnpj, regime_tributario, criado_em) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(&d.razao_social)
    .bind(&d.nome_fantasia)
    .bind(cnpj.digitos())
    .bind(&d.regime)
    .bind(em)
    .fetch_one(&mut *tx)
    .await
    .context("falha ao criar a empresa (CNPJ ja cadastrado ou regime invalido?)")?;
    sqlx::query(
        "INSERT INTO filial (empresa_id, nome, cnpj, matriz) VALUES ($1, 'Matriz', $2, true)",
    )
    .bind(empresa)
    .bind(cnpj.digitos())
    .execute(&mut *tx)
    .await?;
    let mut admin_perfil = None;
    for (nome, permissoes) in perfis_padrao() {
        let perfil: Uuid = sqlx::query_scalar(
            "INSERT INTO perfil (empresa_id, nome) VALUES ($1, $2) RETURNING id",
        )
        .bind(empresa)
        .bind(nome)
        .fetch_one(&mut *tx)
        .await?;
        for p in permissoes {
            sqlx::query(
                "INSERT INTO perfil_permissao (perfil_id, empresa_id, permissao) VALUES ($1, $2, $3)",
            )
            .bind(perfil)
            .bind(empresa)
            .bind(p.as_str())
            .execute(&mut *tx)
            .await?;
        }
        if nome == "Administrador" {
            admin_perfil = Some(perfil);
        }
    }
    let colaborador: Uuid = sqlx::query_scalar(
        "INSERT INTO colaborador (empresa_id, nome, cpf) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(empresa)
    .bind(&d.admin_nome)
    .bind(cpf.digitos())
    .fetch_one(&mut *tx)
    .await?;
    let usuario: Uuid = sqlx::query_scalar(
        "INSERT INTO usuario (empresa_id, colaborador_id, email, senha_hash) \
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(empresa)
    .bind(colaborador)
    .bind(&d.admin_email)
    .bind(senha_hash)
    .fetch_one(&mut *tx)
    .await
    .context("falha ao criar o usuario administrador")?;
    sqlx::query("INSERT INTO atribuicao (empresa_id, usuario_id, filial_id, perfil_id) VALUES ($1, $2, NULL, $3)")
        .bind(empresa)
        .bind(usuario)
        .bind(admin_perfil.context("perfil Administrador ausente")?)
        .execute(&mut *tx)
        .await?;
    auditoria::registrar_em(
        &mut *tx,
        &Contexto {
            empresa_id: empresa,
            usuario_id: None,
        },
        Evento {
            acao: "criar",
            entidade: "empresa",
            entidade_id: empresa.to_string(),
            antes: None,
            depois: Some(serde_json::json!({
                "razao_social": d.razao_social,
                "cnpj": cnpj.digitos(),
                "admin_email": d.admin_email,
            })),
            filial_id: None,
            ip: None,
        },
        em,
    )
    .await?;
    Ok(empresa)
}
