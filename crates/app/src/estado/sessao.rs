use dominio::{auth::RespostaEu, cadastros::FilialSaida, permissoes::Permissao};
use std::collections::{BTreeSet, HashSet};
use uuid::Uuid;

/// Chave de traducao do rotulo de "sem filial" (a UI mapeia via `@tr`).
pub const TODAS_AS_FILIAIS: &str = "TODAS_AS_FILIAIS";

#[derive(Clone)]
pub struct Sessao {
    pub token: String,
    pub eu: RespostaEu,
    pub filial_ativa: Option<Uuid>,
}

/// Sem o token: nao vaza credencial em logs.
impl std::fmt::Debug for Sessao {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sessao")
            .field("eu", &self.eu)
            .field("filial_ativa", &self.filial_ativa)
            .finish_non_exhaustive()
    }
}

impl Sessao {
    /// Permissoes das atribuicoes globais (`filial_id` None).
    #[must_use]
    pub fn permissoes_globais(&self) -> HashSet<Permissao> {
        self.eu
            .atribuicoes
            .iter()
            .filter(|a| a.filial_id.is_none())
            .flat_map(|a| a.permissoes.iter().copied())
            .collect()
    }

    /// Globais mais as da filial ativa (mesma regra da API).
    #[must_use]
    pub fn permissoes(&self) -> HashSet<Permissao> {
        let mut p = self.permissoes_globais();
        if let Some(f) = self.filial_ativa {
            p.extend(
                self.eu
                    .atribuicoes
                    .iter()
                    .filter(|a| a.filial_id == Some(f))
                    .flat_map(|a| a.permissoes.iter().copied()),
            );
        }
        p
    }

    /// Com atribuicao global, `(None, TODAS_AS_FILIAIS)` vem primeiro; depois as filiais por nome.
    #[must_use]
    pub fn filiais_disponiveis(&self) -> Vec<(Option<Uuid>, String)> {
        let mut v = Vec::new();
        if self.eu.atribuicoes.iter().any(|a| a.filial_id.is_none()) {
            v.push((None, TODAS_AS_FILIAIS.to_owned()));
        }
        let filiais: BTreeSet<(String, Uuid)> = self
            .eu
            .atribuicoes
            .iter()
            .filter_map(|a| Some((a.filial_nome.clone()?, a.filial_id?)))
            .collect();
        v.extend(filiais.into_iter().map(|(n, id)| (Some(id), n)));
        v
    }

    /// Reflete no seletor uma filial salva: novo nome; inativa sai das atribuicoes usaveis.
    /// Se era a ativa e saiu, troca como `garantir_filial_ativa`; devolve se trocou.
    pub fn aplicar_filial(&mut self, f: &FilialSaida) -> bool {
        self.eu
            .atribuicoes
            .retain(|a| f.ativa || a.filial_id != Some(f.id));
        for a in &mut self.eu.atribuicoes {
            if a.filial_id == Some(f.id) {
                a.filial_nome = Some(f.nome.clone());
            }
        }
        self.garantir_filial_ativa()
    }

    /// Se a filial ativa nao esta mais disponivel, usa "Todas" (global) ou a primeira; devolve se trocou.
    pub fn garantir_filial_ativa(&mut self) -> bool {
        let disponiveis = self.filiais_disponiveis();
        if disponiveis.iter().any(|(id, _)| *id == self.filial_ativa) {
            return false;
        }
        self.filial_ativa = disponiveis.first().and_then(|f| f.0);
        true
    }
}
