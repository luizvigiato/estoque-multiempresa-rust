//! Calculo das permissoes efetivas a partir das atribuicoes do usuario.
use std::collections::HashSet;

use dominio::permissoes::Permissao;
use sqlx::PgConnection;
use uuid::Uuid;

pub struct AtribuicaoCarregada {
    pub filial_id: Option<Uuid>,
    pub permissoes: Vec<Permissao>,
}

type Linha = (Option<Uuid>, Option<String>, String, Vec<String>);

/// Atribuicao com nomes, para `/auth/eu`.
pub struct AtribuicaoDetalhada {
    pub filial_nome: Option<String>,
    pub perfil: String,
    pub carregada: AtribuicaoCarregada,
}

/// Le as atribuicoes do usuario (dentro de transacao tenant); permissoes
/// desconhecidas no banco sao ignoradas com `warn`.
pub async fn carregar_atribuicoes(
    conn: &mut PgConnection,
    usuario_id: Uuid,
) -> Result<Vec<AtribuicaoDetalhada>, sqlx::Error> {
    let linhas: Vec<Linha> = sqlx::query_as(
        "SELECT a.filial_id, f.nome, p.nome, \
                coalesce(array_agg(pp.permissao) FILTER (WHERE pp.permissao IS NOT NULL), '{}') \
         FROM atribuicao a \
         JOIN perfil p ON p.id = a.perfil_id \
         LEFT JOIN filial f ON f.id = a.filial_id \
         LEFT JOIN perfil_permissao pp ON pp.perfil_id = p.id \
         WHERE a.usuario_id = $1 \
         GROUP BY a.id, f.nome, p.nome \
         ORDER BY a.id",
    )
    .bind(usuario_id)
    .fetch_all(conn)
    .await?;
    Ok(linhas
        .into_iter()
        .map(|(filial_id, filial_nome, perfil, textos)| {
            let permissoes = textos
                .iter()
                .filter_map(|t| {
                    t.parse::<Permissao>()
                        .inspect_err(|e| tracing::warn!("{e}"))
                        .ok()
                })
                .collect();
            AtribuicaoDetalhada {
                filial_nome,
                perfil,
                carregada: AtribuicaoCarregada {
                    filial_id,
                    permissoes,
                },
            }
        })
        .collect())
}

/// Globais (`filial_id` nulo) mais as da filial ativa, se houver.
#[must_use]
pub fn permissoes_efetivas(
    atribuicoes: &[AtribuicaoCarregada],
    filial_ativa: Option<Uuid>,
) -> HashSet<Permissao> {
    atribuicoes
        .iter()
        .filter(|a| a.filial_id.is_none() || a.filial_id == filial_ativa)
        .flat_map(|a| a.permissoes.iter().copied())
        .collect()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn globais_mais_da_filial_ativa() {
        let (x, y) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let a = [
            AtribuicaoCarregada {
                filial_id: None,
                permissoes: vec![Permissao::ProdutoVer],
            },
            AtribuicaoCarregada {
                filial_id: Some(x),
                permissoes: vec![Permissao::EstoqueAjustar],
            },
        ];
        assert_eq!(permissoes_efetivas(&a, None).len(), 1);
        assert!(permissoes_efetivas(&a, Some(x)).contains(&Permissao::EstoqueAjustar));
        assert!(!permissoes_efetivas(&a, Some(y)).contains(&Permissao::EstoqueAjustar));
        assert!(permissoes_efetivas(&a, Some(y)).contains(&Permissao::ProdutoVer));
    }
}
