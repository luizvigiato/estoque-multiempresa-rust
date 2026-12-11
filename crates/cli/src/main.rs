use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use cli::{NovaEmpresa, criar_empresa};
use sqlx::postgres::PgPoolOptions;

#[derive(Parser)]
#[command(name = "estoque-cli", about = "Administracao do sistema de estoque")]
struct Cli {
    #[command(subcommand)]
    comando: Comando,
}

#[derive(Subcommand)]
enum Comando {
    /// Aplica as migrations (usa `DATABASE_URL`, papel dono do banco).
    Migrate,
    /// Cria empresa, filial matriz, perfis padrao e o administrador.
    CriarEmpresa {
        #[arg(long)]
        razao_social: String,
        #[arg(long)]
        nome_fantasia: String,
        #[arg(long)]
        cnpj: String,
        /// simples | presumido | real
        #[arg(long, default_value = "simples")]
        regime: String,
        #[arg(long)]
        admin_nome: String,
        #[arg(long)]
        admin_cpf: String,
        #[arg(long)]
        admin_email: String,
        /// Uso nao interativo. ATENCAO: passada como flag, a senha aparece em `ps` e no
        /// historico do shell; prefira o prompt ou a variavel `ESTOQUE_ADMIN_SENHA`.
        #[arg(long, env = "ESTOQUE_ADMIN_SENHA")]
        admin_senha: Option<String>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let cli = Cli::parse();
    let url = std::env::var("DATABASE_URL").context("DATABASE_URL ausente")?;
    let pool = PgPoolOptions::new().connect(&url).await?;
    match cli.comando {
        Comando::Migrate => {
            sqlx::migrate!("../api/migrations").run(&pool).await?;
            println!("migrations aplicadas");
        }
        Comando::CriarEmpresa {
            razao_social,
            nome_fantasia,
            cnpj,
            regime,
            admin_nome,
            admin_cpf,
            admin_email,
            admin_senha,
        } => {
            let admin_senha = if let Some(s) = admin_senha {
                s
            } else {
                let s = rpassword::prompt_password("Senha do administrador (min. 10): ")?;
                if s != rpassword::prompt_password("Confirme a senha: ")? {
                    bail!("as senhas nao conferem");
                }
                s
            };
            let id = criar_empresa(
                &pool,
                NovaEmpresa {
                    razao_social,
                    nome_fantasia,
                    cnpj,
                    regime,
                    admin_nome,
                    admin_cpf,
                    admin_email,
                    admin_senha,
                },
            )
            .await?;
            println!("empresa criada: {id}");
        }
    }
    Ok(())
}
