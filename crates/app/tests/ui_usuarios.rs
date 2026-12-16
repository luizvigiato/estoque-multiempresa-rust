//! Telas Usuarios e Perfis contra a API real em processo (um `#[test]` por binario).
mod comum;

use app::{
    AppWindow, ErroCampo, LinhaAtribuicao, LinhaPerfil, LinhaUsuario, PerfisUi, Rotulos, Tela,
    UsuariosUi, config::Config, telas::shell,
};
use comum::{criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use dominio::permissoes::Permissao;
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use sqlx::PgPool;

const SENHA: &str = "senha-segura-123";

fn abrir(j: &AppWindow, tela: Tela) {
    j.invoke_navegar(tela);
    esperar(j, |j| !j.get_carregando());
}

/// Dispara o envio e espera ele e a recarga que ele causa.
fn enviar(j: &AppWindow, f: impl Fn()) {
    f();
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

fn perfis(j: &AppWindow) -> Vec<LinhaPerfil> {
    j.global::<PerfisUi>().get_linhas().iter().collect()
}

fn usuarios(j: &AppWindow) -> Vec<LinhaUsuario> {
    j.global::<UsuariosUi>().get_linhas().iter().collect()
}

fn botoes(j: &AppWindow, rotulo: &str) -> usize {
    ElementHandle::find_by_accessible_label(j, rotulo)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .count()
}

fn posicao<T>(v: &[T], f: impl Fn(&T) -> bool) -> i32 {
    i32::try_from(v.iter().position(f).unwrap()).unwrap()
}

fn atribuicoes(v: Vec<(i32, i32)>) -> ModelRc<LinhaAtribuicao> {
    ModelRc::new(VecModel::from(
        v.into_iter()
            .map(|(filial, perfil)| LinhaAtribuicao {
                filial,
                perfil,
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    ))
}

#[sqlx::test(migrations = "../api/migrations")]
async fn usuarios_e_perfis(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    criar_usuario_teste(
        &pool,
        emp,
        "adm@x.com",
        SENHA,
        &["usuario.gerenciar", "empresa.editar"],
        None,
    )
    .await;
    // Filial inativa nao e oferecida nas atribuicoes.
    sqlx::query("INSERT INTO filial (empresa_id, nome, cnpj, ativa) VALUES ($1, 'Fechada', '11222333000262', false)")
        .bind(emp)
        .execute(&pool)
        .await
        .unwrap();
    let url = subir_api(pool).await;

    tokio::task::spawn_blocking(move || {
        i_slint_backend_testing::init_integration_test_with_system_time();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let j = comum::nova_janela();
        let config = Config {
            url_api: url,
            ..Config::default()
        };
        shell::conectar(
            &j,
            rt.handle().clone(),
            Some(config),
            dir.path().join("c.json"),
        );
        let pu = j.global::<PerfisUi>();
        let uu = j.global::<UsuariosUi>();
        let erro = j.global::<ErroCampo>();

        // Todo codigo de permissao tem rotulo e modulo traduziveis.
        let rotulos = j.global::<Rotulos>();
        for p in Permissao::todas() {
            let (m, _) = p.as_str().split_once('.').unwrap();
            assert_ne!(rotulos.invoke_permissao(p.as_str().into()), p.as_str());
            assert_ne!(rotulos.invoke_modulo(m.into()), m);
        }

        j.invoke_entrar(comum::CNPJ.into(), "adm@x.com".into(), SENHA.into());
        esperar(&j, |j| !j.get_ocupado());

        // Perfis: so o do adm; 8 modulos no dialogo.
        abrir(&j, Tela::Perfis);
        assert_eq!(perfis(&j).len(), 1);
        assert_eq!(pu.get_modulos().row_count(), 8);
        let admin = perfis(&j)[0].clone();
        assert_eq!(admin.permissoes, 2);

        // Novo perfil com duas permissoes marcadas.
        pu.invoke_novo();
        assert!(pu.get_dialogo_aberto());
        assert_eq!(pu.get_permissoes().row_count(), 16);
        assert!(pu.get_permissoes().iter().all(|p| !p.marcada));
        pu.set_nome("Estoquista".into());
        let ps = pu.get_permissoes();
        for i in 0..ps.row_count() {
            let mut p = ps.row_data(i).unwrap();
            if p.codigo == "produto.ver" || p.codigo == "estoque.entrada" {
                p.marcada = true;
                ps.set_row_data(i, p);
            }
        }
        enviar(&j, || pu.invoke_salvar());
        assert_eq!(j.get_aviso(), "SALVO");
        assert!(!pu.get_dialogo_aberto());
        let estoquista = perfis(&j)
            .into_iter()
            .find(|p| p.nome == "Estoquista")
            .unwrap();
        assert_eq!(estoquista.permissoes, 2);

        // Editar abre com as marcadas; tirar de si a gestao de usuarios destaca permissoes.
        pu.invoke_editar(admin.clone());
        let marcadas: Vec<_> = pu
            .get_permissoes()
            .iter()
            .filter(|p| p.marcada)
            .map(|p| p.codigo.to_string())
            .collect();
        assert_eq!(marcadas, ["empresa.editar", "usuario.gerenciar"]);
        let ps = pu.get_permissoes();
        let i = (0..ps.row_count())
            .find(|i| ps.row_data(*i).unwrap().codigo == "usuario.gerenciar")
            .unwrap();
        let mut p = ps.row_data(i).unwrap();
        p.marcada = false;
        ps.set_row_data(i, p);
        enviar(&j, || pu.invoke_salvar());
        assert_eq!(erro.get_campo(), "permissoes");
        assert!(pu.get_dialogo_aberto());
        pu.set_dialogo_aberto(false);

        // Usuarios: so o adm, marcado como proprio; nao ha "Desativar" para si.
        abrir(&j, Tela::Usuarios);
        let l = usuarios(&j);
        assert_eq!(l.len(), 1);
        assert!(l[0].proprio && l[0].ativo);
        uu.set_selecionada(0);
        assert_eq!(botoes(&j, "Desativar"), 0);
        assert_eq!(botoes(&j, "Atribuições"), 1);
        let opcoes: Vec<_> = uu.get_opcoes_filiais().iter().collect();
        assert_eq!(opcoes, ["Todas as filiais", "Matriz"]);
        let perfis_ui: Vec<_> = uu.get_opcoes_perfis().iter().collect();
        let i_est = posicao(&perfis_ui, |p| p == "Estoquista");
        let i_adm = posicao(&perfis_ui, |p| *p == admin.nome);

        // Novo usuario: validacoes locais (CPF, senha) antes da API.
        uu.invoke_novo();
        assert!(uu.get_dialogo_aberto());
        uu.set_nome("Bruno".into());
        uu.set_cpf("123.456.789-00".into());
        uu.set_email("bruno@x.com".into());
        uu.set_senha("curta".into());
        uu.invoke_salvar();
        assert!(!j.get_ocupado());
        assert_eq!(erro.get_campo(), "cpf");
        assert_eq!(
            uu.invoke_formatar_cpf("52998224725".into()),
            "529.982.247-25"
        );
        uu.set_cpf("529.982.247-25".into());
        uu.invoke_salvar();
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("senha", "SENHA_CURTA")
        );
        uu.set_senha("senha-do-bruno".into());
        uu.invoke_adicionar_atribuicao();
        uu.invoke_adicionar_atribuicao();
        uu.invoke_adicionar_atribuicao();
        assert_eq!(uu.get_atribuicoes().row_count(), 3);
        uu.invoke_remover_atribuicao(2);
        uu.set_atribuicoes(atribuicoes(vec![(1, i_est), (0, i_adm)]));
        enviar(&j, || uu.invoke_salvar());
        assert_eq!(j.get_aviso(), "SALVO");
        assert!(!uu.get_dialogo_aberto());
        assert_eq!(uu.get_senha(), "");
        let bruno = usuarios(&j)
            .into_iter()
            .find(|u| u.nome == "Bruno")
            .unwrap();
        assert!(!bruno.proprio);
        assert_eq!(
            bruno.resumo,
            format!("{} (todas) · Estoquista (Matriz)", admin.nome)
        );

        // E-mail repetido: conflito no campo, dialogo aberto.
        uu.invoke_novo();
        uu.set_nome("Outro".into());
        uu.set_cpf("11144477735".into());
        uu.set_email("bruno@x.com".into());
        uu.set_senha("senha-do-outro".into());
        enviar(&j, || uu.invoke_salvar());
        assert_eq!(
            (erro.get_campo().as_str(), erro.get_chave().as_str()),
            ("email", "CONFLITO")
        );
        assert!(uu.get_dialogo_aberto());
        uu.set_dialogo_aberto(false);

        // Atribuicoes do Bruno: carrega os pares e substitui por um so.
        uu.invoke_editar_atribuicoes(bruno.clone());
        let pares: Vec<_> = uu
            .get_atribuicoes()
            .iter()
            .map(|a| (a.filial, a.perfil))
            .collect();
        assert_eq!(pares, [(1, i_est), (0, i_adm)]);
        uu.invoke_remover_atribuicao(1);
        enviar(&j, || uu.invoke_salvar());
        assert_eq!(j.get_aviso(), "SALVO");
        let bruno = usuarios(&j)
            .into_iter()
            .find(|u| u.nome == "Bruno")
            .unwrap();
        assert_eq!(bruno.resumo, "Estoquista (Matriz)");

        // Desativar e reativar outro usuario.
        let i = posicao(&usuarios(&j), |u| u.nome == "Bruno");
        uu.set_selecionada(i);
        assert_eq!(botoes(&j, "Desativar"), 1);
        enviar(&j, || uu.invoke_alternar_situacao());
        assert!(!usuarios(&j)[usize::try_from(i).unwrap()].ativo);
        uu.set_selecionada(i);
        assert_eq!(botoes(&j, "Reativar"), 1);
        enviar(&j, || uu.invoke_alternar_situacao());
        assert!(usuarios(&j)[usize::try_from(i).unwrap()].ativo);

        // Tirar de si a ultima atribuicao global com gestao: destaca as atribuicoes.
        let eu = usuarios(&j).into_iter().find(|u| u.proprio).unwrap();
        uu.invoke_editar_atribuicoes(eu);
        assert!(uu.get_proprio());
        uu.set_atribuicoes(atribuicoes(vec![(1, i_adm)]));
        enviar(&j, || uu.invoke_salvar());
        assert_eq!(erro.get_campo(), "atribuicoes");
        uu.set_dialogo_aberto(false);

        // Com a Matriz ativa no seletor, perder a atribuicao nela nao tira a filial: quem e
        // global continua alcancando todas (como na API).
        let eu = usuarios(&j).into_iter().find(|u| u.proprio).unwrap();
        uu.invoke_editar_atribuicoes(eu.clone());
        uu.set_atribuicoes(atribuicoes(vec![(0, i_adm), (1, i_est)]));
        enviar(&j, || uu.invoke_salvar());
        let seletor: Vec<_> = j.get_filiais().iter().collect();
        assert_eq!(seletor, ["Todas as filiais", "Matriz"]);
        j.invoke_selecionar_filial(1);
        esperar(&j, |j| !j.get_carregando());
        uu.invoke_editar_atribuicoes(eu);
        uu.set_atribuicoes(atribuicoes(vec![(0, i_adm)]));
        enviar(&j, || uu.invoke_salvar());
        esperar(&j, |j| !j.get_carregando());
        assert_ne!(j.get_aviso(), "FILIAL_ATIVA_TROCADA");
        assert_eq!(j.get_filial_indice(), 1);
        let seletor: Vec<_> = j.get_filiais().iter().collect();
        assert_eq!(seletor, ["Todas as filiais", "Matriz"]);
        assert_eq!(usuarios(&j).len(), 2);

        // Excluir: perfil em uso e recusado; perfil livre e excluido.
        abrir(&j, Tela::Perfis);
        pu.set_selecionada(posicao(&perfis(&j), |p| p.nome == "Estoquista"));
        pu.set_confirmar_exclusao(true);
        enviar(&j, || pu.invoke_excluir());
        assert_eq!(j.get_aviso(), "PERFIL_EM_USO");
        assert!(!pu.get_confirmar_exclusao());
        assert_eq!(perfis(&j).len(), 2);

        pu.invoke_novo();
        pu.set_nome("Temporario".into());
        enviar(&j, || pu.invoke_salvar());
        pu.set_selecionada(posicao(&perfis(&j), |p| p.nome == "Temporario"));
        pu.set_confirmar_exclusao(true);
        enviar(&j, || pu.invoke_excluir());
        assert_eq!(j.get_aviso(), "EXCLUIDO");
        assert_eq!(perfis(&j).len(), 2);

        // Sair limpa os dados.
        j.invoke_sair();
        assert_eq!(usuarios(&j).len(), 0);
        assert_eq!(perfis(&j).len(), 0);
    })
    .await
    .unwrap();
}
