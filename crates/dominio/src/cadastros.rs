//! DTOs de cadastro de empresa e filiais.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::permissoes::Permissao;
use crate::rh::OrigemColaborador;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmpresaSaida {
    pub id: Uuid,
    pub razao_social: String,
    pub nome_fantasia: String,
    pub cnpj: String,
    pub inscricao_estadual: Option<String>,
    /// `simples`, `presumido` ou `real`.
    pub regime_tributario: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub endereco: Value,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub contatos: Value,
    pub criado_em: DateTime<Utc>,
}

/// Substitui todos os campos editaveis (`id`, `cnpj` e `criado_em` sao imutaveis).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmpresaEntrada {
    pub razao_social: String,
    pub nome_fantasia: String,
    pub inscricao_estadual: Option<String>,
    /// `simples`, `presumido` ou `real`.
    pub regime_tributario: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub endereco: Value,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub contatos: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FilialEntrada {
    pub nome: String,
    /// Mesma raiz (8 primeiros digitos) do CNPJ da matriz.
    pub cnpj: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub endereco: Value,
}

/// Edicao de filial: o CNPJ e imutavel e a matriz nao pode ser desativada.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FilialAtualizacao {
    pub nome: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub endereco: Value,
    pub ativa: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FilialSaida {
    pub id: Uuid,
    pub nome: String,
    pub cnpj: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub endereco: Value,
    pub matriz: bool,
    pub ativa: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PerfilEntrada {
    pub nome: String,
    /// Texto pontuado, ex.: `produto.ver`.
    pub permissoes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PerfilSaida {
    pub id: Uuid,
    pub nome: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub permissoes: Vec<Permissao>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AtribuicaoEntrada {
    /// `null` = todas as filiais.
    pub filial_id: Option<Uuid>,
    pub perfil_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AtribuicoesEntrada {
    pub atribuicoes: Vec<AtribuicaoEntrada>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AtribuicaoSaida {
    pub filial_id: Option<Uuid>,
    pub perfil_id: Uuid,
    pub perfil_nome: String,
}

/// Sem `Debug` de proposito: carrega a senha em texto.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UsuarioEntrada {
    /// Com `cpf`, cria um colaborador minimo. Exclusivo com `colaborador_id`.
    pub nome: Option<String>,
    pub cpf: Option<String>,
    /// Colaborador ja cadastrado (sem usuario, nao desligado).
    pub colaborador_id: Option<Uuid>,
    pub email: String,
    /// Minimo de 10 caracteres.
    pub senha: String,
    pub atribuicoes: Vec<AtribuicaoEntrada>,
}

impl UsuarioEntrada {
    /// `colaborador_id` ou `nome`+`cpf`, nunca os dois. Erro = nome do campo.
    pub fn origem(&self) -> Result<OrigemColaborador, &'static str> {
        match (self.colaborador_id, &self.nome, &self.cpf) {
            (Some(_), Some(_), _) | (Some(_), _, Some(_)) => Err("colaborador_id"),
            (Some(id), None, None) => Ok(OrigemColaborador::Existente(id)),
            (None, None, _) => Err("nome"),
            (None, _, None) => Err("cpf"),
            (None, Some(nome), Some(cpf)) => Ok(OrigemColaborador::Novo {
                nome: nome.clone(),
                cpf: cpf.clone(),
            }),
        }
    }
}

/// Nunca inclui senha nem hash.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UsuarioSaida {
    pub id: Uuid,
    pub nome: String,
    pub email: String,
    pub ativo: bool,
    pub atribuicoes: Vec<AtribuicaoSaida>,
    /// 2FA TOTP ativo (o administrador pode remover).
    #[serde(default)]
    pub dois_fatores: bool,
}
