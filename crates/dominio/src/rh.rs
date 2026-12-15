//! RH: colaboradores, situacao, ferias e dados sensiveis (LGPD) — funcoes puras.
use chrono::{DateTime, Days, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::documentos::Cpf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TipoContrato {
    Clt,
    Pj,
    Estagio,
    Temporario,
}

/// Gravadas: `ativo`, `afastado`, `desligado`. `ferias` so existe na leitura.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SituacaoColaborador {
    Ativo,
    Afastado,
    Ferias,
    Desligado,
}

/// `Ferias` quando a situacao gravada e `Ativo` e `hoje` cai num dos periodos
/// (inclusivos, ja sem os cancelados); senao a gravada.
#[must_use]
pub fn situacao_efetiva(
    gravada: SituacaoColaborador,
    hoje: NaiveDate,
    ferias: &[(NaiveDate, NaiveDate)],
) -> SituacaoColaborador {
    if gravada == SituacaoColaborador::Ativo && ferias.iter().any(|&(i, f)| i <= hoje && hoje <= f)
    {
        SituacaoColaborador::Ferias
    } else {
        gravada
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Endereco {
    pub logradouro: String,
    pub numero: String,
    pub complemento: Option<String>,
    pub bairro: String,
    pub cidade: String,
    /// 2 letras, ex.: "SP".
    pub uf: String,
    /// 8 digitos, sem pontuacao.
    pub cep: String,
}

impl Endereco {
    /// Erro = nome do campo (`endereco.<campo>`).
    pub fn validar(&self) -> Result<(), &'static str> {
        for (v, campo) in [
            (&self.logradouro, "endereco.logradouro"),
            (&self.numero, "endereco.numero"),
            (&self.bairro, "endereco.bairro"),
            (&self.cidade, "endereco.cidade"),
        ] {
            if v.trim().is_empty() || v.chars().count() > 200 {
                return Err(campo);
            }
        }
        if self.uf.len() != 2 || !self.uf.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Err("endereco.uf");
        }
        if self.cep.len() != 8 || !self.cep.bytes().all(|b| b.is_ascii_digit()) {
            return Err("endereco.cep");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ColaboradorEntrada {
    pub nome: String,
    /// Obrigatorio ao criar. No `PUT`, ausente = mantem; presente exige `rh.dados_sensiveis`.
    pub cpf: Option<String>,
    pub nascimento: Option<NaiveDate>,
    pub email: Option<String>,
    pub telefone: Option<String>,
    pub endereco: Option<Endereco>,
    pub cargo: String,
    pub setor: Option<String>,
    /// Filial de lotacao; `null` = sem lotacao.
    pub filial_id: Option<Uuid>,
    pub tipo_contrato: TipoContrato,
    pub admissao: NaiveDate,
}

impl ColaboradorEntrada {
    /// Erro = nome do campo invalido.
    pub fn validar(&self, hoje: NaiveDate) -> Result<(), &'static str> {
        if !(1..=200).contains(&self.nome.trim().chars().count()) {
            return Err("nome");
        }
        if let Some(c) = &self.cpf {
            Cpf::parse(c).map_err(|_| "cpf")?;
        }
        if self.nascimento.is_some_and(|n| n >= self.admissao) {
            return Err("nascimento");
        }
        if self
            .email
            .as_deref()
            .is_some_and(|e| !e.contains('@') || e.chars().count() > 200)
        {
            return Err("email");
        }
        if self
            .telefone
            .as_deref()
            .is_some_and(|t| t.chars().count() > 30)
        {
            return Err("telefone");
        }
        if let Some(e) = &self.endereco {
            e.validar()?;
        }
        if !(1..=200).contains(&self.cargo.trim().chars().count()) {
            return Err("cargo");
        }
        if self
            .setor
            .as_deref()
            .is_some_and(|s| s.chars().count() > 200)
        {
            return Err("setor");
        }
        if hoje
            .checked_add_days(Days::new(90))
            .is_some_and(|max| self.admissao > max)
        {
            return Err("admissao");
        }
        Ok(())
    }
}

/// Alteracao de dados sensiveis (exige `rh.dados_sensiveis`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SensiveisEntrada {
    pub rg: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub salario: Option<Decimal>,
    pub banco: Option<String>,
    pub agencia: Option<String>,
    pub conta: Option<String>,
    pub pix: Option<String>,
}

/// Leitura de dados sensiveis (auditada como `ver_sensivel`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SensiveisSaida {
    /// CPF completo, so digitos.
    pub cpf: String,
    pub rg: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub salario: Option<Decimal>,
    pub banco: Option<String>,
    pub agencia: Option<String>,
    pub conta: Option<String>,
    pub pix: Option<String>,
}

/// Nomes dos campos que mudaram: a auditoria guarda so isso, nunca os valores.
#[must_use]
pub fn campos_alterados(antes: &SensiveisSaida, depois: &SensiveisSaida) -> Vec<&'static str> {
    [
        ("cpf", antes.cpf != depois.cpf),
        ("rg", antes.rg != depois.rg),
        ("salario", antes.salario != depois.salario),
        ("banco", antes.banco != depois.banco),
        ("agencia", antes.agencia != depois.agencia),
        ("conta", antes.conta != depois.conta),
        ("pix", antes.pix != depois.pix),
    ]
    .into_iter()
    .filter_map(|(campo, mudou)| mudou.then_some(campo))
    .collect()
}

/// Sem nenhum campo sensivel: CPF so mascarado.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ColaboradorSaida {
    pub id: Uuid,
    pub nome: String,
    /// Ex.: "***.982.247-**".
    pub cpf_mascarado: String,
    pub nascimento: Option<NaiveDate>,
    pub email: Option<String>,
    pub telefone: Option<String>,
    pub endereco: Option<Endereco>,
    /// `cargo`, `tipo_contrato` e `admissao` nulos: colaborador minimo (criado junto com
    /// o usuario), cadastro ainda nao completado.
    pub cargo: Option<String>,
    pub setor: Option<String>,
    pub filial_id: Option<Uuid>,
    pub filial_nome: Option<String>,
    pub tipo_contrato: Option<TipoContrato>,
    pub admissao: Option<NaiveDate>,
    pub desligamento: Option<NaiveDate>,
    /// Situacao efetiva (pode ser `ferias`).
    pub situacao: SituacaoColaborador,
    pub usuario_id: Option<Uuid>,
}

/// Filtro de `GET /colaboradores`; `busca` casa o nome ou o CPF exato.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema, utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct FiltroColaboradores {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub busca: Option<String>,
    /// Situacao efetiva (`ferias` inclusive).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub situacao: Option<SituacaoColaborador>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filial_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SituacaoColaboradorEntrada {
    /// `ativo`, `afastado` ou `desligado` (`ferias` e derivada, nao se grava).
    pub situacao: SituacaoColaborador,
    /// Obrigatoria (e so aceita) com `desligado`.
    pub data_desligamento: Option<NaiveDate>,
}

impl SituacaoColaboradorEntrada {
    /// Erro = nome do campo. A comparacao com a admissao fica com quem tem o colaborador.
    pub fn validar(&self) -> Result<(), &'static str> {
        match (self.situacao, self.data_desligamento) {
            (SituacaoColaborador::Ferias, _) => Err("situacao"),
            (SituacaoColaborador::Desligado, None)
            | (SituacaoColaborador::Ativo | SituacaoColaborador::Afastado, Some(_)) => {
                Err("data_desligamento")
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TipoFerias {
    Integral,
    Fracionada,
    Coletiva,
    AbonoPecuniario,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FeriasEntrada {
    pub tipo: TipoFerias,
    pub inicio: NaiveDate,
    /// Inclusivo.
    pub fim: NaiveDate,
    pub observacao: Option<String>,
}

impl FeriasEntrada {
    /// Dias do periodo (`fim - inicio + 1`, 1-30; abono ate 10), ou o campo invalido.
    pub fn validar(&self) -> Result<i32, &'static str> {
        if self.fim < self.inicio {
            return Err("fim");
        }
        let dias = (self.fim - self.inicio).num_days() + 1;
        let max = if self.tipo == TipoFerias::AbonoPecuniario {
            10
        } else {
            30
        };
        if dias > max {
            return Err("fim");
        }
        if self
            .observacao
            .as_deref()
            .is_some_and(|o| o.chars().count() > 1000)
        {
            return Err("observacao");
        }
        // dias <= 30: cabe em i32.
        Ok(i32::try_from(dias).unwrap_or(i32::MAX))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FeriasSaida {
    pub id: Uuid,
    pub tipo: TipoFerias,
    pub inicio: NaiveDate,
    pub fim: NaiveDate,
    pub dias: i32,
    pub observacao: Option<String>,
    pub cancelada_em: Option<DateTime<Utc>>,
    pub motivo_cancelamento: Option<String>,
    pub registrado_por_email: String,
    pub criado_em: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CancelamentoEntrada {
    /// Obrigatorio, ate 500 caracteres.
    pub motivo: String,
}

/// De onde vem o colaborador de um usuario novo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrigemColaborador {
    Existente(Uuid),
    Novo { nome: String, cpf: String },
}

#[cfg(test)]
mod testes {
    use super::*;
    use rust_decimal_macros::dec;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn ferias_derivada() {
        let periodo = [(d("2026-12-01"), d("2026-12-20"))];
        let hoje = d("2026-12-15");
        assert_eq!(
            situacao_efetiva(SituacaoColaborador::Ativo, hoje, &periodo),
            SituacaoColaborador::Ferias
        );
        assert_eq!(
            situacao_efetiva(SituacaoColaborador::Afastado, hoje, &periodo),
            SituacaoColaborador::Afastado
        );
        assert_eq!(
            situacao_efetiva(
                SituacaoColaborador::Ativo,
                hoje,
                &[(d("2026-12-01"), d("2026-12-14"))]
            ),
            SituacaoColaborador::Ativo
        );
        // Bordas inclusivas.
        assert_eq!(
            situacao_efetiva(SituacaoColaborador::Ativo, hoje, &[(hoje, hoje)]),
            SituacaoColaborador::Ferias
        );
        assert_eq!(
            situacao_efetiva(SituacaoColaborador::Ativo, hoje, &[]),
            SituacaoColaborador::Ativo
        );
    }

    fn ferias(tipo: TipoFerias, inicio: &str, fim: &str) -> FeriasEntrada {
        FeriasEntrada {
            tipo,
            inicio: d(inicio),
            fim: d(fim),
            observacao: None,
        }
    }

    #[test]
    fn ferias_dias() {
        use TipoFerias::{AbonoPecuniario, Integral};
        assert_eq!(
            ferias(Integral, "2026-01-01", "2026-01-30").validar(),
            Ok(30)
        );
        assert_eq!(
            ferias(Integral, "2026-01-01", "2026-01-01").validar(),
            Ok(1)
        );
        assert_eq!(
            ferias(Integral, "2026-01-02", "2026-01-01").validar(),
            Err("fim")
        );
        assert_eq!(
            ferias(Integral, "2026-01-01", "2026-01-31").validar(),
            Err("fim")
        );
        assert_eq!(
            ferias(AbonoPecuniario, "2026-01-01", "2026-01-10").validar(),
            Ok(10)
        );
        assert_eq!(
            ferias(AbonoPecuniario, "2026-01-01", "2026-01-11").validar(),
            Err("fim")
        );
        let mut f = ferias(Integral, "2026-01-01", "2026-01-10");
        f.observacao = Some("x".repeat(1001));
        assert_eq!(f.validar(), Err("observacao"));
    }

    fn colaborador() -> ColaboradorEntrada {
        ColaboradorEntrada {
            nome: "Ana".into(),
            cpf: Some("529.982.247-25".into()),
            nascimento: Some(d("1990-05-01")),
            email: Some("ana@x.com".into()),
            telefone: None,
            endereco: Some(Endereco {
                logradouro: "Rua A".into(),
                numero: "10".into(),
                complemento: None,
                bairro: "Centro".into(),
                cidade: "Campinas".into(),
                uf: "SP".into(),
                cep: "13010000".into(),
            }),
            cargo: "Estoquista".into(),
            setor: None,
            filial_id: None,
            tipo_contrato: TipoContrato::Clt,
            admissao: d("2026-12-01"),
        }
    }

    #[test]
    fn colaborador_validar() {
        let hoje = d("2026-12-15");
        assert_eq!(colaborador().validar(hoje), Ok(()));
        let mut c = colaborador();
        c.cpf = Some("529.982.247-24".into());
        assert_eq!(c.validar(hoje), Err("cpf"));
        let mut c = colaborador();
        c.nascimento = Some(d("2026-12-02"));
        assert_eq!(c.validar(hoje), Err("nascimento"));
        let mut c = colaborador();
        c.nome = "  ".into();
        assert_eq!(c.validar(hoje), Err("nome"));
        let mut c = colaborador();
        c.admissao = d("2027-03-15"); // hoje + 90
        assert_eq!(c.validar(hoje), Ok(()));
        c.admissao = d("2027-03-16");
        assert_eq!(c.validar(hoje), Err("admissao"));
        let mut c = colaborador();
        c.endereco.as_mut().unwrap().cep = "1301000".into();
        assert_eq!(c.validar(hoje), Err("endereco.cep"));
        let mut c = colaborador();
        c.endereco.as_mut().unwrap().uf = "S1".into();
        assert_eq!(c.validar(hoje), Err("endereco.uf"));
    }

    #[test]
    fn campos_alterados_lista() {
        let antes = SensiveisSaida {
            cpf: "52998224725".into(),
            rg: Some("123".into()),
            salario: Some(dec!(3000.00)),
            banco: None,
            agencia: None,
            conta: None,
            pix: None,
        };
        let mut depois = antes.clone();
        assert_eq!(campos_alterados(&antes, &depois), [""; 0]);
        depois.salario = Some(dec!(3500.00));
        assert_eq!(campos_alterados(&antes, &depois), ["salario"]);
        depois.pix = Some("ana@x.com".into());
        assert_eq!(campos_alterados(&antes, &depois), ["salario", "pix"]);
    }

    #[test]
    fn situacao_entrada_rejeita_ferias() {
        use SituacaoColaborador::{Ativo, Desligado, Ferias};
        let e = |situacao, data_desligamento| SituacaoColaboradorEntrada {
            situacao,
            data_desligamento,
        };
        assert_eq!(e(Ferias, None).validar(), Err("situacao"));
        assert_eq!(e(Desligado, None).validar(), Err("data_desligamento"));
        assert_eq!(e(Desligado, Some(d("2026-12-15"))).validar(), Ok(()));
        assert_eq!(
            e(Ativo, Some(d("2026-12-15"))).validar(),
            Err("data_desligamento")
        );
        assert_eq!(e(Ativo, None).validar(), Ok(()));
    }

    #[test]
    fn usuario_origem() {
        use crate::cadastros::UsuarioEntrada;
        let id = Uuid::from_u128(7);
        let u = |colaborador_id, nome: Option<&str>, cpf: Option<&str>| UsuarioEntrada {
            nome: nome.map(Into::into),
            cpf: cpf.map(Into::into),
            colaborador_id,
            email: "a@x.com".into(),
            senha: "0123456789".into(),
            atribuicoes: vec![],
        };
        assert_eq!(
            u(Some(id), None, None).origem(),
            Ok(OrigemColaborador::Existente(id))
        );
        assert_eq!(
            u(None, Some("Ana"), Some("52998224725")).origem(),
            Ok(OrigemColaborador::Novo {
                nome: "Ana".into(),
                cpf: "52998224725".into()
            })
        );
        assert_eq!(
            u(Some(id), Some("Ana"), Some("52998224725")).origem(),
            Err("colaborador_id")
        );
        assert_eq!(
            u(Some(id), None, Some("52998224725")).origem(),
            Err("colaborador_id")
        );
        assert_eq!(u(None, None, None).origem(), Err("nome"));
        assert_eq!(u(None, Some("Ana"), None).origem(), Err("cpf"));
        // JSON sem os campos opcionais.
        let j: UsuarioEntrada = serde_json::from_value(serde_json::json!({
            "colaborador_id": id, "email": "a@x.com", "senha": "0123456789", "atribuicoes": []
        }))
        .unwrap();
        assert_eq!(j.origem(), Ok(OrigemColaborador::Existente(id)));
    }

    #[test]
    fn contrato_snake_case() {
        let j = |v: serde_json::Value| v.to_string();
        assert_eq!(
            j(serde_json::json!(TipoFerias::AbonoPecuniario)),
            "\"abono_pecuniario\""
        );
        assert_eq!(
            j(serde_json::json!(TipoContrato::Temporario)),
            "\"temporario\""
        );
        assert_eq!(
            j(serde_json::json!(SituacaoColaborador::Desligado)),
            "\"desligado\""
        );
        assert!(serde_json::from_str::<TipoContrato>("\"estagio\"").is_ok());
    }
}
