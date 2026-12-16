//! `estoque-cli seed-demo`: duas empresas ficticias com seis meses de movimento, para as
//! capturas do README e para quem quiser experimentar o sistema.
//!
//! Grava pelas mesmas regras da API: o estoque so muda pelo trigger `aplicar_movimentacao`
//! (via `api::estoque::movimentar` e as funcoes de series), as notas e transferencias saem
//! auditadas com os mesmos carregadores das rotas, CPF/CNPJ/EAN passam pelos validadores do
//! dominio, notas de conferencia e avaliacao pelas formulas do dominio, transicoes de
//! fornecedor por `transicao` e colaboradores/ferias pelos `validar` do dominio. Toda escrita
//! tem a sua linha de auditoria na mesma transacao, e tudo roda numa transacao so: se algo
//! falhar, nada fica gravado.
//!
//! Datas retroativas: cada operacao recebe um instante (dia util, horario comercial de Sao
//! Paulo) e as operacoes rodam em ordem cronologica, entao a ordem da cadeia de auditoria
//! (`id`) e tambem a do tempo. A auditoria grava o instante no proprio hash
//! (`api::auditoria::registrar_em`), sem reescrever a cadeia depois; as colunas `criado_em`
//! recebem o instante no INSERT ou, na movimentacao (gravada por `movimentar`, que usa o
//! default `now()`), num UPDATE logo em seguida, antes do commit.
//!
//! Deterministico: gerador com semente fixa, entao duas execucoes no mesmo dia geram os
//! mesmos dados (as datas sao relativas a hoje).
#![allow(
    clippy::many_single_char_names,
    reason = "c (conexao), d (empresa em semeadura) e f/p (filial/produto) em todo o modulo"
)]
use std::collections::HashMap;

use anyhow::{Context, anyhow, bail};
use api::{
    auditoria::{Evento, registrar_em},
    auth::senha::gerar_hash,
    db::tenant::Contexto,
    erro::ErroApi,
    estoque::{Movimento, movimentar, resolver_series_entrada, resolver_series_saida},
    rotas::{notas, transferencias},
};
use chrono::{DateTime, Datelike, Days, FixedOffset, Months, NaiveDate, TimeZone, Utc, Weekday};
use dominio::{
    auth::senha_valida,
    documentos::{Cnpj, Cpf, validar_ean13},
    estoque::TipoMovimentacao,
    fornecedores::{
        AvaliacaoEntrada, SituacaoFornecedor, nota_avaliacao, nota_conferencia, transicao,
    },
    rh::{ColaboradorEntrada, FeriasEntrada, TipoContrato, TipoFerias},
};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::{NovaEmpresa, inserir_empresa};

const SEMENTE: u64 = 0x5EED_DE30;

/// Usuario criado (sem senha: e a informada na execucao).
pub struct UsuarioDemo {
    pub cnpj: String,
    pub empresa: &'static str,
    pub perfil: &'static str,
    pub email: String,
}

/// Popula um banco sem empresas com as duas empresas de demonstracao.
///
/// # Errors
/// Senha fora de 10 a 128 caracteres, banco com alguma empresa ou erro de banco (nada fica
/// gravado).
pub async fn seed_demo(pool: &PgPool, senha: &str) -> anyhow::Result<Vec<UsuarioDemo>> {
    if !senha_valida(senha) {
        bail!("a senha deve ter de 10 a 128 caracteres");
    }
    // Uma senha so para todos: um hash basta (Argon2 e caro de proposito).
    let hash = gerar_hash(senha);
    let mut tx = pool.begin().await?;
    // Duas execucoes simultaneas nao passam ambas pela checagem abaixo.
    sqlx::query("LOCK TABLE empresa IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let existe: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM empresa)")
        .fetch_one(&mut *tx)
        .await?;
    if existe {
        bail!("o banco ja tem empresas: seed-demo so roda num banco vazio");
    }
    let hoje = Utc::now().with_timezone(&fuso()).date_naive();
    let mut rng = Rng(SEMENTE);
    let mut usuarios = Vec::new();
    for (i, def) in EMPRESAS.iter().enumerate() {
        usuarios.extend(semear(&mut tx, def, i, &hash, hoje, &mut rng).await?);
    }
    tx.commit().await?;
    Ok(usuarios)
}

// ---------------------------------------------------------------------------------------
// Tempo e acaso

/// `SplitMix64`: deterministico e sem dependencia nova.
struct Rng(u64);

impl Rng {
    fn proximo(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Inteiro em `[a, b]`.
    fn entre(&mut self, a: i64, b: i64) -> i64 {
        a + i64::try_from(self.proximo() % (b.abs_diff(a) + 1)).unwrap_or(0)
    }

    fn indice(&mut self, n: usize) -> usize {
        usize::try_from(self.proximo() % u64::try_from(n).unwrap_or(1)).unwrap_or(0)
    }

    fn chance(&mut self, porcento: u64) -> bool {
        self.proximo() % 100 < porcento
    }
}

/// Sao Paulo sem horario de verao desde 2019: UTC-3 fixo.
fn fuso() -> FixedOffset {
    FixedOffset::west_opt(3 * 3600).expect("fuso valido")
}

fn dias(n: i64) -> Days {
    Days::new(u64::try_from(n).unwrap_or(0))
}

/// Dias uteis (seg-sex) de `inicio` ate ontem.
fn dias_uteis(inicio: NaiveDate, hoje: NaiveDate) -> Vec<NaiveDate> {
    inicio
        .iter_days()
        .take_while(|d| *d < hoje)
        .filter(|d| !matches!(d.weekday(), Weekday::Sat | Weekday::Sun))
        .collect()
}

/// Horario das operacoes do dia, sempre crescente, de 8h ate antes das 18h.
struct Relogio {
    dia: NaiveDate,
    minuto: i64,
}

impl Relogio {
    fn comecar(&mut self, dia: NaiveDate, rng: &mut Rng) {
        self.dia = dia;
        self.minuto = 8 * 60 + rng.entre(0, 45);
    }

    /// Avanca ate `passo` minutos e devolve o instante.
    fn tique(&mut self, rng: &mut Rng, passo: i64) -> DateTime<Utc> {
        self.minuto = (self.minuto + rng.entre(1, passo)).min(17 * 60 + 59);
        let hora = self.dia.and_hms_opt(0, 0, 0).expect("meia-noite")
            + chrono::Duration::minutes(self.minuto)
            + chrono::Duration::seconds(rng.entre(0, 59));
        fuso()
            .from_local_datetime(&hora)
            .single()
            .expect("UTC-3 sem ambiguidade")
            .with_timezone(&Utc)
    }
}

// ---------------------------------------------------------------------------------------
// Documentos ficticios, completados pelos validadores do dominio

/// `base` + os dois digitos verificadores que o validador aceitar.
fn com_dv(base: &str, valido: impl Fn(&str) -> bool) -> String {
    (0..100)
        .map(|dv| format!("{base}{dv:02}"))
        .find(|d| valido(d))
        .expect("algum digito verificador e valido")
}

fn cnpj(raiz: &str, filial: u32) -> String {
    com_dv(&format!("{raiz}{filial:04}"), |d| Cnpj::parse(d).is_ok())
}

fn cpf(base: u32) -> String {
    com_dv(&format!("{base:09}"), |d| Cpf::parse(d).is_ok())
}

/// Prefixo 200: faixa GS1 de uso interno, nao e codigo de produto real.
fn ean(empresa: usize, n: usize) -> String {
    (0..10)
        .map(|dv| format!("200{empresa}{n:08}{dv}"))
        .find(|e| validar_ean13(e).is_ok())
        .expect("algum digito verificador e valido")
}

fn texto_de<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

#[expect(clippy::needless_pass_by_value, reason = "forma de `map_err`")]
fn erro_api(e: ErroApi) -> anyhow::Error {
    anyhow!("regra da API recusou um dado de demonstracao: {e:?}")
}

fn reais(centavos: i64) -> Decimal {
    Decimal::new(centavos, 2)
}

// ---------------------------------------------------------------------------------------
// Estado de uma empresa durante a semeadura

#[derive(Clone, Copy, PartialEq, Eq)]
enum Perfil {
    A,
    B,
    C,
    /// Comeca como C e e bloqueado no meio do periodo.
    Bloqueado,
    /// Cadastrado e nunca homologado.
    Homologacao,
}

struct Produto {
    id: Uuid,
    rastreio: &'static str,
    custo: i64,
    prefixo: &'static str,
}

struct Fornecedor {
    id: Uuid,
    perfil: Perfil,
    prazo: i64,
    situacao: SituacaoFornecedor,
    entregas: u32,
    produtos: Vec<usize>,
}

#[derive(Default)]
struct Saldo {
    qtd: i64,
    /// (lote, validade, quantidade).
    lotes: Vec<(Uuid, NaiveDate, i64)>,
    series: Vec<String>,
}

/// Transferencia enviada: (id, filial de destino, itens (produto, quantidade)).
type Transito = (Uuid, usize, Vec<(usize, i64)>);

struct Demo {
    empresa: Uuid,
    indice: usize,
    filiais: Vec<Uuid>,
    /// Administrador, gerente, estoquista, RH, consulta.
    usuarios: [Uuid; 5],
    /// Colaborador de cada pessoa de `EmpresaDemo::pessoas` (`None` = ainda nao admitido).
    colaboradores: Vec<Option<Uuid>>,
    produtos: Vec<Produto>,
    fornecedores: Vec<Fornecedor>,
    clientes: Vec<Uuid>,
    saldos: HashMap<(usize, usize), Saldo>,
    seq_saida: Vec<u32>,
    seq_lote: u32,
    seq_serie: u32,
    /// Transferencias enviadas e ainda nao recebidas: (id, destino, itens).
    em_transito: Vec<Transito>,
}

const ADMIN: usize = 0;
const GERENTE: usize = 1;
const ESTOQUISTA: usize = 2;
const RH: usize = 3;

impl Demo {
    fn ctx(&self, usuario: usize) -> Contexto {
        Contexto {
            empresa_id: self.empresa,
            usuario_id: Some(self.usuarios[usuario]),
        }
    }

    fn saldo(&mut self, filial: usize, produto: usize) -> &mut Saldo {
        self.saldos.entry((filial, produto)).or_default()
    }

    fn qtd(&self, filial: usize, produto: usize) -> i64 {
        self.saldos.get(&(filial, produto)).map_or(0, |s| s.qtd)
    }
}

/// O trigger de movimentacao confere a empresa e o usuario do contexto.
async fn agir(c: &mut PgConnection, ctx: &Contexto) -> anyhow::Result<()> {
    sqlx::query(
        "SELECT set_config('app.empresa_id', $1, true), set_config('app.usuario_id', $2, true)",
    )
    .bind(ctx.empresa_id.to_string())
    .bind(ctx.usuario_id.map(|u| u.to_string()).unwrap_or_default())
    .execute(&mut *c)
    .await?;
    Ok(())
}

/// Linha de auditoria de criacao (`antes` nulo).
async fn auditar_criacao(
    c: &mut PgConnection,
    ctx: &Contexto,
    em: DateTime<Utc>,
    entidade: &str,
    (id, depois): (Uuid, Value),
    filial_id: Option<Uuid>,
) -> anyhow::Result<()> {
    registrar_em(
        c,
        ctx,
        Evento {
            acao: "criar",
            entidade,
            entidade_id: id.to_string(),
            antes: None,
            depois: Some(depois),
            filial_id,
            ip: None,
        },
        em,
    )
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Roteiro de uma empresa

#[expect(clippy::too_many_lines, reason = "roteiro do periodo, dia a dia")]
async fn semear(
    c: &mut PgConnection,
    def: &'static EmpresaDemo,
    indice: usize,
    hash: &str,
    hoje: NaiveDate,
    rng: &mut Rng,
) -> anyhow::Result<Vec<UsuarioDemo>> {
    let dias = dias_uteis(hoje - Months::new(6), hoje);
    let n = dias.len();
    let mut rel = Relogio {
        dia: dias[0],
        minuto: 0,
    };
    rel.comecar(dias[0], rng);
    let mut d = fundar(c, def, indice, hash, &mut rel, rng).await?;
    rel.comecar(dias[1], rng);
    completar_colaboradores(c, &mut d, def, hoje, &mut rel, rng).await?;
    cadastros(c, &mut d, def, &mut rel, rng).await?;

    let vencendo = def
        .produtos
        .iter()
        .position(|p| p.rastreio == "lote" && def.fornecedores[p.fornecedor].perfil == Perfil::A)
        .context("empresa de demonstracao sem produto com lote de fornecedor A")?;
    for (i, &dia) in dias.iter().enumerate().skip(2) {
        rel.comecar(dia, rng);
        receber_pendentes(c, &mut d, &mut rel, rng).await?;
        if i <= 3 {
            // Carga inicial: cada fornecedor ativo entrega o seu mix (matriz no 1o dia).
            for fi in 0..d.fornecedores.len() {
                if d.fornecedores[fi].situacao != SituacaoFornecedor::Ativo {
                    continue;
                }
                let principais: Vec<usize> = (0..def.produtos.len())
                    .filter(|&p| def.produtos[p].fornecedor == fi)
                    .collect();
                for f in 0..d.filiais.len() {
                    if (i == 2) == (f == 0) && !principais.is_empty() {
                        entrada(c, &mut d, &mut rel, rng, (f, fi), &principais, None).await?;
                    }
                }
            }
            continue;
        }
        for f in 0..d.filiais.len() {
            if rng.chance(35) {
                reposicao(c, &mut d, &mut rel, rng, f).await?;
            }
            let vendas = if f == 0 {
                rng.entre(1, 3)
            } else {
                rng.entre(0, 2)
            };
            for _ in 0..vendas {
                venda(c, &mut d, &mut rel, rng, f).await?;
            }
        }
        if i % 9 == 0 {
            let destino = 1 + (i / 9) % (d.filiais.len() - 1);
            transferir(c, &mut d, &mut rel, rng, (0, destino)).await?;
        }
        if i % 13 == 0 {
            let f = (i / 13) % d.filiais.len();
            ajuste(c, &mut d, &mut rel, rng, f).await?;
        }
        if i == 40 || i == n - 30 {
            for fi in 0..d.fornecedores.len() {
                if d.fornecedores[fi].perfil != Perfil::Homologacao {
                    avaliar(c, &d, &mut rel, rng, fi).await?;
                }
            }
        }
        if i == n * 55 / 100 {
            let fi = d
                .fornecedores
                .iter()
                .position(|f| f.perfil == Perfil::Bloqueado)
                .context("sem fornecedor a bloquear")?;
            let em = rel.tique(rng, 30);
            situacao(
                c,
                &mut d,
                em,
                fi,
                SituacaoFornecedor::Bloqueado,
                Some("Atrasos recorrentes e mercadoria avariada em entregas seguidas"),
            )
            .await?;
        }
        if i == 60 {
            admitir(c, &mut d, def, hoje, &mut rel, rng).await?;
        }
        // Ferias: uma ja gozada, uma em curso hoje e uma marcada para daqui a pouco.
        if i == 15 {
            let inicio = dia + Days::new(30);
            let fim = inicio + Days::new(29);
            ferias(
                c,
                &d,
                def,
                &mut rel,
                rng,
                (5, TipoFerias::Integral, inicio, fim),
            )
            .await?;
        }
        if i == n - 25 {
            let inicio = hoje - Days::new(5);
            let fim = inicio + Days::new(14);
            ferias(
                c,
                &d,
                def,
                &mut rel,
                rng,
                (6, TipoFerias::Fracionada, inicio, fim),
            )
            .await?;
        }
        if i == n - 8 {
            let inicio = hoje + Days::new(20);
            let fim = inicio + Days::new(9);
            ferias(
                c,
                &d,
                def,
                &mut rel,
                rng,
                (7, TipoFerias::Fracionada, inicio, fim),
            )
            .await?;
        }
        if i == n - 12 {
            // Lote com validade curta: aparece em "vencendo em 30 dias".
            let fi = def.produtos[vencendo].fornecedor;
            let validade = hoje + Days::new(20);
            entrada(
                c,
                &mut d,
                &mut rel,
                rng,
                (0, fi),
                &[vencendo],
                Some(validade),
            )
            .await?;
        }
        if i == n - 1 {
            minimos(c, &mut d, &mut rel, rng).await?;
            // Fica pendente: chega na matriz depois de hoje.
            transferir(c, &mut d, &mut rel, rng, (1, 0)).await?;
        }
    }

    let cnpj_fmt = Cnpj::parse(&cnpj(def.raiz, 1))?.to_string();
    Ok(PERFIS
        .iter()
        .map(|&(perfil, prefixo)| UsuarioDemo {
            cnpj: cnpj_fmt.clone(),
            empresa: def.nome_fantasia,
            perfil,
            email: format!("{prefixo}@{}", def.dominio),
        })
        .collect())
}

/// Perfil padrao e prefixo do e-mail, na ordem de `Demo::usuarios`.
const PERFIS: [(&str, &str); 5] = [
    ("Administrador", "admin"),
    ("Gerente", "gerente"),
    ("Estoquista", "estoquista"),
    ("RH", "rh"),
    ("Consulta", "consulta"),
];

#[expect(
    clippy::too_many_lines,
    reason = "empresa, filiais e usuarios em sequencia"
)]
/// Empresa, matriz, perfis e administrador (`criar-empresa`), filiais e os demais usuarios.
async fn fundar(
    c: &mut PgConnection,
    def: &'static EmpresaDemo,
    indice: usize,
    hash: &str,
    rel: &mut Relogio,
    rng: &mut Rng,
) -> anyhow::Result<Demo> {
    let doc = cnpj(def.raiz, 1);
    let admin = &def.pessoas[ADMIN];
    let admin_cpf = cpf(base_cpf(indice, ADMIN));
    let nova = NovaEmpresa {
        razao_social: def.razao_social.into(),
        nome_fantasia: def.nome_fantasia.into(),
        cnpj: doc.clone(),
        regime: "simples".into(),
        admin_nome: admin.nome.into(),
        admin_cpf: admin_cpf.clone(),
        admin_email: format!("admin@{}", def.dominio),
        admin_senha: String::new(),
    };
    let em = rel.tique(rng, 5);
    let empresa = inserir_empresa(
        c,
        &nova,
        &Cnpj::parse(&doc)?,
        &Cpf::parse(&admin_cpf)?,
        hash,
        em,
    )
    .await?;
    let (matriz, admin_id, admin_colab): (Uuid, Uuid, Uuid) = sqlx::query_as(
        "SELECT f.id, u.id, u.colaborador_id FROM filial f JOIN usuario u USING (empresa_id) \
         WHERE f.empresa_id = $1 AND f.matriz",
    )
    .bind(empresa)
    .fetch_one(&mut *c)
    .await?;
    let mut d = Demo {
        empresa,
        indice,
        filiais: vec![matriz],
        usuarios: [admin_id; 5],
        colaboradores: vec![None; def.pessoas.len()],
        produtos: Vec::new(),
        fornecedores: Vec::new(),
        clientes: Vec::new(),
        saldos: HashMap::new(),
        seq_saida: vec![0; def.filiais.len() + 1],
        seq_lote: 0,
        seq_serie: 0,
        em_transito: Vec::new(),
    };
    d.colaboradores[ADMIN] = Some(admin_colab);
    let ctx = d.ctx(ADMIN);
    for (k, nome) in def.filiais.iter().enumerate() {
        let em = rel.tique(rng, 6);
        let criada: (Uuid, Value) = sqlx::query_as(
            "INSERT INTO filial (empresa_id, nome, cnpj) VALUES ($1, $2, $3) \
             RETURNING id, to_jsonb(filial.*) - 'empresa_id'",
        )
        .bind(empresa)
        .bind(nome)
        .bind(cnpj(def.raiz, u32::try_from(k).unwrap_or(0) + 2))
        .fetch_one(&mut *c)
        .await?;
        d.filiais.push(criada.0);
        auditar_criacao(c, &ctx, em, "filial", criada, None).await?;
    }
    // Como `POST /usuarios` com colaborador novo, mas sem troca de senha no primeiro acesso.
    for (k, &(perfil, prefixo)) in PERFIS.iter().enumerate().skip(1) {
        let em = rel.tique(rng, 6);
        let pessoa = &def.pessoas[k];
        let colaborador: Uuid = sqlx::query_scalar(
            "INSERT INTO colaborador (empresa_id, nome, cpf) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(empresa)
        .bind(pessoa.nome)
        .bind(cpf(base_cpf(indice, k)))
        .fetch_one(&mut *c)
        .await?;
        let email = format!("{prefixo}@{}", def.dominio);
        let usuario: Uuid = sqlx::query_scalar(
            "INSERT INTO usuario (empresa_id, colaborador_id, email, senha_hash) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(empresa)
        .bind(colaborador)
        .bind(&email)
        .bind(hash)
        .fetch_one(&mut *c)
        .await?;
        let perfil_id: Uuid = sqlx::query_scalar(
            "WITH p AS (SELECT id FROM perfil WHERE empresa_id = $1 AND nome = $2) \
             INSERT INTO atribuicao (empresa_id, usuario_id, filial_id, perfil_id) \
             SELECT $1, $3, NULL, id FROM p RETURNING perfil_id",
        )
        .bind(empresa)
        .bind(perfil)
        .bind(usuario)
        .fetch_one(&mut *c)
        .await?;
        d.usuarios[k] = usuario;
        d.colaboradores[k] = Some(colaborador);
        let depois = json!({
            "id": usuario, "nome": pessoa.nome, "email": email, "ativo": true,
            "atribuicoes": [{"filial_id": null, "perfil_id": perfil_id, "perfil_nome": perfil}],
            "dois_fatores": false, "colaborador_id": colaborador,
        });
        auditar_criacao(c, &ctx, em, "usuario", (usuario, depois), None).await?;
    }
    Ok(d)
}

fn base_cpf(empresa: usize, pessoa: usize) -> u32 {
    u32::try_from(900_000_000 + empresa * 1000 + pessoa * 7 + 1).unwrap_or(0)
}

fn entrada_colaborador(
    def: &EmpresaDemo,
    d: &Demo,
    k: usize,
    admissao: NaiveDate,
) -> ColaboradorEntrada {
    let p = &def.pessoas[k];
    let primeiro = p.nome.split(' ').next().unwrap_or("pessoa").to_lowercase();
    ColaboradorEntrada {
        nome: p.nome.into(),
        cpf: Some(cpf(base_cpf(d.indice, k))),
        nascimento: p.nascimento.parse().ok(),
        email: Some(format!("{primeiro}.{k}@{}", def.dominio)),
        telefone: Some(format!("(11) 9{:04}-{:04}", 4000 + k * 37, 1000 + k * 113)),
        endereco: None,
        cargo: p.cargo.into(),
        setor: Some(p.setor.into()),
        filial_id: Some(d.filiais[p.filial.min(d.filiais.len() - 1)]),
        tipo_contrato: p.contrato,
        admissao,
    }
}

/// Colaborador como a auditoria das rotas o mostra: sem campos sensiveis, CPF mascarado.
async fn colaborador_json(c: &mut PgConnection, id: Uuid) -> anyhow::Result<Value> {
    let (mut v, doc): (Value, String) = sqlx::query_as(
        "SELECT to_jsonb(c.*) - ARRAY['empresa_id', 'cpf', 'rg', 'salario', 'banco', 'agencia', \
                                      'conta', 'pix'], c.cpf \
         FROM colaborador c WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *c)
    .await?;
    v["cpf_mascarado"] = json!(Cpf::parse(&doc)?.mascarado());
    Ok(v)
}

/// RH completa o cadastro dos colaboradores dos usuarios e cadastra os demais.
async fn completar_colaboradores(
    c: &mut PgConnection,
    d: &mut Demo,
    def: &EmpresaDemo,
    hoje: NaiveDate,
    rel: &mut Relogio,
    rng: &mut Rng,
) -> anyhow::Result<()> {
    let ctx = d.ctx(RH);
    for k in 0..def.pessoas.len() {
        let Some(admissao) = def.pessoas[k].admissao else {
            continue;
        };
        let e = entrada_colaborador(def, d, k, admissao.parse()?);
        e.validar(hoje)
            .map_err(|campo| anyhow!("colaborador {}: campo {campo}", e.nome))?;
        let em = rel.tique(rng, 4);
        if let Some(id) = d.colaboradores[k] {
            let antes = colaborador_json(c, id).await?;
            sqlx::query(
                "UPDATE colaborador SET nascimento = $2, email = $3, telefone = $4, cargo = $5, \
                        setor = $6, filial_id = $7, tipo_contrato = $8, admissao = $9 WHERE id = $1",
            )
            .bind(id)
            .bind(e.nascimento)
            .bind(&e.email)
            .bind(&e.telefone)
            .bind(&e.cargo)
            .bind(&e.setor)
            .bind(e.filial_id)
            .bind(texto_de(&e.tipo_contrato))
            .bind(e.admissao)
            .execute(&mut *c)
            .await?;
            let depois = colaborador_json(c, id).await?;
            registrar_em(
                c,
                &ctx,
                Evento {
                    acao: "atualizar",
                    entidade: "colaborador",
                    entidade_id: id.to_string(),
                    antes: Some(antes),
                    depois: Some(depois),
                    filial_id: e.filial_id,
                    ip: None,
                },
                em,
            )
            .await?;
        } else {
            d.colaboradores[k] = Some(inserir_colaborador(c, d, &e, em).await?);
        }
    }
    Ok(())
}

async fn inserir_colaborador(
    c: &mut PgConnection,
    d: &Demo,
    e: &ColaboradorEntrada,
    em: DateTime<Utc>,
) -> anyhow::Result<Uuid> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO colaborador (empresa_id, nome, cpf, nascimento, email, telefone, cargo, \
                                  setor, filial_id, tipo_contrato, admissao) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id",
    )
    .bind(d.empresa)
    .bind(&e.nome)
    .bind(&e.cpf)
    .bind(e.nascimento)
    .bind(&e.email)
    .bind(&e.telefone)
    .bind(&e.cargo)
    .bind(&e.setor)
    .bind(e.filial_id)
    .bind(texto_de(&e.tipo_contrato))
    .bind(e.admissao)
    .fetch_one(&mut *c)
    .await?;
    let depois = colaborador_json(c, id).await?;
    auditar_criacao(c, &d.ctx(RH), em, "colaborador", (id, depois), e.filial_id).await?;
    Ok(id)
}

/// Contratacao durante o periodo (a pessoa sem data de admissao fixa).
async fn admitir(
    c: &mut PgConnection,
    d: &mut Demo,
    def: &EmpresaDemo,
    hoje: NaiveDate,
    rel: &mut Relogio,
    rng: &mut Rng,
) -> anyhow::Result<()> {
    for k in 0..def.pessoas.len() {
        if def.pessoas[k].admissao.is_none() {
            let e = entrada_colaborador(def, d, k, rel.dia);
            e.validar(hoje)
                .map_err(|campo| anyhow!("colaborador {}: campo {campo}", e.nome))?;
            let em = rel.tique(rng, 20);
            d.colaboradores[k] = Some(inserir_colaborador(c, d, &e, em).await?);
        }
    }
    Ok(())
}

async fn ferias(
    c: &mut PgConnection,
    d: &Demo,
    def: &EmpresaDemo,
    rel: &mut Relogio,
    rng: &mut Rng,
    (pessoa, tipo, inicio, fim): (usize, TipoFerias, NaiveDate, NaiveDate),
) -> anyhow::Result<()> {
    let colaborador = d.colaboradores[pessoa].context("ferias de colaborador nao admitido")?;
    let e = FeriasEntrada {
        tipo,
        inicio,
        fim,
        observacao: Some("Programadas com o gestor da area".into()),
    };
    e.validar()
        .map_err(|campo| anyhow!("ferias: campo {campo}"))?;
    let em = rel.tique(rng, 30);
    let criada: (Uuid, Value) = sqlx::query_as(
        "INSERT INTO ferias (empresa_id, colaborador_id, tipo, inicio, fim, observacao, \
                             registrado_por, criado_em) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id, to_jsonb(ferias.*) - 'empresa_id'",
    )
    .bind(d.empresa)
    .bind(colaborador)
    .bind(texto_de(&e.tipo))
    .bind(e.inicio)
    .bind(e.fim)
    .bind(&e.observacao)
    .bind(d.usuarios[RH])
    .bind(em)
    .fetch_one(&mut *c)
    .await?;
    let filial = d.filiais[def.pessoas[pessoa].filial.min(d.filiais.len() - 1)];
    auditar_criacao(c, &d.ctx(RH), em, "ferias", criada, Some(filial)).await
}

/// Fornecedores (homologados em seguida), clientes, produtos e produtos por fornecedor.
#[expect(clippy::too_many_lines, reason = "quatro cadastros em sequencia")]
async fn cadastros(
    c: &mut PgConnection,
    d: &mut Demo,
    def: &EmpresaDemo,
    rel: &mut Relogio,
    rng: &mut Rng,
) -> anyhow::Result<()> {
    let ctx = d.ctx(GERENTE);
    let parceiro = "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, \
                        cliente, endereco, contatos, prazo_entrega_dias, prazo_pagamento_dias, \
                        situacao_fornecedor, criado_em) \
         VALUES ($1, $2, $3, $4, $5, NOT $5, $6, $7, $8, $9, CASE WHEN $5 THEN 'em_homologacao' END, $10) \
         RETURNING id, to_jsonb(parceiro.*) - 'empresa_id'";
    for (k, f) in def.fornecedores.iter().enumerate() {
        let em = rel.tique(rng, 4);
        let criado: (Uuid, Value) = sqlx::query_as(parceiro)
            .bind(d.empresa)
            .bind(cnpj(&format!("9{}{:06}", d.indice, k + 1), 1))
            .bind("cnpj")
            .bind(f.nome)
            .bind(true)
            .bind(json!({"cidade": f.cidade, "uf": f.uf}))
            .bind(json!({
                "email": format!("vendas@fornecedor{}{k}.example", d.indice),
                "telefone": format!("(11) 3{:03}-{:04}", 100 + k, 2000 + k * 17),
            }))
            .bind(i32::try_from(f.prazo).unwrap_or(7))
            .bind(28)
            .bind(em)
            .fetch_one(&mut *c)
            .await?;
        d.fornecedores.push(Fornecedor {
            id: criado.0,
            perfil: f.perfil,
            prazo: f.prazo,
            situacao: SituacaoFornecedor::EmHomologacao,
            entregas: 0,
            produtos: Vec::new(),
        });
        auditar_criacao(c, &ctx, em, "parceiro", criado, None).await?;
    }
    for (k, (nome, pessoa_fisica)) in def.clientes.iter().enumerate() {
        let em = rel.tique(rng, 4);
        let (doc, tipo) = if *pessoa_fisica {
            let base = u32::try_from(800_000_000 + d.indice * 1000 + k * 11).unwrap_or(0);
            (cpf(base), "cpf")
        } else {
            (cnpj(&format!("8{}{:06}", d.indice, k + 1), 1), "cnpj")
        };
        let criado: (Uuid, Value) = sqlx::query_as(parceiro)
            .bind(d.empresa)
            .bind(doc)
            .bind(tipo)
            .bind(nome)
            .bind(false)
            .bind(json!({"cidade": "São Paulo", "uf": "SP"}))
            .bind(json!({}))
            .bind(None::<i32>)
            .bind(None::<i32>)
            .bind(em)
            .fetch_one(&mut *c)
            .await?;
        d.clientes.push(criado.0);
        auditar_criacao(c, &ctx, em, "parceiro", criado, None).await?;
    }
    for (k, p) in def.produtos.iter().enumerate() {
        let em = rel.tique(rng, 3);
        let criado: (Uuid, Value) = sqlx::query_as(
            "INSERT INTO produto (empresa_id, codigo, ean, descricao, unidade, ncm, categoria, \
                                  fornecedor_principal_id, rastreio, criado_em) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             RETURNING id, to_jsonb(produto.*) - 'empresa_id'",
        )
        .bind(d.empresa)
        .bind(p.codigo)
        .bind(ean(d.indice, k + 1))
        .bind(p.descricao)
        .bind(p.unidade)
        .bind(p.ncm)
        .bind(p.categoria)
        .bind(d.fornecedores[p.fornecedor].id)
        .bind(p.rastreio)
        .bind(em)
        .fetch_one(&mut *c)
        .await?;
        d.produtos.push(Produto {
            id: criado.0,
            rastreio: p.rastreio,
            custo: p.custo,
            prefixo: p.codigo,
        });
        auditar_criacao(c, &ctx, em, "produto", criado, None).await?;
    }
    // Quem pode fornecer o que: o principal; o primeiro fornecedor (A) cobre os itens do
    // que sera bloqueado; o nao homologado oferece os tres primeiros itens.
    let bloqueado = def
        .fornecedores
        .iter()
        .position(|f| f.perfil == Perfil::Bloqueado);
    for fi in 0..d.fornecedores.len() {
        let ids: Vec<usize> = (0..def.produtos.len())
            .filter(|&p| {
                let principal = def.produtos[p].fornecedor;
                principal == fi
                    || (fi == 0 && Some(principal) == bloqueado)
                    || (d.fornecedores[fi].perfil == Perfil::Homologacao && p < 3)
            })
            .collect();
        let uuids: Vec<Uuid> = ids.iter().map(|&p| d.produtos[p].id).collect();
        let em = rel.tique(rng, 3);
        sqlx::query(
            "INSERT INTO produto_fornecedor (empresa_id, parceiro_id, produto_id) \
             SELECT $1, $2, unnest($3::uuid[])",
        )
        .bind(d.empresa)
        .bind(d.fornecedores[fi].id)
        .bind(&uuids)
        .execute(&mut *c)
        .await?;
        registrar_em(
            c,
            &ctx,
            Evento {
                acao: "atualizar",
                entidade: "produto_fornecedor",
                entidade_id: d.fornecedores[fi].id.to_string(),
                antes: Some(json!({ "produtos": [] })),
                depois: Some(json!({ "produtos": uuids })),
                filial_id: None,
                ip: None,
            },
            em,
        )
        .await?;
        d.fornecedores[fi].produtos = ids;
    }
    for fi in 0..d.fornecedores.len() {
        if d.fornecedores[fi].perfil != Perfil::Homologacao {
            let em = rel.tique(rng, 5);
            situacao(c, d, em, fi, SituacaoFornecedor::Ativo, None).await?;
        }
    }
    Ok(())
}

/// `POST /parceiros/{id}/situacao`, com a mesma tabela de transicoes do dominio.
async fn situacao(
    c: &mut PgConnection,
    d: &mut Demo,
    em: DateTime<Utc>,
    fi: usize,
    para: SituacaoFornecedor,
    motivo: Option<&str>,
) -> anyhow::Result<()> {
    let de = d.fornecedores[fi].situacao;
    transicao(de, para).context("transicao de fornecedor proibida")?;
    let id = d.fornecedores[fi].id;
    sqlx::query("UPDATE parceiro SET situacao_fornecedor = $2, motivo_bloqueio = $3 WHERE id = $1")
        .bind(id)
        .bind(texto_de(&para))
        .bind(motivo)
        .execute(&mut *c)
        .await?;
    registrar_em(
        c,
        &d.ctx(GERENTE),
        Evento {
            acao: "situacao",
            entidade: "parceiro",
            entidade_id: id.to_string(),
            antes: Some(json!({"situacao": de, "motivo": null})),
            depois: Some(json!({"situacao": para, "motivo": motivo})),
            filial_id: None,
            ip: None,
        },
        em,
    )
    .await?;
    d.fornecedores[fi].situacao = para;
    Ok(())
}

async fn avaliar(
    c: &mut PgConnection,
    d: &Demo,
    rel: &mut Relogio,
    rng: &mut Rng,
    fi: usize,
) -> anyhow::Result<()> {
    let (preco, atendimento, documentacao, comentario) = match d.fornecedores[fi].perfil {
        Perfil::A => (5, 4, 5, "Entrega no prazo e atendimento atencioso"),
        Perfil::B => (
            3,
            4,
            3,
            "Preco acima da media; documentacao as vezes incompleta",
        ),
        _ => (
            2,
            2,
            3,
            "Atrasos frequentes e dificuldade para resolver avarias",
        ),
    };
    let e = AvaliacaoEntrada {
        preco,
        atendimento,
        documentacao,
        comentario: Some(comentario.into()),
    };
    let em = rel.tique(rng, 10);
    let criada: (Uuid, Value) = sqlx::query_as(
        "INSERT INTO avaliacao_fornecedor (empresa_id, parceiro_id, preco, atendimento, \
                                           documentacao, nota, comentario, avaliado_por, criado_em) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         RETURNING id, to_jsonb(avaliacao_fornecedor.*) - 'empresa_id'",
    )
    .bind(d.empresa)
    .bind(d.fornecedores[fi].id)
    .bind(i16::from(e.preco))
    .bind(i16::from(e.atendimento))
    .bind(i16::from(e.documentacao))
    .bind(nota_avaliacao(&e))
    .bind(&e.comentario)
    .bind(d.usuarios[GERENTE])
    .bind(em)
    .fetch_one(&mut *c)
    .await?;
    auditar_criacao(c, &d.ctx(GERENTE), em, "avaliacao_fornecedor", criada, None).await
}

// ---------------------------------------------------------------------------------------
// Estoque

enum Lote {
    Novo(String, NaiveDate),
    Existente(Uuid),
}

struct Item {
    produto: usize,
    qtd: i64,
    /// Centavos.
    valor: i64,
    lote: Option<Lote>,
    series: Vec<String>,
}

struct Conferencia {
    prevista: NaiveDate,
    recebida: NaiveDate,
    conforme: bool,
    sem_avaria: bool,
}

struct NotaDemo {
    em: DateTime<Utc>,
    usuario: usize,
    filial: usize,
    parceiro: Uuid,
    entrada: bool,
    numero: String,
    serie: String,
    emissao: NaiveDate,
    itens: Vec<Item>,
    conferencia: Option<Conferencia>,
}

/// Como `POST /notas`: nota, conferencia, lotes, series, movimentacoes e `nota_item`.
#[expect(clippy::too_many_lines, reason = "mesmos passos de `POST /notas`")]
async fn nota(c: &mut PgConnection, d: &mut Demo, n: NotaDemo) -> anyhow::Result<()> {
    let ctx = d.ctx(n.usuario);
    agir(c, &ctx).await?;
    let filial = d.filiais[n.filial];
    let total: i64 = n.itens.iter().map(|i| i.qtd * i.valor).sum();
    let nota_id: Uuid = sqlx::query_scalar(
        "INSERT INTO nota (empresa_id, filial_id, tipo, numero, serie, emissao, parceiro_id, \
                           total, criado_por, criado_em) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id",
    )
    .bind(d.empresa)
    .bind(filial)
    .bind(if n.entrada { "entrada" } else { "saida" })
    .bind(&n.numero)
    .bind(&n.serie)
    .bind(n.emissao)
    .bind(n.parceiro)
    .bind(reais(total))
    .bind(ctx.usuario_id)
    .bind(n.em)
    .fetch_one(&mut *c)
    .await?;
    if let Some(cf) = &n.conferencia {
        sqlx::query(
            "INSERT INTO conferencia (empresa_id, nota_id, data_prevista, data_recebida, \
                                      quantidade_conforme, sem_avaria, nota) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(d.empresa)
        .bind(nota_id)
        .bind(cf.prevista)
        .bind(cf.recebida)
        .bind(cf.conforme)
        .bind(cf.sem_avaria)
        .bind(nota_conferencia(
            cf.conforme,
            cf.sem_avaria,
            cf.recebida <= cf.prevista,
        ))
        .execute(&mut *c)
        .await?;
    }
    let mut itens = Vec::with_capacity(n.itens.len());
    for it in n.itens {
        let produto = d.produtos[it.produto].id;
        let lote = match &it.lote {
            None => None,
            Some(Lote::Existente(id)) => Some((*id, None)),
            Some(Lote::Novo(codigo, validade)) => {
                let id: Uuid = sqlx::query_scalar(
                    "INSERT INTO lote (empresa_id, produto_id, codigo, validade) \
                     VALUES ($1, $2, $3, $4) RETURNING id",
                )
                .bind(d.empresa)
                .bind(produto)
                .bind(codigo)
                .bind(validade)
                .fetch_one(&mut *c)
                .await?;
                Some((id, Some(*validade)))
            }
        };
        itens.push((produto, lote, it));
    }
    // Mesma ordem de travas das rotas: (produto, lote).
    itens.sort_by_key(|(produto, lote, _)| (*produto, lote.map(|l| l.0)));
    for (produto, lote, it) in &itens {
        let series = if it.series.is_empty() {
            Vec::new()
        } else if n.entrada {
            resolver_series_entrada(c, *produto, filial, &it.series)
                .await
                .map_err(erro_api)?
        } else {
            resolver_series_saida(c, *produto, filial, &it.series)
                .await
                .map_err(erro_api)?
        };
        let q = Decimal::from(it.qtd);
        let mov = movimentar(
            c,
            &ctx,
            Movimento {
                filial_id: filial,
                produto_id: *produto,
                lote_id: lote.map(|l| l.0),
                tipo: if n.entrada {
                    TipoMovimentacao::Entrada
                } else {
                    TipoMovimentacao::Saida
                },
                quantidade: if n.entrada { q } else { -q },
                custo_unitario: n.entrada.then(|| reais(it.valor)),
                nota_id: Some(nota_id),
                transferencia_id: None,
                estorna_id: None,
                justificativa: None,
                series: &series,
            },
        )
        .await
        .map_err(erro_api)?;
        sqlx::query(
            "INSERT INTO nota_item (id, empresa_id, nota_id, produto_id, lote_id, quantidade, \
                                    valor_unitario) VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(mov)
        .bind(d.empresa)
        .bind(nota_id)
        .bind(produto)
        .bind(lote.map(|l| l.0))
        .bind(q)
        .bind(reais(it.valor))
        .execute(&mut *c)
        .await?;
        let s = d.saldo(n.filial, it.produto);
        let delta = if n.entrada { it.qtd } else { -it.qtd };
        s.qtd += delta;
        match lote {
            Some((id, Some(validade))) => s.lotes.push((*id, *validade, it.qtd)),
            Some((id, None)) => {
                if let Some(l) = s.lotes.iter_mut().find(|l| l.0 == *id) {
                    l.2 += delta;
                }
            }
            None => {}
        }
        if n.entrada {
            s.series.extend(it.series.iter().cloned());
        } else {
            s.series.retain(|x| !it.series.contains(x));
        }
    }
    sqlx::query("UPDATE movimentacao SET criado_em = $2 WHERE nota_id = $1")
        .bind(nota_id)
        .bind(n.em)
        .execute(&mut *c)
        .await?;
    let depois = notas::carregar(c, nota_id, filial)
        .await
        .map_err(erro_api)?;
    auditar_criacao(
        c,
        &ctx,
        n.em,
        "nota",
        (nota_id, json!(depois)),
        Some(filial),
    )
    .await
}

/// Desempenho da `k`-esima entrega pelo perfil, em ciclos fixos (a classe nao depende do
/// acaso): (atrasada, avariada, quantidade divergente).
fn desempenho(perfil: Perfil, k: u32) -> (bool, bool, bool) {
    match perfil {
        Perfil::A => (k.is_multiple_of(10), false, false),
        Perfil::B => (k.is_multiple_of(2), k % 4 == 1, k % 7 == 3),
        _ => (!k.is_multiple_of(4), k % 2 == 1, k.is_multiple_of(3)),
    }
}

/// Nota de entrada do fornecedor `fi` na filial `f` com os `produtos`; `validade` fixa a
/// validade dos lotes novos.
async fn entrada(
    c: &mut PgConnection,
    d: &mut Demo,
    rel: &mut Relogio,
    rng: &mut Rng,
    (f, fi): (usize, usize),
    produtos: &[usize],
    validade: Option<NaiveDate>,
) -> anyhow::Result<()> {
    let em = rel.tique(rng, 40);
    let hoje = rel.dia;
    let forn = &mut d.fornecedores[fi];
    forn.entregas += 1;
    let k = forn.entregas;
    let (atrasou, avaria, divergente) = desempenho(forn.perfil, k);
    let prazo = forn.prazo;
    let parceiro = forn.id;
    let emissao = if atrasou {
        hoje - dias(prazo + rng.entre(1, 4))
    } else {
        hoje - dias(rng.entre(0, prazo))
    };
    let mut itens = Vec::new();
    for &p in produtos {
        let (rastreio, custo, prefixo) = {
            let pr = &d.produtos[p];
            (pr.rastreio, pr.custo, pr.prefixo)
        };
        let qtd = if rastreio == "serie" {
            rng.entre(2, 4)
        } else {
            rng.entre(24, 60)
        };
        let lote = (rastreio == "lote").then(|| {
            d.seq_lote += 1;
            Lote::Novo(
                format!("L{}-{:04}", hoje.format("%y%m"), d.seq_lote),
                validade.unwrap_or_else(|| hoje + dias(rng.entre(210, 540))),
            )
        });
        let series = if rastreio == "serie" {
            (0..qtd)
                .map(|_| {
                    d.seq_serie += 1;
                    format!("{prefixo}-{:06}", d.seq_serie)
                })
                .collect()
        } else {
            Vec::new()
        };
        itens.push(Item {
            produto: p,
            qtd,
            valor: custo * (100 + rng.entre(-4, 6)) / 100,
            lote,
            series,
        });
    }
    let n = NotaDemo {
        em,
        usuario: ESTOQUISTA,
        filial: f,
        parceiro,
        entrada: true,
        numero: (1000 + k).to_string(),
        serie: "1".into(),
        emissao,
        itens,
        conferencia: Some(Conferencia {
            prevista: emissao + dias(prazo),
            recebida: hoje,
            conforme: !divergente,
            sem_avaria: !avaria,
        }),
    };
    nota(c, d, n).await
}

/// Reposicao: o fornecedor ativo com mais itens em baixa na filial entrega esses itens.
async fn reposicao(
    c: &mut PgConnection,
    d: &mut Demo,
    rel: &mut Relogio,
    rng: &mut Rng,
    f: usize,
) -> anyhow::Result<()> {
    let mut melhor: Option<(usize, Vec<usize>)> = None;
    for (fi, forn) in d.fornecedores.iter().enumerate() {
        if forn.situacao != SituacaoFornecedor::Ativo {
            continue;
        }
        let baixos: Vec<usize> = forn
            .produtos
            .iter()
            .copied()
            .filter(|&p| d.qtd(f, p) < 20)
            .take(6)
            .collect();
        if baixos.len() > melhor.as_ref().map_or(0, |m| m.1.len()) {
            melhor = Some((fi, baixos));
        }
    }
    if let Some((fi, produtos)) = melhor {
        entrada(c, d, rel, rng, (f, fi), &produtos, None).await?;
    }
    Ok(())
}

/// Nota de saida para um cliente com 1 a 4 itens em estoque na filial.
async fn venda(
    c: &mut PgConnection,
    d: &mut Demo,
    rel: &mut Relogio,
    rng: &mut Rng,
    f: usize,
) -> anyhow::Result<()> {
    let mut disponiveis: Vec<usize> = (0..d.produtos.len()).filter(|&p| d.qtd(f, p) > 0).collect();
    let mut itens = Vec::new();
    for _ in 0..rng.entre(1, 4) {
        if disponiveis.is_empty() {
            break;
        }
        let p = disponiveis.swap_remove(rng.indice(disponiveis.len()));
        let (rastreio, custo) = (d.produtos[p].rastreio, d.produtos[p].custo);
        let s = d.saldo(f, p);
        let (qtd, lote, series) = match rastreio {
            "serie" => {
                let q = rng
                    .entre(1, 2)
                    .min(i64::try_from(s.series.len()).unwrap_or(1));
                let series: Vec<String> = s
                    .series
                    .iter()
                    .take(usize::try_from(q).unwrap_or(1))
                    .cloned()
                    .collect();
                (q, None, series)
            }
            "lote" => {
                // Primeiro a vencer, primeiro a sair.
                let Some(&(id, _, disponivel)) = s
                    .lotes
                    .iter()
                    .filter(|l| l.2 > 0)
                    .min_by_key(|l| (l.1, l.0))
                else {
                    continue;
                };
                (
                    rng.entre(1, 6).min(disponivel),
                    Some(Lote::Existente(id)),
                    Vec::new(),
                )
            }
            _ => (rng.entre(1, 8).min(s.qtd), None, Vec::new()),
        };
        itens.push(Item {
            produto: p,
            qtd,
            valor: custo * 7 / 4,
            lote,
            series,
        });
    }
    if itens.is_empty() {
        return Ok(());
    }
    d.seq_saida[f] += 1;
    let n = NotaDemo {
        em: rel.tique(rng, 50),
        usuario: ESTOQUISTA,
        filial: f,
        parceiro: d.clientes[rng.indice(d.clientes.len())],
        entrada: false,
        numero: (100 + d.seq_saida[f]).to_string(),
        serie: (f + 1).to_string(),
        emissao: rel.dia,
        itens,
        conferencia: None,
    };
    nota(c, d, n).await
}

/// Como `POST /transferencias`: 2 a 3 itens sem rastreio, um quarto do saldo de cada.
async fn transferir(
    c: &mut PgConnection,
    d: &mut Demo,
    rel: &mut Relogio,
    rng: &mut Rng,
    (origem, destino): (usize, usize),
) -> anyhow::Result<()> {
    let mut candidatos: Vec<usize> = (0..d.produtos.len())
        .filter(|&p| d.produtos[p].rastreio == "nenhum" && d.qtd(origem, p) >= 20)
        .collect();
    let mut itens = Vec::new();
    for _ in 0..rng.entre(2, 3) {
        if candidatos.is_empty() {
            break;
        }
        let p = candidatos.swap_remove(rng.indice(candidatos.len()));
        itens.push((p, d.qtd(origem, p) / 4));
    }
    if itens.is_empty() {
        return Ok(());
    }
    itens.sort_by_key(|(p, _)| d.produtos[*p].id);
    let ctx = d.ctx(ESTOQUISTA);
    agir(c, &ctx).await?;
    let em = rel.tique(rng, 40);
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO transferencia (empresa_id, origem_id, destino_id, observacao, criado_por, \
                                    criado_em) \
         VALUES ($1, $2, $3, 'Reposicao entre filiais', $4, $5) RETURNING id",
    )
    .bind(d.empresa)
    .bind(d.filiais[origem])
    .bind(d.filiais[destino])
    .bind(ctx.usuario_id)
    .bind(em)
    .fetch_one(&mut *c)
    .await?;
    for &(p, q) in &itens {
        let mov = movimentar(
            c,
            &ctx,
            Movimento {
                filial_id: d.filiais[origem],
                produto_id: d.produtos[p].id,
                lote_id: None,
                tipo: TipoMovimentacao::TransferenciaSaida,
                quantidade: -Decimal::from(q),
                custo_unitario: None,
                nota_id: None,
                transferencia_id: Some(id),
                estorna_id: None,
                justificativa: None,
                series: &[],
            },
        )
        .await
        .map_err(erro_api)?;
        sqlx::query(
            "INSERT INTO transferencia_item (id, empresa_id, transferencia_id, produto_id, \
                                             lote_id, quantidade, custo_unitario) \
             SELECT id, empresa_id, $2, produto_id, lote_id, -quantidade, custo_unitario \
             FROM movimentacao WHERE id = $1",
        )
        .bind(mov)
        .bind(id)
        .execute(&mut *c)
        .await?;
        d.saldo(origem, p).qtd -= q;
    }
    sqlx::query("UPDATE movimentacao SET criado_em = $2 WHERE transferencia_id = $1")
        .bind(id)
        .bind(em)
        .execute(&mut *c)
        .await?;
    let depois = transferencias::carregar(c, id, d.filiais[origem])
        .await
        .map_err(erro_api)?;
    let filial = Some(d.filiais[origem]);
    auditar_criacao(c, &ctx, em, "transferencia", (id, json!(depois)), filial).await?;
    d.em_transito.push((id, destino, itens));
    Ok(())
}

/// Como `POST /transferencias/{id}/receber`, sem perdas.
async fn receber_pendentes(
    c: &mut PgConnection,
    d: &mut Demo,
    rel: &mut Relogio,
    rng: &mut Rng,
) -> anyhow::Result<()> {
    for (id, destino, itens) in std::mem::take(&mut d.em_transito) {
        let ctx = d.ctx(ESTOQUISTA);
        agir(c, &ctx).await?;
        let em = rel.tique(rng, 30);
        let filial = d.filiais[destino];
        let antes = transferencias::carregar(c, id, filial)
            .await
            .map_err(erro_api)?;
        let enviados: Vec<(Uuid, Uuid, Decimal, Decimal)> = sqlx::query_as(
            "SELECT id, produto_id, quantidade, custo_unitario FROM transferencia_item \
             WHERE transferencia_id = $1 ORDER BY produto_id",
        )
        .bind(id)
        .fetch_all(&mut *c)
        .await?;
        for (item, produto, q, custo) in enviados {
            movimentar(
                c,
                &ctx,
                Movimento {
                    filial_id: filial,
                    produto_id: produto,
                    lote_id: None,
                    tipo: TipoMovimentacao::TransferenciaEntrada,
                    quantidade: q,
                    custo_unitario: Some(custo),
                    nota_id: None,
                    transferencia_id: Some(id),
                    estorna_id: None,
                    justificativa: None,
                    series: &[],
                },
            )
            .await
            .map_err(erro_api)?;
            sqlx::query("UPDATE transferencia_item SET quantidade_recebida = $2 WHERE id = $1")
                .bind(item)
                .bind(q)
                .execute(&mut *c)
                .await?;
        }
        sqlx::query(
            "UPDATE transferencia SET situacao = 'recebida', recebido_por = $2, recebido_em = $3 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(ctx.usuario_id)
        .bind(em)
        .execute(&mut *c)
        .await?;
        sqlx::query(
            "UPDATE movimentacao SET criado_em = $2 \
             WHERE transferencia_id = $1 AND tipo = 'transferencia_entrada'",
        )
        .bind(id)
        .bind(em)
        .execute(&mut *c)
        .await?;
        let depois = transferencias::carregar(c, id, filial)
            .await
            .map_err(erro_api)?;
        registrar_em(
            c,
            &ctx,
            Evento {
                acao: "receber",
                entidade: "transferencia",
                entidade_id: id.to_string(),
                antes: Some(json!(antes)),
                depois: Some(json!(depois)),
                filial_id: Some(filial),
                ip: None,
            },
            em,
        )
        .await?;
        for (p, q) in itens {
            d.saldo(destino, p).qtd += q;
        }
    }
    Ok(())
}

/// Como `POST /estoque/ajustes`: avaria ou diferenca de inventario num item sem rastreio.
async fn ajuste(
    c: &mut PgConnection,
    d: &mut Demo,
    rel: &mut Relogio,
    rng: &mut Rng,
    f: usize,
) -> anyhow::Result<()> {
    let candidatos: Vec<usize> = (0..d.produtos.len())
        .filter(|&p| d.produtos[p].rastreio == "nenhum" && d.qtd(f, p) >= 5)
        .collect();
    if candidatos.is_empty() {
        return Ok(());
    }
    let p = candidatos[rng.indice(candidatos.len())];
    // Entrada sem custo sai pelo custo medio (ha saldo, entao ele existe).
    let (q, justificativa) = if rng.chance(25) {
        (rng.entre(1, 3), "Sobra apurada na contagem de inventario")
    } else if rng.chance(50) {
        (-rng.entre(1, 3), "Avaria no manuseio, descartado")
    } else {
        (-rng.entre(1, 2), "Diferenca na contagem de inventario")
    };
    let ctx = d.ctx(GERENTE);
    agir(c, &ctx).await?;
    let em = rel.tique(rng, 60);
    let filial = d.filiais[f];
    let id = movimentar(
        c,
        &ctx,
        Movimento {
            filial_id: filial,
            produto_id: d.produtos[p].id,
            lote_id: None,
            tipo: TipoMovimentacao::Ajuste,
            quantidade: Decimal::from(q),
            custo_unitario: None,
            nota_id: None,
            transferencia_id: None,
            estorna_id: None,
            justificativa: Some(justificativa),
            series: &[],
        },
    )
    .await
    .map_err(erro_api)?;
    let depois: Value = sqlx::query_scalar(
        "UPDATE movimentacao m SET criado_em = $2 WHERE id = $1 \
         RETURNING to_jsonb(m.*) - 'empresa_id'",
    )
    .bind(id)
    .bind(em)
    .fetch_one(&mut *c)
    .await?;
    registrar_em(
        c,
        &ctx,
        Evento {
            acao: "ajustar",
            entidade: "movimentacao",
            entidade_id: id.to_string(),
            antes: None,
            depois: Some(depois),
            filial_id: Some(filial),
            ip: None,
        },
        em,
    )
    .await?;
    d.saldo(f, p).qtd += q;
    Ok(())
}

/// Estoque minimo de 10 itens na matriz; metade fica acima do saldo atual (aparece em
/// "abaixo do minimo").
async fn minimos(
    c: &mut PgConnection,
    d: &mut Demo,
    rel: &mut Relogio,
    rng: &mut Rng,
) -> anyhow::Result<()> {
    let ctx = d.ctx(GERENTE);
    let filial = d.filiais[0];
    for p in 0..10.min(d.produtos.len()) {
        let saldo = d.qtd(0, p);
        let q = if p % 2 == 0 {
            saldo + rng.entre(5, 15)
        } else {
            (saldo / 3).max(1)
        };
        let em = rel.tique(rng, 3);
        let produto = d.produtos[p].id;
        sqlx::query(
            "INSERT INTO produto_minimo (empresa_id, filial_id, produto_id, quantidade) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(d.empresa)
        .bind(filial)
        .bind(produto)
        .bind(Decimal::from(q))
        .execute(&mut *c)
        .await?;
        let depois = json!({ "quantidade": q.to_string() });
        auditar_criacao(
            c,
            &ctx,
            em,
            "produto_minimo",
            (produto, depois),
            Some(filial),
        )
        .await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Dados ficticios (nomes, empresas e documentos inventados)

struct ProdutoDemo {
    codigo: &'static str,
    descricao: &'static str,
    unidade: &'static str,
    ncm: &'static str,
    categoria: &'static str,
    rastreio: &'static str,
    /// Centavos.
    custo: i64,
    /// Indice do fornecedor principal.
    fornecedor: usize,
}

#[expect(clippy::too_many_arguments, reason = "linha de tabela")]
const fn p(
    codigo: &'static str,
    descricao: &'static str,
    unidade: &'static str,
    ncm: &'static str,
    categoria: &'static str,
    rastreio: &'static str,
    custo: i64,
    fornecedor: usize,
) -> ProdutoDemo {
    ProdutoDemo {
        codigo,
        descricao,
        unidade,
        ncm,
        categoria,
        rastreio,
        custo,
        fornecedor,
    }
}

struct FornecedorDemo {
    nome: &'static str,
    perfil: Perfil,
    prazo: i64,
    cidade: &'static str,
    uf: &'static str,
}

const fn f(
    nome: &'static str,
    perfil: Perfil,
    prazo: i64,
    cidade: &'static str,
    uf: &'static str,
) -> FornecedorDemo {
    FornecedorDemo {
        nome,
        perfil,
        prazo,
        cidade,
        uf,
    }
}

struct PessoaDemo {
    nome: &'static str,
    cargo: &'static str,
    setor: &'static str,
    filial: usize,
    contrato: TipoContrato,
    /// `None`: contratada durante o periodo.
    admissao: Option<&'static str>,
    nascimento: &'static str,
}

const fn pessoa(
    nome: &'static str,
    cargo: &'static str,
    setor: &'static str,
    filial: usize,
    contrato: TipoContrato,
    admissao: Option<&'static str>,
    nascimento: &'static str,
) -> PessoaDemo {
    PessoaDemo {
        nome,
        cargo,
        setor,
        filial,
        contrato,
        admissao,
        nascimento,
    }
}

struct EmpresaDemo {
    razao_social: &'static str,
    nome_fantasia: &'static str,
    /// 8 digitos da raiz do CNPJ (a matriz e /0001).
    raiz: &'static str,
    dominio: &'static str,
    /// Filiais alem da matriz.
    filiais: &'static [&'static str],
    produtos: &'static [ProdutoDemo],
    fornecedores: &'static [FornecedorDemo],
    /// (nome, pessoa fisica).
    clientes: &'static [(&'static str, bool)],
    /// As 5 primeiras sao os usuarios, na ordem de `PERFIS`; 5, 6 e 7 tiram ferias.
    pessoas: &'static [PessoaDemo],
}

use Perfil::{A, B, Bloqueado as Bl, C, Homologacao as H};
use TipoContrato::{Clt, Estagio, Pj};

#[rustfmt::skip]
static EMPRESAS: [EmpresaDemo; 2] = [
    EmpresaDemo {
        razao_social: "Papelaria Ponto Exemplo Ltda",
        nome_fantasia: "Ponto Exemplo Papelaria",
        // 99.999.999 e raiz de CNPJ ficticio, de uso comum em exemplos.
        raiz: "99999999",
        dominio: "pontoexemplo.example",
        filiais: &["Loja Centro", "Loja Shopping"],
        produtos: &[
            p("PAP-001", "Caderno universitário 10 matérias 200 folhas", "UN", "48202000", "Cadernos", "nenhum", 1890, 0),
            p("PAP-002", "Caderno brochura capa dura 96 folhas", "UN", "48202000", "Cadernos", "nenhum", 690, 0),
            p("PAP-003", "Caderno espiral 1 matéria 80 folhas", "UN", "48202000", "Cadernos", "nenhum", 790, 0),
            p("PAP-004", "Agenda diária capa flexível", "UN", "48201000", "Cadernos", "nenhum", 2290, 3),
            p("PAP-005", "Bloco de notas adesivas 76 x 76 mm", "UN", "48201000", "Cadernos", "nenhum", 450, 3),
            p("PAP-006", "Papel sulfite A4 75 g/m² resma 500 folhas", "PC", "48025610", "Papéis", "nenhum", 2490, 3),
            p("PAP-007", "Papel cartão colorido A4 pacote 50 folhas", "PC", "48025610", "Papéis", "nenhum", 1590, 3),
            p("PAP-008", "Papel kraft 80 g/m² rolo 1 m", "M", "48042900", "Papéis", "nenhum", 120, 4),
            p("PAP-009", "Caneta esferográfica azul 1.0 mm caixa 50 un.", "CX", "96081000", "Escrita", "nenhum", 3290, 1),
            p("PAP-010", "Caneta esferográfica preta 1.0 mm caixa 50 un.", "CX", "96081000", "Escrita", "nenhum", 3290, 1),
            p("PAP-011", "Caneta gel 0.7 mm cores sortidas", "UN", "96081000", "Escrita", "nenhum", 390, 1),
            p("PAP-012", "Lápis grafite nº 2 caixa 12 un.", "CX", "96091000", "Escrita", "nenhum", 890, 1),
            p("PAP-013", "Lapiseira 0.7 mm", "UN", "96084000", "Escrita", "nenhum", 990, 5),
            p("PAP-014", "Grafite 0.7 mm HB tubo 12 un.", "UN", "96092000", "Escrita", "nenhum", 290, 5),
            p("PAP-015", "Marca-texto amarelo", "UN", "96082000", "Escrita", "nenhum", 290, 5),
            p("PAP-016", "Marcador para quadro branco azul", "UN", "96082000", "Escrita", "nenhum", 490, 6),
            p("PAP-017", "Corretivo em fita 5 mm x 6 m", "UN", "96089000", "Escrita", "nenhum", 590, 6),
            p("PAP-018", "Borracha branca macia", "UN", "40169200", "Escrita", "nenhum", 150, 6),
            p("PAP-019", "Apontador com depósito", "UN", "82141000", "Escrita", "nenhum", 290, 6),
            p("PAP-020", "Cola branca escolar 90 g", "UN", "35061090", "Colas e tintas", "lote", 250, 0),
            p("PAP-021", "Cola bastão 10 g", "UN", "35061090", "Colas e tintas", "lote", 190, 0),
            p("PAP-022", "Cola instantânea 3 g", "UN", "35061090", "Colas e tintas", "lote", 450, 4),
            p("PAP-023", "Tinta guache 6 cores 15 ml", "CX", "32131000", "Colas e tintas", "lote", 690, 4),
            p("PAP-024", "Tinta para carimbo azul 40 ml", "UN", "32151900", "Colas e tintas", "lote", 590, 5),
            p("PAP-025", "Refil de tinta para impressora preto 100 ml", "UN", "32151900", "Colas e tintas", "lote", 2490, 6),
            p("PAP-026", "Pasta polionda com elástico", "UN", "39261000", "Arquivo", "nenhum", 590, 3),
            p("PAP-027", "Pasta suspensa marmorizada", "UN", "48203000", "Arquivo", "nenhum", 290, 3),
            p("PAP-028", "Caixa arquivo morto de papelão", "UN", "48191000", "Arquivo", "nenhum", 450, 4),
            p("PAP-029", "Fichário universitário 4 argolas", "UN", "48203000", "Arquivo", "nenhum", 3990, 4),
            p("PAP-030", "Envelope pardo A4 pacote 10 un.", "PC", "48171000", "Arquivo", "nenhum", 790, 3),
            p("PAP-031", "Grampeador de mesa 26/6", "UN", "84729010", "Escritório", "nenhum", 2490, 2),
            p("PAP-032", "Grampo 26/6 caixa 5000 un.", "CX", "83052000", "Escritório", "nenhum", 590, 2),
            p("PAP-033", "Clipe niquelado 2/0 caixa 100 un.", "CX", "83059000", "Escritório", "nenhum", 350, 2),
            p("PAP-034", "Tesoura escolar ponta redonda", "UN", "82130000", "Escritório", "nenhum", 490, 2),
            p("PAP-035", "Fita adesiva transparente 45 mm x 45 m", "UN", "39191000", "Escritório", "nenhum", 590, 5),
            p("PAP-036", "Régua acrílica 30 cm", "UN", "90178010", "Escritório", "nenhum", 250, 5),
            p("PAP-037", "Calculadora de mesa 12 dígitos", "UN", "84701000", "Eletrônicos", "serie", 3490, 2),
            p("PAP-038", "Calculadora científica 240 funções", "UN", "84701000", "Eletrônicos", "serie", 6990, 2),
            p("PAP-039", "Plastificadora A4", "UN", "84798999", "Eletrônicos", "serie", 21990, 0),
            p("PAP-040", "Fragmentadora de papel 7 folhas", "UN", "84729099", "Eletrônicos", "serie", 34990, 0),
        ],
        fornecedores: &[
            f("Distribuidora Folha Branca Ltda", A, 3, "São Paulo", "SP"),
            f("Atacado Escolar Horizonte Ltda", A, 5, "Campinas", "SP"),
            f("Grafite e Companhia Comércio Ltda", A, 4, "Guarulhos", "SP"),
            f("Papéis do Vale Distribuidora Ltda", B, 7, "São José dos Campos", "SP"),
            f("Comercial Ponta Fina Ltda", B, 6, "Sorocaba", "SP"),
            f("Importadora Traço Firme Ltda", C, 10, "Santos", "SP"),
            f("Suprimentos Pena Azul Ltda", Bl, 8, "Jundiaí", "SP"),
            f("Eletrônicos Cálculo Certo Ltda", H, 12, "Curitiba", "PR"),
        ],
        clientes: &[
            ("Colégio Primeiros Passos Ltda", false),
            ("Escritório Contábil Balanço Certo Ltda", false),
            ("Escola de Idiomas Palavra Viva Ltda", false),
            ("Clínica Sorriso Fictício Ltda", false),
            ("Mariana Albuquerque Teixeira", true),
            ("Rafael Nogueira Prado", true),
        ],
        pessoas: &[
            pessoa("Helena Duarte Campos", "Diretora administrativa", "Diretoria", 0, Clt, Some("2016-02-01"), "1979-05-14"),
            pessoa("Marcos Vinícius Rocha", "Gerente de loja", "Operações", 0, Clt, Some("2018-07-09"), "1985-11-02"),
            pessoa("Juliana Pires Moreira", "Estoquista", "Estoque", 0, Clt, Some("2021-03-15"), "1996-08-21"),
            pessoa("Carla Mendes Fontana", "Analista de RH", "Recursos humanos", 0, Clt, Some("2019-10-01"), "1990-01-30"),
            pessoa("Diego Saraiva Lopes", "Assistente financeiro", "Financeiro", 0, Clt, Some("2022-05-02"), "1998-04-11"),
            pessoa("Patrícia Lemos Barros", "Vendedora", "Vendas", 1, Clt, Some("2020-01-13"), "1993-06-05"),
            pessoa("Thiago Antunes Reis", "Vendedor", "Vendas", 2, Clt, Some("2023-08-07"), "2000-12-19"),
            pessoa("Beatriz Cunha Vasconcelos", "Operadora de caixa", "Vendas", 1, Clt, Some("2021-11-22"), "1997-03-08"),
            pessoa("Lucas Ferraz Quintana", "Designer gráfico", "Marketing", 0, Pj, Some("2024-02-19"), "1994-09-27"),
            pessoa("Ana Clara Bastos", "Estagiária de vendas", "Vendas", 2, Estagio, None, "2005-07-16"),
        ],
    },
    EmpresaDemo {
        razao_social: "Ferragens Modelo Comércio Ltda",
        nome_fantasia: "Ferragens Modelo",
        raiz: "87654321",
        dominio: "ferragensmodelo.example",
        filiais: &["Depósito Norte"],
        produtos: &[
            p("FER-001", "Parafuso sextavado 1/4\" x 2\" caixa 100 un.", "CX", "73181500", "Fixação", "nenhum", 3290, 0),
            p("FER-002", "Parafuso para madeira 4,0 x 40 mm caixa 500 un.", "CX", "73181200", "Fixação", "nenhum", 2890, 0),
            p("FER-003", "Bucha de nylon 8 mm pacote 100 un.", "PC", "39269090", "Fixação", "nenhum", 1290, 0),
            p("FER-004", "Prego com cabeça 17 x 27", "KG", "73170090", "Fixação", "nenhum", 1890, 3),
            p("FER-005", "Arruela lisa 1/4\" pacote 100 un.", "PC", "73182200", "Fixação", "nenhum", 890, 3),
            p("FER-006", "Porca sextavada 1/4\" pacote 100 un.", "PC", "73181600", "Fixação", "nenhum", 990, 3),
            p("FER-007", "Martelo unha 27 mm cabo de madeira", "UN", "82052000", "Ferramentas manuais", "nenhum", 2990, 1),
            p("FER-008", "Chave de fenda 1/4\" x 6\"", "UN", "82054000", "Ferramentas manuais", "nenhum", 890, 1),
            p("FER-009", "Chave Phillips 1/4\" x 6\"", "UN", "82054000", "Ferramentas manuais", "nenhum", 890, 1),
            p("FER-010", "Alicate universal 8\"", "UN", "82032090", "Ferramentas manuais", "nenhum", 3490, 1),
            p("FER-011", "Trena 5 m com trava", "UN", "90178010", "Ferramentas manuais", "nenhum", 1990, 5),
            p("FER-012", "Nível de alumínio 40 cm", "UN", "90158090", "Ferramentas manuais", "nenhum", 2490, 5),
            p("FER-013", "Serrote 22\"", "UN", "82021000", "Ferramentas manuais", "nenhum", 3990, 5),
            p("FER-014", "Jogo de chaves combinadas 8 peças", "CX", "82041100", "Ferramentas manuais", "nenhum", 8990, 1),
            p("FER-015", "Fio flexível 2,5 mm²", "M", "85444900", "Elétrica", "nenhum", 290, 2),
            p("FER-016", "Tomada 2P+T 10 A", "UN", "85366910", "Elétrica", "nenhum", 990, 2),
            p("FER-017", "Interruptor simples", "UN", "85365090", "Elétrica", "nenhum", 790, 2),
            p("FER-018", "Fita isolante 19 mm x 20 m", "UN", "39199000", "Elétrica", "nenhum", 590, 2),
            p("FER-019", "Lâmpada LED bulbo 9 W", "UN", "85395200", "Elétrica", "nenhum", 790, 6),
            p("FER-020", "Disjuntor monopolar 20 A", "UN", "85362000", "Elétrica", "nenhum", 1290, 6),
            p("FER-021", "Cano PVC soldável 25 mm", "M", "39172300", "Hidráulica", "nenhum", 690, 4),
            p("FER-022", "Joelho PVC 90° 25 mm", "UN", "39174000", "Hidráulica", "nenhum", 120, 4),
            p("FER-023", "Registro de gaveta 3/4\"", "UN", "84818099", "Hidráulica", "nenhum", 3990, 4),
            p("FER-024", "Fita veda-rosca 18 mm x 25 m", "UN", "39191000", "Hidráulica", "nenhum", 390, 4),
            p("FER-025", "Cola para PVC 175 g", "UN", "35069190", "Químicos", "lote", 1290, 0),
            p("FER-026", "Silicone acético incolor 280 g", "UN", "32149000", "Químicos", "lote", 1690, 0),
            p("FER-027", "Tinta esmalte sintético branco 900 ml", "UN", "32089010", "Químicos", "lote", 3290, 3),
            p("FER-028", "Thinner 900 ml", "UN", "38140000", "Químicos", "lote", 1890, 6),
            p("FER-029", "Adesivo epóxi 2 componentes 23 g", "UN", "35069110", "Químicos", "lote", 1490, 5),
            p("FER-030", "Massa plástica 400 g", "UN", "32149000", "Químicos", "lote", 1190, 5),
            p("FER-031", "Lixa d'água grão 220", "UN", "68052000", "Abrasivos", "nenhum", 190, 3),
            p("FER-032", "Disco de corte 4 1/2\" para metal", "UN", "68042211", "Abrasivos", "nenhum", 490, 3),
            p("FER-033", "Furadeira de impacto 650 W", "UN", "84672100", "Ferramentas elétricas", "serie", 21990, 1),
            p("FER-034", "Parafusadeira a bateria 12 V", "UN", "84672100", "Ferramentas elétricas", "serie", 27990, 1),
            p("FER-035", "Esmerilhadeira angular 4 1/2\" 850 W", "UN", "84672900", "Ferramentas elétricas", "serie", 25990, 2),
            p("FER-036", "Serra tico-tico 500 W", "UN", "84672900", "Ferramentas elétricas", "serie", 23990, 2),
        ],
        fornecedores: &[
            f("Metalúrgica Rosca Fina Ltda", A, 4, "São Bernardo do Campo", "SP"),
            f("Ferramentas Bom Aperto Ltda", A, 6, "Joinville", "SC"),
            f("Elétrica Corrente Contínua Ltda", A, 5, "São Paulo", "SP"),
            f("Distribuidora Prumo Certo Ltda", B, 7, "Osasco", "SP"),
            f("Hidráulica Água Mansa Ltda", B, 8, "Ribeirão Preto", "SP"),
            f("Comercial Esquadro Ltda", C, 10, "Mogi das Cruzes", "SP"),
            f("Química Liga Forte Ltda", Bl, 9, "Diadema", "SP"),
            f("Importadora Torque Alto Ltda", H, 15, "Itajaí", "SC"),
        ],
        clientes: &[
            ("Construtora Alicerce Fictício Ltda", false),
            ("Condomínio Edifício Jardim Exemplo", false),
            ("Oficina Mecânica Engrenagem Ltda", false),
            ("Marcenaria Veio da Madeira Ltda", false),
            ("Roberto Siqueira Matos", true),
            ("Fernanda Oliveira Castro", true),
        ],
        pessoas: &[
            pessoa("Paulo Henrique Andrade", "Sócio-administrador", "Diretoria", 0, Clt, Some("2014-09-01"), "1972-03-22"),
            pessoa("Renata Figueiredo Lima", "Gerente comercial", "Comercial", 0, Clt, Some("2017-04-03"), "1983-10-09"),
            pessoa("Eduardo Brandão Silva", "Almoxarife", "Estoque", 1, Clt, Some("2020-06-15"), "1991-02-17"),
            pessoa("Simone Araújo Peixoto", "Assistente de departamento pessoal", "Recursos humanos", 0, Clt, Some("2019-01-07"), "1988-07-25"),
            pessoa("Gustavo Tavares Neves", "Contador", "Financeiro", 0, Pj, Some("2021-09-13"), "1986-12-03"),
            pessoa("Wesley Carvalho Pinto", "Vendedor de balcão", "Vendas", 0, Clt, Some("2018-11-05"), "1995-05-29"),
            pessoa("Larissa Moura Fonseca", "Auxiliar de estoque", "Estoque", 1, Clt, Some("2022-03-21"), "1999-08-14"),
            pessoa("Igor Batista Ramos", "Motorista entregador", "Logística", 1, Clt, Some("2023-01-16"), "1990-11-01"),
            pessoa("Natália Rezende Couto", "Vendedora de balcão", "Vendas", 0, Clt, Some("2024-06-03"), "2001-04-06"),
            pessoa("Caio Monteiro Leal", "Aprendiz administrativo", "Administrativo", 0, Estagio, None, "2007-01-23"),
        ],
    },
];
