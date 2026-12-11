//! Permissoes granulares e perfis padrao.
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

macro_rules! permissoes {
    ($($v:ident = $s:literal),+ $(,)?) => {
        /// Permissao serializada como texto pontuado (ex.: `estoque.ajustar`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Permissao { $($v),+ }

        impl Permissao {
            #[must_use]
            pub fn todas() -> &'static [Permissao] { &[$(Permissao::$v),+] }

            #[must_use]
            pub fn as_str(self) -> &'static str {
                match self { $(Permissao::$v => $s),+ }
            }
        }

        impl FromStr for Permissao {
            type Err = String;
            fn from_str(s: &str) -> Result<Self, String> {
                match s { $($s => Ok(Permissao::$v),)+ _ => Err(format!("permissao desconhecida: {s}")) }
            }
        }
    };
}

permissoes! {
    EmpresaEditar = "empresa.editar",
    UsuarioGerenciar = "usuario.gerenciar",
    AuditoriaVer = "auditoria.ver",
    ProdutoVer = "produto.ver",
    ProdutoEditar = "produto.editar",
    EstoqueEntrada = "estoque.entrada",
    EstoqueSaida = "estoque.saida",
    EstoqueAjustar = "estoque.ajustar",
    EstoqueTransferir = "estoque.transferir",
    FornecedorVer = "fornecedor.ver",
    FornecedorEditar = "fornecedor.editar",
    FornecedorBloquear = "fornecedor.bloquear",
    RhVer = "rh.ver",
    RhEditar = "rh.editar",
    RhDadosSensiveis = "rh.dados_sensiveis",
    RelatorioVer = "relatorio.ver",
}

impl Serialize for Permissao {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Permissao {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[must_use]
pub fn perfis_padrao() -> Vec<(&'static str, Vec<Permissao>)> {
    use Permissao::{
        EmpresaEditar, EstoqueEntrada, EstoqueSaida, EstoqueTransferir, FornecedorVer, ProdutoVer,
        RelatorioVer, RhDadosSensiveis, RhEditar, RhVer, UsuarioGerenciar,
    };
    let todas = Permissao::todas().to_vec();
    let gerente = todas
        .iter()
        .copied()
        .filter(|p| ![EmpresaEditar, UsuarioGerenciar, RhDadosSensiveis].contains(p))
        .collect();
    vec![
        ("Administrador", todas),
        ("Gerente", gerente),
        (
            "Estoquista",
            vec![
                ProdutoVer,
                EstoqueEntrada,
                EstoqueSaida,
                EstoqueTransferir,
                FornecedorVer,
            ],
        ),
        ("RH", vec![RhVer, RhEditar, RhDadosSensiveis]),
        ("Consulta", vec![ProdutoVer, FornecedorVer, RelatorioVer]),
    ]
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn perfis_padrao_validos() {
        let perfis = perfis_padrao();
        for (_, ps) in &perfis {
            assert!(ps.iter().all(|p| Permissao::todas().contains(p)));
        }
        assert_eq!(perfis[0].1.len(), Permissao::todas().len());
        assert_eq!(perfis[1].1.len(), Permissao::todas().len() - 3);
    }

    #[test]
    fn serde_como_string_pontuada() {
        for p in Permissao::todas() {
            let j = serde_json::to_string(p).unwrap();
            assert_eq!(j, format!("\"{}\"", p.as_str()));
            assert_eq!(serde_json::from_str::<Permissao>(&j).unwrap(), *p);
        }
        assert!("x.y".parse::<Permissao>().is_err());
    }
}
