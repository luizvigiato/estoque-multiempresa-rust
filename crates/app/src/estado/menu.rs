use super::{Tela, sessao::Sessao};
use dominio::{permissoes::Permissao, relatorios::TipoRelatorio};

/// Relatorios na ordem da tela (`RelatoriosUi.tipos` guarda o indice aqui).
pub const TIPOS_RELATORIO: [TipoRelatorio; 7] = [
    TipoRelatorio::PosicaoEstoque,
    TipoRelatorio::Movimentacoes,
    TipoRelatorio::AbaixoMinimo,
    TipoRelatorio::Vencendo,
    TipoRelatorio::HistoricoProduto,
    TipoRelatorio::RankingFornecedores,
    TipoRelatorio::Auditoria,
];

/// "Todas as filiais" na posicao de estoque, como a API: `produto.ver` global ou em alguma filial.
#[must_use]
pub fn pode_todas_filiais(s: &Sessao) -> bool {
    s.eu.atribuicoes
        .iter()
        .any(|a| a.permissoes.contains(&Permissao::ProdutoVer))
}

/// Relatorios que a API deixa gerar: `relatorio.ver` efetiva mais a permissao do dado (as
/// regras de `rotas/relatorios.rs`); os de estoque da filial exigem filial ativa.
#[must_use]
pub fn relatorios_disponiveis(s: &Sessao) -> Vec<TipoRelatorio> {
    let e = s.permissoes();
    if !e.contains(&Permissao::RelatorioVer) {
        return Vec::new();
    }
    let na_filial = s.filial_ativa.is_some() && e.contains(&Permissao::ProdutoVer);
    let auditoria = s.permissoes_globais().contains(&Permissao::AuditoriaVer);
    TIPOS_RELATORIO
        .into_iter()
        .filter(|t| match t {
            TipoRelatorio::PosicaoEstoque => na_filial || pode_todas_filiais(s),
            TipoRelatorio::Movimentacoes
            | TipoRelatorio::AbaixoMinimo
            | TipoRelatorio::Vencendo => na_filial,
            TipoRelatorio::HistoricoProduto => e.contains(&Permissao::ProdutoVer),
            TipoRelatorio::RankingFornecedores => e.contains(&Permissao::FornecedorVer),
            TipoRelatorio::Auditoria => auditoria,
        })
        .collect()
}

#[must_use]
pub fn itens_menu(s: &Sessao) -> Vec<Tela> {
    let g = s.permissoes_globais();
    // Estoque e cadastros dependem da filial ativa: globais + as da filial.
    let e = s.permissoes();
    let mut v = vec![Tela::Inicio];
    // Notas e transferencias buscam produtos: sem produto.ver a tela nao funciona.
    let ver = e.contains(&Permissao::ProdutoVer);
    if ver {
        v.extend([Tela::Produtos, Tela::Estoque]);
    }
    if ver && (e.contains(&Permissao::EstoqueEntrada) || e.contains(&Permissao::EstoqueSaida)) {
        v.push(Tela::Notas);
    }
    if ver && e.contains(&Permissao::EstoqueTransferir) {
        v.push(Tela::Transferencias);
    }
    if e.contains(&Permissao::FornecedorVer) {
        v.push(Tela::Parceiros);
    }
    if e.contains(&Permissao::RhVer) {
        v.push(Tela::Colaboradores);
    }
    if !relatorios_disponiveis(s).is_empty() {
        v.push(Tela::Relatorios);
    }
    v.extend([Tela::Empresa, Tela::Filiais]);
    if g.contains(&Permissao::UsuarioGerenciar) {
        v.extend([Tela::Usuarios, Tela::Perfis]);
    }
    if g.contains(&Permissao::AuditoriaVer) {
        v.push(Tela::Auditoria);
    }
    v.push(Tela::Sobre);
    v
}

#[must_use]
pub fn pode_editar_empresa(s: &Sessao) -> bool {
    s.permissoes_globais().contains(&Permissao::EmpresaEditar)
}

#[cfg(test)]
mod testes {
    use super::*;
    use dominio::auth::{EuAtribuicao, EuEmpresa, EuUsuario, RespostaEu};
    use dominio::permissoes::perfis_padrao;
    use uuid::Uuid;

    fn sessao(atrib: Vec<EuAtribuicao>, filial_ativa: Option<Uuid>) -> Sessao {
        Sessao {
            token: "t".into(),
            eu: RespostaEu {
                usuario: EuUsuario {
                    id: Uuid::new_v4(),
                    email: "a@x.com".into(),
                    nome: "A".into(),
                },
                empresa: EuEmpresa {
                    id: Uuid::new_v4(),
                    nome_fantasia: "E".into(),
                },
                atribuicoes: atrib,
                trocar_senha: false,
                dois_fatores: false,
            },
            filial_ativa,
            filiais_empresa: Vec::new(),
        }
    }

    fn atrib(filial: Option<Uuid>, permissoes: Vec<Permissao>) -> EuAtribuicao {
        EuAtribuicao {
            filial_id: filial,
            filial_nome: filial.map(|_| "Filial".into()),
            perfil: "P".into(),
            permissoes,
        }
    }

    fn perfil(nome: &str) -> Vec<Permissao> {
        perfis_padrao()
            .into_iter()
            .find(|(n, _)| *n == nome)
            .unwrap()
            .1
    }

    #[test]
    fn menu_admin_completo() {
        let s = sessao(vec![atrib(None, perfil("Administrador"))], None);
        assert_eq!(
            itens_menu(&s),
            [
                Tela::Inicio,
                Tela::Produtos,
                Tela::Estoque,
                Tela::Notas,
                Tela::Transferencias,
                Tela::Parceiros,
                Tela::Colaboradores,
                Tela::Relatorios,
                Tela::Empresa,
                Tela::Filiais,
                Tela::Usuarios,
                Tela::Perfis,
                Tela::Auditoria,
                Tela::Sobre
            ]
        );
        assert!(pode_editar_empresa(&s));
    }

    #[test]
    fn menu_estoquista_tem_estoque_notas_transferencias() {
        let x = Uuid::new_v4();
        let s = sessao(vec![atrib(Some(x), perfil("Estoquista"))], Some(x));
        assert_eq!(
            itens_menu(&s),
            [
                Tela::Inicio,
                Tela::Produtos,
                Tela::Estoque,
                Tela::Notas,
                Tela::Transferencias,
                Tela::Parceiros,
                Tela::Empresa,
                Tela::Filiais,
                Tela::Sobre
            ]
        );
        assert!(!pode_editar_empresa(&s));
    }

    #[test]
    fn menu_global_estoquista_sem_filial_ativa_tem_estoque() {
        let s = sessao(vec![atrib(None, perfil("Estoquista"))], None);
        assert!(itens_menu(&s).contains(&Tela::Estoque));
    }

    #[test]
    fn menu_sem_filial_ativa_nao_mostra_estoque() {
        let x = Uuid::new_v4();
        let s = sessao(vec![atrib(Some(x), perfil("Estoquista"))], None);
        assert_eq!(
            itens_menu(&s),
            [Tela::Inicio, Tela::Empresa, Tela::Filiais, Tela::Sobre]
        );
    }

    #[test]
    fn menu_so_com_nota_de_saida_ou_transferir() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let s = sessao(
            vec![
                atrib(
                    Some(a),
                    vec![Permissao::EstoqueSaida, Permissao::ProdutoVer],
                ),
                atrib(Some(b), vec![Permissao::EstoqueTransferir]),
            ],
            Some(a),
        );
        let m = itens_menu(&s);
        assert!(m.contains(&Tela::Notas) && !m.contains(&Tela::Transferencias));
    }

    #[test]
    fn notas_e_transferencias_exigem_ver_produtos() {
        // As telas buscam produtos (GET /produtos exige produto.ver).
        let x = Uuid::new_v4();
        let s = sessao(
            vec![atrib(
                Some(x),
                vec![Permissao::EstoqueEntrada, Permissao::EstoqueTransferir],
            )],
            Some(x),
        );
        let m = itens_menu(&s);
        assert!(!m.contains(&Tela::Notas) && !m.contains(&Tela::Transferencias));
    }

    #[test]
    fn colaboradores_com_rh_ver_efetivo() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let s = sessao(vec![atrib(Some(a), vec![Permissao::RhVer])], Some(a));
        assert!(itens_menu(&s).contains(&Tela::Colaboradores));
        // Outra filial ativa: a permissao nao vale nela.
        let s = sessao(vec![atrib(Some(a), vec![Permissao::RhVer])], Some(b));
        assert!(!itens_menu(&s).contains(&Tela::Colaboradores));
    }

    #[test]
    fn relatorios_pela_permissao_do_dado() {
        use TipoRelatorio as T;
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        // Consulta numa filial: sem auditoria (exige global); "todas" = as filiais com produto.ver.
        let s = sessao(vec![atrib(Some(a), perfil("Consulta"))], Some(a));
        assert_eq!(
            relatorios_disponiveis(&s),
            [
                T::PosicaoEstoque,
                T::Movimentacoes,
                T::AbaixoMinimo,
                T::Vencendo,
                T::HistoricoProduto,
                T::RankingFornecedores
            ]
        );
        assert!(
            pode_todas_filiais(&s),
            "como a API: produto.ver em uma filial basta"
        );
        assert!(itens_menu(&s).contains(&Tela::Relatorios));
        let s = sessao(vec![atrib(Some(a), vec![Permissao::RelatorioVer])], Some(a));
        assert!(!pode_todas_filiais(&s), "sem produto.ver em filial nenhuma");
        // relatorio.ver de outra filial nao vale: sem menu.
        let s = sessao(
            vec![
                atrib(Some(a), perfil("Consulta")),
                atrib(Some(b), vec![Permissao::ProdutoVer]),
            ],
            Some(b),
        );
        assert_eq!(relatorios_disponiveis(&s), []);
        assert!(!itens_menu(&s).contains(&Tela::Relatorios));
        assert!(pode_todas_filiais(&s), "produto.ver em duas filiais");
        // Global sem filial ativa: so o que nao depende da filial (posicao com "todas").
        let s = sessao(vec![atrib(None, perfil("Administrador"))], None);
        assert_eq!(
            relatorios_disponiveis(&s),
            [
                T::PosicaoEstoque,
                T::HistoricoProduto,
                T::RankingFornecedores,
                T::Auditoria
            ]
        );
        // auditoria.ver so na filial nao libera a trilha.
        let s = sessao(
            vec![atrib(
                Some(a),
                vec![Permissao::RelatorioVer, Permissao::AuditoriaVer],
            )],
            Some(a),
        );
        assert_eq!(relatorios_disponiveis(&s), []);
        assert!(!itens_menu(&s).contains(&Tela::Relatorios));
    }

    #[test]
    fn menu_sem_permissoes_so_tem_inicio() {
        let s = sessao(vec![], None);
        assert_eq!(
            itens_menu(&s),
            [Tela::Inicio, Tela::Empresa, Tela::Filiais, Tela::Sobre]
        );
    }

    #[test]
    fn permissao_de_filial_nao_libera_menu_global() {
        let x = Uuid::new_v4();
        let s = sessao(
            vec![atrib(Some(x), vec![Permissao::UsuarioGerenciar])],
            Some(x),
        );
        assert!(s.permissoes().contains(&Permissao::UsuarioGerenciar));
        assert!(!itens_menu(&s).contains(&Tela::Usuarios));
    }

    #[test]
    fn filiais_disponiveis_global_primeiro() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut fa = atrib(Some(a), vec![]);
        fa.filial_nome = Some("Zeta".into());
        let mut fb = atrib(Some(b), vec![]);
        fb.filial_nome = Some("Alfa".into());
        let s = sessao(vec![fa, fb, atrib(None, vec![])], None);
        assert_eq!(
            s.filiais_disponiveis(),
            [
                (None, "TODAS_AS_FILIAIS".to_owned()),
                (Some(b), "Alfa".to_owned()),
                (Some(a), "Zeta".to_owned())
            ]
        );
    }

    #[test]
    fn global_ve_todas_as_filiais_da_empresa() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let empresa = vec![(a, "Matriz".to_owned()), (b, "Centro".to_owned())];
        // Global: "Todas", depois as filiais da empresa e as atribuidas, por nome, sem repetir.
        let mut fc = atrib(Some(c), vec![]);
        fc.filial_nome = Some("Beta".into());
        let mut s = sessao(vec![atrib(None, vec![]), fc.clone()], None);
        s.filiais_empresa = empresa.clone();
        s.filiais_empresa.push((c, "Beta".into()));
        assert_eq!(
            s.filiais_disponiveis(),
            [
                (None, "TODAS_AS_FILIAIS".to_owned()),
                (Some(c), "Beta".to_owned()),
                (Some(b), "Centro".to_owned()),
                (Some(a), "Matriz".to_owned())
            ]
        );
        // Sem atribuicao global, as filiais da empresa nao contam (a API recusaria).
        let mut s = sessao(vec![fc], Some(c));
        s.filiais_empresa = empresa;
        assert_eq!(s.filiais_disponiveis(), [(Some(c), "Beta".to_owned())]);
    }

    #[test]
    fn filial_salva_atualiza_seletor_do_global() {
        use dominio::cadastros::FilialSaida;
        let a = Uuid::new_v4();
        let filial = |nome: &str, ativa| FilialSaida {
            id: a,
            nome: nome.into(),
            cnpj: String::new(),
            endereco: serde_json::json!({}),
            matriz: false,
            ativa,
        };
        let mut s = sessao(vec![atrib(None, vec![])], None);
        // Filial nova (ou reativada) entra; renomear troca o nome; desativar a ativa volta a "Todas".
        assert!(!s.aplicar_filial(&filial("Nova", true)));
        assert_eq!(s.filiais_disponiveis()[1], (Some(a), "Nova".to_owned()));
        s.filial_ativa = Some(a);
        assert!(!s.aplicar_filial(&filial("Outra", true)));
        assert_eq!(s.filiais_disponiveis().len(), 2);
        assert_eq!(s.filiais_disponiveis()[1].1, "Outra");
        assert!(s.aplicar_filial(&filial("Outra", false)));
        assert_eq!(s.filial_ativa, None);
        assert_eq!(s.filiais_disponiveis().len(), 1);
    }

    #[test]
    fn filial_salva_atualiza_seletor() {
        use dominio::cadastros::FilialSaida;
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let filial = |id, nome: &str, ativa| FilialSaida {
            id,
            nome: nome.into(),
            cnpj: String::new(),
            endereco: serde_json::json!({}),
            matriz: false,
            ativa,
        };
        // Sem global: renomeia; desativar a ativa cai na primeira restante.
        let mut s = sessao(
            vec![atrib(Some(a), vec![]), atrib(Some(b), vec![])],
            Some(a),
        );
        assert!(!s.aplicar_filial(&filial(a, "Nova", true)));
        assert!(
            s.filiais_disponiveis()
                .contains(&(Some(a), "Nova".to_owned()))
        );
        assert!(s.aplicar_filial(&filial(a, "Nova", false)));
        assert_eq!(s.filial_ativa, Some(b));
        assert_eq!(s.filiais_disponiveis().len(), 1);
        // Com global: volta para "Todas as filiais".
        let mut s = sessao(vec![atrib(None, vec![]), atrib(Some(a), vec![])], Some(a));
        assert!(s.aplicar_filial(&filial(a, "X", false)));
        assert_eq!(s.filial_ativa, None);
        // Outra filial desativada nao troca a ativa.
        let mut s = sessao(
            vec![atrib(Some(a), vec![]), atrib(Some(b), vec![])],
            Some(a),
        );
        assert!(!s.aplicar_filial(&filial(b, "B", false)));
        assert_eq!(s.filial_ativa, Some(a));
    }
}
