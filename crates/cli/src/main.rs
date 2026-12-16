use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use cli::{NovaEmpresa, ancora, criar_empresa};
use sqlx::postgres::PgPoolOptions;
use std::path::PathBuf;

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
    /// Assina o ultimo elo da trilha de auditoria de cada empresa (HMAC-SHA256).
    ///
    /// Escreve uma linha JSON por empresa na saida padrao. Acrescente ao arquivo de
    /// ancoras e guarde-o FORA do servidor (e-mail, outro storage):
    ///
    /// `estoque-cli ancorar >> ancoras.jsonl`
    ///
    /// A chave vem de `AUDITORIA_CHAVE_ANCORA` (32+ bytes em hex, `openssl rand -hex 32`),
    /// guardada longe do banco. Recusa ancorar se a cadeia de alguma empresa ja estiver quebrada.
    Ancorar,
    /// Confere um arquivo de ancoras contra o banco atual.
    ///
    /// Para cada linha: o HMAC (chave `AUDITORIA_CHAVE_ANCORA`), se a linha ancorada ainda
    /// existe com o mesmo hash e se a cadeia ate ela esta integra. Sai com codigo 1 se
    /// qualquer linha falhar:
    ///
    /// `estoque-cli verificar-ancora ancoras.jsonl`
    VerificarAncora { arquivo: PathBuf },
    /// Popula um banco VAZIO com duas empresas ficticias e seis meses de movimento.
    ///
    /// Um usuario por perfil padrao em cada empresa, todos com a senha informada (sem troca
    /// obrigatoria nem 2FA). Recusa se ja existir alguma empresa. So para demonstracao:
    ///
    /// `SEED_SENHA='uma-senha-longa' estoque-cli seed-demo`
    SeedDemo {
        /// Senha de todos os usuarios (10 a 128 caracteres). ATENCAO: como flag aparece em
        /// `ps` e no historico do shell; prefira a variavel `SEED_SENHA`.
        #[arg(long, env = "SEED_SENHA", hide_env_values = true)]
        senha: String,
    },
}

fn chave_ancora() -> anyhow::Result<Vec<u8>> {
    let hex = std::env::var("AUDITORIA_CHAVE_ANCORA")
        .context("AUDITORIA_CHAVE_ANCORA ausente (32+ bytes em hex: openssl rand -hex 32)")?;
    ancora::chave_de_hex(&hex)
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
        Comando::Ancorar => {
            let chave = chave_ancora()?;
            for a in ancora::ancorar(&pool, &chave).await? {
                println!("{}", serde_json::to_string(&a)?);
            }
        }
        Comando::VerificarAncora { arquivo } => {
            let chave = chave_ancora()?;
            let texto = std::fs::read_to_string(&arquivo)
                .with_context(|| format!("nao foi possivel ler {}", arquivo.display()))?;
            let mut falhou = false;
            for (rotulo, r) in ancora::verificar_ancoras(&pool, &chave, &texto).await? {
                match r {
                    Ok(()) => println!("OK     {rotulo}"),
                    Err(e) => {
                        falhou = true;
                        println!("FALHA  {rotulo}: {e}");
                    }
                }
            }
            if falhou {
                bail!("a ancora nao confere com a trilha de auditoria");
            }
        }
        Comando::SeedDemo { senha } => {
            let inicio = std::time::Instant::now();
            let usuarios = cli::demo::seed_demo(&pool, &senha).await?;
            println!(
                "dados de demonstracao criados em {:.1} s; usuarios (senha: a informada):",
                inicio.elapsed().as_secs_f64()
            );
            println!("{:<20} {:<26} {:<14} E-mail", "CNPJ", "Empresa", "Perfil");
            for u in usuarios {
                println!(
                    "{:<20} {:<26} {:<14} {}",
                    u.cnpj, u.empresa, u.perfil, u.email
                );
            }
        }
    }
    Ok(())
}
