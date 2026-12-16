//! `GET /painel`: contagens do painel inicial, das mesmas consultas das telas.
use axum::extract::State;
use dominio::{
    estoque::{Direcao, SituacaoTransferencia},
    fornecedores::Classe,
    permissoes::Permissao,
    relatorios::Painel,
};

use super::{
    documentos::vencendo_em,
    estoque::{consultar_lotes, consultar_saldos},
    qualidade::qualidades,
    relatorios::usar_fuso,
    transferencias::buscar,
};
use crate::{auth::Autenticado, db::tenant::iniciar, erro::ErroApi, estado::Estado};

/// Janela dos cartoes de vencimento, em dias.
const DIAS: i32 = 30;

fn contagem(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// Cartoes do painel. Estoque (abaixo do minimo, lotes vencendo em 30 dias, transferencias
/// pendentes de recebimento) e da filial ativa e exige `produto.ver` nela; fornecedores
/// (documentos vencendo em 30 dias, classe C) exige `fornecedor.ver`. Cartao sem permissao
/// (ou de estoque sem filial ativa) vem `null`. Nao exige `relatorio.ver`.
#[utoipa::path(get, path = "/painel", security(("bearer" = [])), responses(
    (status = 200, body = Painel),
))]
pub async fn painel(
    State(estado): State<Estado>,
    auth: Autenticado,
) -> Result<axum::Json<Painel>, ErroApi> {
    let mut p = Painel::default();
    let mut tx = iniciar(&estado.pool, &auth.ctx).await?;
    // "Vencendo em 30 dias" e a janela da qualidade contam a partir de hoje no Brasil.
    usar_fuso(&mut tx).await?;
    // shortcut: as contagens carregam as listas das telas e contam em Rust; bom para
    // centenas a milhares de linhas, trocar por variantes com COUNT se crescer.
    if let Some(filial) = auth
        .filial_ativa
        .filter(|_| auth.permissoes.contains(&Permissao::ProdutoVer))
    {
        let abaixo = consultar_saldos(&mut tx, Some(&[filial]), None, true, None).await?;
        p.abaixo_minimo = Some(contagem(abaixo.len()));
        let lotes = consultar_lotes(&mut tx, filial, None, Some(DIAS), None).await?;
        p.vencendo_30_dias = Some(contagem(lotes.len()));
        let pendentes = buscar(
            &mut tx,
            filial,
            Some(Direcao::Recebidas),
            None,
            Some(SituacaoTransferencia::Pendente),
        )
        .await?;
        p.transferencias_pendentes = Some(contagem(pendentes.len()));
    }
    if auth.permissoes.contains(&Permissao::FornecedorVer) {
        p.documentos_vencendo = Some(contagem(vencendo_em(&mut tx, DIAS).await?.len()));
        let qualidade = qualidades(&mut tx, None, None).await?;
        p.fornecedores_classe_c = Some(contagem(
            qualidade
                .iter()
                .filter(|q| q.classe == Some(Classe::C))
                .count(),
        ));
    }
    tx.commit().await?;
    Ok(axum::Json(p))
}
