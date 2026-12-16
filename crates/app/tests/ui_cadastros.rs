//! Telas Empresa e Filiais contra a API real em processo (um `#[test]` por binario).
mod comum;

use app::{
    AppWindow, EmpresaUi, ErroCampo, FiliaisUi, LinhaFilial, Tela, config::Config, telas::shell,
};
use comum::{
    adicionar_atribuicao, criar_empresa_teste, criar_usuario_teste, esperar, esperar_ms, subir_api,
};
use i_slint_backend_testing::ElementHandle;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;

const SENHA: &str = "senha-segura-123";

fn entrar(j: &AppWindow, email: &str) {
    j.invoke_entrar(comum::CNPJ.into(), email.into(), SENHA.into());
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
    assert_eq!(j.get_tela_atual(), Tela::Inicio, "login de {email}");
}

fn abrir(j: &AppWindow, tela: Tela) {
    j.invoke_navegar(tela);
    assert!(j.get_carregando());
    esperar(j, |j| !j.get_carregando());
}

/// Salva o formulario aberto e espera o envio e a recarga que ele dispara.
fn salvar(j: &AppWindow, f: impl Fn(&AppWindow)) {
    f(j);
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

fn linhas(j: &AppWindow) -> Vec<LinhaFilial> {
    j.global::<FiliaisUi>().get_linhas().iter().collect()
}

#[sqlx::test(migrations = "../api/migrations")]
async fn empresa_e_filiais(pool: PgPool) {
    let (emp, _) = criar_empresa_teste(&pool, "11222333000181").await;
    let adm = criar_usuario_teste(&pool, emp, "adm@x.com", SENHA, &["empresa.editar"], None).await;
    criar_usuario_teste(&pool, emp, "leitor@x.com", SENHA, &[], None).await;
    let url = subir_api(pool.clone()).await;
    let externo = tokio::runtime::Handle::current();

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
        let empresa = j.global::<EmpresaUi>();
        let filiais = j.global::<FiliaisUi>();
        let erro = j.global::<ErroCampo>();

        // Carga que chega depois do logout nao e aplicada.
        entrar(&j, "adm@x.com");
        j.invoke_navegar(Tela::Empresa);
        j.invoke_sair();
        esperar_ms(&j, 500);
        assert!(!j.get_carregando());
        assert!(!empresa.get_carregada());
        assert_eq!(empresa.get_razao_social(), "");

        // Empresa: carrega formatada e editavel.
        entrar(&j, "adm@x.com");
        abrir(&j, Tela::Empresa);
        assert_eq!(empresa.get_razao_social(), "Razao");
        assert_eq!(empresa.get_cnpj(), "11.222.333/0001-81");
        assert_eq!(empresa.get_regime(), 0);
        assert!(empresa.get_pode_editar());

        // Erro da API no campo: destaca o campo, sem aviso geral.
        empresa.set_razao_social("  ".into());
        salvar(&j, |_| empresa.invoke_salvar());
        assert_eq!(erro.get_campo(), "razao_social");
        assert_eq!(erro.get_chave(), "DADOS_INVALIDOS");
        assert_eq!(j.get_aviso(), "");

        empresa.set_razao_social("Razao Nova".into());
        empresa.set_nome_fantasia("Loja Nova".into());
        empresa.set_regime(2);
        salvar(&j, |_| empresa.invoke_salvar());
        assert_eq!(j.get_aviso(), "SALVO");
        assert_eq!(erro.get_campo(), "");
        assert_eq!(j.get_nome_empresa(), "Loja Nova", "cabecalho acompanha");
        abrir(&j, Tela::Empresa);
        assert_eq!(empresa.get_razao_social(), "Razao Nova");
        assert_eq!(empresa.get_regime(), 2);

        // Filiais: so a matriz.
        abrir(&j, Tela::Filiais);
        assert_eq!(j.get_aviso(), "", "navegar limpa o aviso");
        let l = linhas(&j);
        assert_eq!(l.len(), 1);
        assert_eq!(
            (
                l[0].nome.as_str(),
                l[0].cnpj.as_str(),
                l[0].matriz,
                l[0].ativa
            ),
            ("Matriz", "11.222.333/0001-81", true, true)
        );
        assert!(filiais.get_pode_editar());

        // CNPJ invalido e barrado no app (sem requisicao).
        filiais.invoke_nova();
        assert!(filiais.get_dialogo_aberto());
        filiais.set_nome("Centro".into());
        filiais.set_cnpj("11.222.333/0002-63".into());
        filiais.invoke_salvar();
        assert!(!j.get_ocupado());
        assert_eq!(erro.get_campo(), "cnpj");
        assert_eq!(erro.get_chave(), "DADOS_INVALIDOS");
        assert_eq!(
            filiais.invoke_formatar_cnpj("11222333000262".into()),
            "11.222.333/0002-62"
        );

        // CNPJ sem mascara: cria, fecha o dialogo e recarrega a lista.
        filiais.set_cnpj("11222333000262".into());
        salvar(&j, |_| filiais.invoke_salvar());
        assert_eq!(j.get_aviso(), "SALVO");
        assert!(!filiais.get_dialogo_aberto());
        let l = linhas(&j);
        assert_eq!(l.len(), 2);
        let centro = l.iter().find(|f| f.nome == "Centro").unwrap().clone();
        assert_eq!(centro.cnpj, "11.222.333/0002-62");
        assert!(!centro.matriz);

        // Duplicado: erro sem campo aparece no aviso (exibido no dialogo).
        filiais.invoke_nova();
        filiais.set_nome("Outra".into());
        filiais.set_cnpj("11.222.333/0002-62".into());
        salvar(&j, |_| filiais.invoke_salvar());
        assert_eq!(j.get_aviso(), "CONFLITO");
        assert!(filiais.get_dialogo_aberto());
        // Cancelar fecha o dialogo e limpa o aviso.
        ElementHandle::find_by_accessible_label(&j, "Cancelar")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert!(!filiais.get_dialogo_aberto());
        assert_eq!(j.get_aviso(), "");

        // Matriz nunca e desativada; filial comum sim.
        filiais.invoke_editar(linhas(&j)[0].clone());
        filiais.set_ativa(false);
        salvar(&j, |_| filiais.invoke_salvar());
        assert!(linhas(&j)[0].matriz && linhas(&j)[0].ativa);

        // Seletor do cabecalho: o adm e global, entao ve todas as filiais ativas.
        let id_centro = centro.id.parse().unwrap();
        externo.block_on(adicionar_atribuicao(&pool, emp, adm, &[], Some(id_centro)));
        j.invoke_sair();
        entrar(&j, "adm@x.com");
        let nomes = |j: &AppWindow| -> Vec<String> {
            j.get_filiais().iter().map(|n| n.to_string()).collect()
        };
        assert_eq!(nomes(&j), ["Todas as filiais", "Centro", "Matriz"]);
        j.set_filial_indice(1);
        j.invoke_selecionar_filial(1);
        abrir(&j, Tela::Filiais);

        // Renomear atualiza o seletor sem relogar.
        filiais.invoke_editar(centro.clone());
        assert!(!filiais.get_matriz());
        filiais.set_nome("Centro 2".into());
        salvar(&j, |_| filiais.invoke_salvar());
        assert_eq!(j.get_aviso(), "SALVO");
        assert_eq!(nomes(&j), ["Todas as filiais", "Centro 2", "Matriz"]);
        assert_eq!(j.get_filial_indice(), 1);

        // Desativar a filial ativa: volta para "Todas" e avisa; a lista recarrega sem 403.
        filiais.invoke_editar(linhas(&j).into_iter().find(|f| !f.matriz).unwrap());
        filiais.set_ativa(false);
        salvar(&j, |_| filiais.invoke_salvar());
        assert_eq!(j.get_aviso(), "FILIAL_ATIVA_TROCADA");
        assert_eq!(nomes(&j), ["Todas as filiais", "Matriz"]);
        assert_eq!(j.get_filial_indice(), 0);
        let c = linhas(&j).into_iter().find(|f| !f.matriz).unwrap();
        assert_eq!((c.nome.as_str(), c.ativa), ("Centro 2", false));

        // Sair limpa os dados; leitor so visualiza.
        j.invoke_sair();
        assert_eq!(linhas(&j).len(), 0);
        entrar(&j, "leitor@x.com");
        abrir(&j, Tela::Empresa);
        assert_eq!(empresa.get_razao_social(), "Razao Nova");
        assert!(!empresa.get_pode_editar());
        abrir(&j, Tela::Filiais);
        assert_eq!(linhas(&j).len(), 2);
        assert!(!filiais.get_pode_editar());
    })
    .await
    .unwrap();
}
