//! Shell: configuracao do servidor, login, filial ativa, menu lateral, tema e sair.
//!
//! O estado vive na thread da UI (`Rc<RefCell<_>>`); so dados `Send` (cliente, DTOs) vao
//! para o runtime tokio. O resultado volta via `slint::spawn_local`, que aguarda o
//! `JoinHandle` no laco de eventos e por isso pode tocar no estado sem `Send`.
use super::{
    auditoria, colaboradores,
    documentos::{self, Arquivos, ArquivosNativos},
    dois_fatores, empresa, estoque, filiais, inicio,
    itens::{self, Pendente},
    notas, parceiros, perfis, produtos, relatorios, senha, transferencias, usuarios,
};
use crate::cliente::{Cliente, Entrada, ErroCliente};
use crate::config::{Config, Tema};
use crate::estado::{
    Tela,
    erros::{Efeito, tratar_erro},
    formulario::Formulario,
    menu::{itens_menu, pode_editar_empresa},
    sessao::{Sessao, TODAS_AS_FILIAIS},
};
use crate::{AppWindow, ErroCampo, PerfilUi};
use dominio::{
    auth::PedidoLogin,
    cadastros::{EmpresaSaida, FilialSaida, PerfilSaida, UsuarioSaida},
    documentos::Cnpj,
};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, future::Future, path::PathBuf, rc::Rc, sync::Arc};
use tokio::runtime::Handle;

pub(crate) struct Estado {
    config: Config,
    caminho: PathBuf,
    /// False ate a primeira configuracao salva: o tema fica so em memoria.
    persistir: bool,
    pub(crate) cliente: Cliente,
    pub(crate) sessao: Option<Sessao>,
    /// Login esperando o codigo do 2FA (so em memoria).
    pub(crate) desafio: Option<dois_fatores::Desafio>,
    form: Formulario,
    /// Muda a cada fim de sessao; respostas de geracoes antigas sao descartadas.
    geracao: u64,
    /// Cargas de tela em andamento (`AppWindow.carregando`).
    cargas: u32,
    /// Ultimos dados carregados (preservam campos que as telas nao editam).
    pub(crate) empresa: Option<EmpresaSaida>,
    pub(crate) filiais: Vec<FilialSaida>,
    pub(crate) usuarios: Vec<UsuarioSaida>,
    pub(crate) perfis: Vec<PerfilSaida>,
    /// Colaboradores do combo do usuario novo (sem usuario, nao desligados), na ordem do combo
    /// depois de "Novo"; `seq_livres` descarta a resposta de um dialogo anterior.
    pub(crate) colaboradores_livres: Vec<uuid::Uuid>,
    pub(crate) seq_livres: u64,
    /// Descarta a resposta do painel de uma filial anterior.
    pub(crate) seq_painel: u64,
    pub(crate) auditoria: auditoria::Consulta,
    pub(crate) produtos: produtos::Consulta,
    pub(crate) parceiros: parceiros::Consulta,
    pub(crate) colaboradores: colaboradores::Consulta,
    pub(crate) estoque: estoque::Consulta,
    pub(crate) notas: notas::Consulta,
    pub(crate) transferencias: transferencias::Consulta,
    pub(crate) relatorios: relatorios::Consulta,
    pub(crate) itens: itens::Editor,
    pub(crate) documentos: documentos::Painel,
    /// Dialogos de arquivo (nativos no app; falsos nos testes).
    pub(crate) arquivos: Arc<dyn Arquivos>,
}

impl Estado {
    /// Cliente com token e filial ativa da sessao (toda chamada autenticada usa este).
    pub(crate) fn cliente_sessao(&self) -> Option<Cliente> {
        let s = self.sessao.as_ref()?;
        Some(
            self.cliente
                .com_token(s.token.clone())
                .com_filial(s.filial_ativa),
        )
    }
}

#[derive(Clone)]
pub(crate) struct Shell {
    janela: slint::Weak<AppWindow>,
    rt: Handle,
    pub(crate) estado: Rc<RefCell<Estado>>,
}

/// Envio de formulario (uma requisicao por vez; erros com estes `campos` destacam o campo)
/// ou carga de dados da tela (nao bloqueia o formulario).
#[derive(Clone, Copy)]
enum Modo {
    Envio(&'static [&'static str]),
    Carga,
}

/// Liga os callbacks do shell. `config` None = primeira execucao (nada salvo).
pub fn conectar(janela: &AppWindow, rt: Handle, config: Option<Config>, caminho: PathBuf) {
    conectar_com_arquivos(janela, rt, config, caminho, Arc::new(ArquivosNativos));
}

/// Como `conectar`, com outra fonte de arquivos (testes).
pub fn conectar_com_arquivos(
    janela: &AppWindow,
    rt: Handle,
    config: Option<Config>,
    caminho: PathBuf,
    arquivos: Arc<dyn Arquivos>,
) {
    let persistir = config.is_some();
    let pronta = config.as_ref().is_some_and(Config::url_valida);
    let config = config.unwrap_or_default();
    janela.set_url_api(config.url_api.as_str().into());
    janela.set_login_cnpj(super::formatar_cnpj(&config.cnpj).into());
    janela.set_config_salva(pronta);
    janela.set_versao(env!("CARGO_PKG_VERSION").into());
    janela
        .global::<crate::Tema>()
        .set_escuro(config.tema == Tema::Escuro);
    janela.set_tela_atual(para_ui(if pronta {
        Tela::Login
    } else {
        Tela::Configuracao
    }));

    let s = Shell {
        janela: janela.as_weak(),
        rt,
        estado: Rc::new(RefCell::new(Estado {
            cliente: Cliente::novo(&config.url_api),
            config,
            caminho,
            persistir,
            sessao: None,
            desafio: None,
            form: Formulario::default(),
            geracao: 0,
            cargas: 0,
            empresa: None,
            filiais: Vec::new(),
            usuarios: Vec::new(),
            perfis: Vec::new(),
            colaboradores_livres: Vec::new(),
            seq_livres: 0,
            seq_painel: 0,
            auditoria: auditoria::Consulta::default(),
            produtos: produtos::Consulta::default(),
            parceiros: parceiros::Consulta::default(),
            colaboradores: colaboradores::Consulta::default(),
            estoque: estoque::Consulta::default(),
            notas: notas::Consulta::default(),
            transferencias: transferencias::Consulta::default(),
            relatorios: relatorios::Consulta::default(),
            itens: itens::Editor::default(),
            documentos: documentos::Painel::default(),
            arquivos,
        })),
    };

    janela.on_testar_conexao(s.com(|s, j, url: SharedString| {
        let Some(url) = url_valida(&url) else {
            return j.set_aviso("URL_INVALIDA".into());
        };
        let cliente = Cliente::novo(&url);
        s.executar(async move { cliente.saude().await }, |_, j, ()| {
            j.set_aviso("CONEXAO_OK".into());
        });
    }));

    janela.on_salvar_config(s.com(|s, j, url: SharedString| s.salvar_config(j, &url)));

    let entrar = s.com(
        |s, j, (c, e, p): (SharedString, SharedString, SharedString)| {
            s.entrar(j, &c, &e, &p);
        },
    );
    janela.on_entrar(move |c, e, p| entrar((c, e, p)));

    janela.on_selecionar_filial(s.com(|s, j, indice: i32| {
        if itens::confirmar_descarte(s, j, Pendente::Filial(indice)) {
            // O seletor volta para a filial ativa ate o descarte ser confirmado.
            s.mostrar_sessao(j);
        } else {
            s.selecionar_filial(j, indice);
        }
    }));

    janela.on_navegar(s.com(|s, j, tela| {
        if !itens::confirmar_descarte(s, j, Pendente::Navegar(tela)) {
            s.navegar(j, tela);
        }
    }));

    let sair = s.com(|s, j, ()| {
        if !itens::confirmar_descarte(s, j, Pendente::Sair) {
            s.sair(j);
        }
    });
    janela.on_sair(move || sair(()));

    let alternar_tema = s.com(|s, j, ()| {
        let mut e = s.estado.borrow_mut();
        e.config.tema = match e.config.tema {
            Tema::Claro => Tema::Escuro,
            Tema::Escuro => Tema::Claro,
        };
        j.global::<crate::Tema>()
            .set_escuro(e.config.tema == Tema::Escuro);
        if e.persistir && e.config.salvar_em(&e.caminho).is_err() {
            j.set_aviso("FALHA_AO_SALVAR".into());
        }
    });
    janela.on_alternar_tema(move || alternar_tema(()));

    conectar_descarte(&s, janela);
    conectar_telas(&s, janela);
}

/// Descarte confirmado do rascunho: fecha o editor e segue com a acao adiada.
fn conectar_descarte(s: &Shell, janela: &AppWindow) {
    let descartar = s.com(|s, j, ()| {
        j.set_confirmar_descarte(false);
        let pendente = s.estado.borrow_mut().itens.pendente.take();
        itens::fechar(j);
        colaboradores::fechar(s, j);
        match pendente {
            Some(Pendente::Navegar(tela)) => s.navegar(j, tela),
            Some(Pendente::Filial(indice)) => {
                j.set_filial_indice(indice);
                s.selecionar_filial(j, indice);
            }
            Some(Pendente::Sair) => s.sair(j),
            Some(Pendente::Fechar) | None => {}
        }
    });
    janela.on_descartar_rascunho(move || descartar(()));
}

fn conectar_telas(s: &Shell, janela: &AppWindow) {
    inicio::conectar(s, janela);
    empresa::conectar(s, janela);
    filiais::conectar(s, janela);
    usuarios::conectar(s, janela);
    senha::conectar(s, janela);
    dois_fatores::conectar(s, janela);
    perfis::conectar(s, janela);
    auditoria::conectar(s, janela);
    produtos::conectar(s, janela);
    parceiros::conectar(s, janela);
    colaboradores::conectar(s, janela);
    estoque::conectar(s, janela);
    notas::conectar(s, janela);
    transferencias::conectar(s, janela);
    relatorios::conectar(s, janela);
    itens::conectar(s, janela);
    documentos::conectar(s, janela);
}

impl Shell {
    fn selecionar_filial(&self, j: &AppWindow, indice: i32) {
        if let Some(sessao) = self.estado.borrow_mut().sessao.as_mut() {
            let filiais = sessao.filiais_disponiveis();
            if let Some((id, _)) = usize::try_from(indice).ok().and_then(|i| filiais.get(i)) {
                sessao.filial_ativa = *id;
            }
        }
        colaboradores::esquecer_sensiveis(self, j);
        // A previa e de outra filial (e a tela pode sair do menu).
        relatorios::esquecer(self, j);
        self.atualizar_menu(j);
        self.carregar_tela(j);
    }

    fn sair(&self, j: &AppWindow) {
        // Melhor esforco: a sessao local some mesmo se a API nao responder.
        let cliente = self.estado.borrow().cliente_sessao();
        if let Some(cliente) = cliente {
            self.rt.spawn(async move {
                let _ = cliente.logout().await;
            });
        }
        self.ir_para_login(j, "");
    }

    fn navegar(&self, j: &AppWindow, tela: crate::Tela) {
        j.set_aviso(SharedString::new());
        j.global::<ErroCampo>().set_campo(SharedString::new());
        // O detalhe do parceiro (sem alteracoes, ou o descarte ja foi confirmado) fecha.
        j.global::<crate::ParceirosUi>().set_detalhe_aberto(false);
        colaboradores::fechar(self, j);
        relatorios::esquecer(self, j);
        j.set_tela_atual(tela);
        self.carregar_tela(j);
    }

    fn salvar_config(&self, j: &AppWindow, url: &str) {
        let Some(url) = url_valida(url) else {
            return j.set_aviso("URL_INVALIDA".into());
        };
        let mut e = self.estado.borrow_mut();
        let nova = Config {
            url_api: url,
            ..e.config.clone()
        };
        if nova.salvar_em(&e.caminho).is_err() {
            return j.set_aviso("FALHA_AO_SALVAR".into());
        }
        e.cliente = Cliente::novo(&nova.url_api);
        j.set_url_api(nova.url_api.as_str().into());
        e.config = nova;
        e.persistir = true;
        j.set_config_salva(true);
        j.set_tela_atual(para_ui(Tela::Login));
        j.set_aviso("CONFIG_SALVA".into());
    }

    fn entrar(&self, j: &AppWindow, cnpj: &str, email: &str, senha: &str) {
        let Ok(cnpj) = Cnpj::parse(cnpj) else {
            return erro_campo(j, "cnpj", "DADOS_INVALIDOS");
        };
        let cnpj = cnpj.digitos().to_owned();
        let cliente = self.estado.borrow().cliente.clone();
        let pedido = PedidoLogin {
            cnpj: cnpj.clone(),
            email: email.trim().to_owned(),
            senha: senha.to_owned(),
        };
        self.executar(
            async move {
                match cliente.entrar(&pedido).await? {
                    Entrada::Sessao(r) => {
                        let eu = cliente.com_token(r.token.clone()).eu().await?;
                        Ok(Ok((r.token, eu)))
                    }
                    Entrada::Desafio(d) => Ok(Err(d.desafio)),
                }
            },
            |s, j, r| {
                j.set_login_senha(SharedString::new());
                match r {
                    Ok((token, eu)) => s.abrir_sessao(j, token, eu, cnpj),
                    Err(desafio) => dois_fatores::pedir_codigo(s, j, desafio, cnpj),
                }
            },
        );
    }

    /// Login concluido (com ou sem 2FA): sessao, CNPJ lembrado e a primeira tela.
    pub(crate) fn abrir_sessao(
        &self,
        j: &AppWindow,
        token: String,
        eu: dominio::auth::RespostaEu,
        cnpj: String,
    ) {
        let mut sessao = Sessao {
            token,
            eu,
            filial_ativa: None,
            filiais_empresa: Vec::new(),
        };
        // Global => "Todas as filiais" (None); senao a primeira filial atribuida.
        sessao.filial_ativa = sessao.filiais_disponiveis().first().and_then(|f| f.0);
        self.estado.borrow_mut().sessao = Some(sessao);
        self.lembrar_cnpj(j, cnpj);
        // Senha temporaria: so a troca (a API recusa o resto com SENHA_EXPIRADA).
        if self
            .estado
            .borrow()
            .sessao
            .as_ref()
            .is_some_and(|x| x.eu.trocar_senha)
        {
            j.set_tela_atual(para_ui(Tela::Senha));
            return;
        }
        self.mostrar_sessao(j);
        self.carregar_tela(j);
        self.carregar_filiais_da_empresa();
    }

    /// Atribuicao global alcanca todas as filiais ativas (como na API): o seletor as lista.
    pub(crate) fn carregar_filiais_da_empresa(&self) {
        let cliente = {
            let e = self.estado.borrow();
            match &e.sessao {
                Some(s) if s.global() && !s.eu.trocar_senha => e.cliente_sessao(),
                _ => None,
            }
        };
        let Some(c) = cliente else { return };
        self.carregar(async move { c.filiais().await }, |s, j, filiais| {
            if let Some(sessao) = s.estado.borrow_mut().sessao.as_mut() {
                sessao.filiais_empresa = filiais
                    .into_iter()
                    .filter(|f| f.ativa)
                    .map(|f| (f.id, f.nome))
                    .collect();
            }
            s.mostrar_sessao(j);
        });
    }

    /// Guarda o CNPJ do login na configuracao, junto da URL (so se ja ha configuracao salva).
    fn lembrar_cnpj(&self, j: &AppWindow, cnpj: String) {
        let mut e = self.estado.borrow_mut();
        if e.config.cnpj == cnpj {
            return;
        }
        e.config.cnpj = cnpj;
        if e.persistir && e.config.salvar_em(&e.caminho).is_err() {
            j.set_aviso("FALHA_AO_SALVAR".into());
        }
    }

    /// Adapta `f(shell, janela, arg)` a um callback da UI.
    pub(crate) fn com<A>(
        &self,
        f: impl Fn(&Shell, &AppWindow, A) + 'static,
    ) -> impl Fn(A) + 'static {
        let s = self.clone();
        move |a| {
            if let Some(j) = s.janela.upgrade() {
                f(&s, &j, a);
            }
        }
    }

    /// Roda `tarefa` no tokio com o formulario ocupado (uma requisicao por vez).
    fn executar<T: Send + 'static>(
        &self,
        tarefa: impl Future<Output = Result<T, ErroCliente>> + Send + 'static,
        ao_concluir: impl FnOnce(&Shell, &AppWindow, T) + 'static,
    ) {
        self.rodar(Modo::Envio(&[]), tarefa, ao_concluir);
    }

    /// Como `executar`; erro da API num dos `campos` destaca o campo em vez do aviso.
    pub(crate) fn enviar<T: Send + 'static>(
        &self,
        campos: &'static [&'static str],
        tarefa: impl Future<Output = Result<T, ErroCliente>> + Send + 'static,
        ao_concluir: impl FnOnce(&Shell, &AppWindow, T) + 'static,
    ) {
        self.rodar(Modo::Envio(campos), tarefa, ao_concluir);
    }

    /// Carga de dados da tela: nao ocupa o formulario; liga `carregando`.
    pub(crate) fn carregar<T: Send + 'static>(
        &self,
        tarefa: impl Future<Output = Result<T, ErroCliente>> + Send + 'static,
        ao_concluir: impl FnOnce(&Shell, &AppWindow, T) + 'static,
    ) {
        self.rodar(Modo::Carga, tarefa, ao_concluir);
    }

    fn rodar<T: Send + 'static>(
        &self,
        modo: Modo,
        tarefa: impl Future<Output = Result<T, ErroCliente>> + Send + 'static,
        ao_concluir: impl FnOnce(&Shell, &AppWindow, T) + 'static,
    ) {
        let Some(j) = self.janela.upgrade() else {
            return;
        };
        let geracao = {
            let mut e = self.estado.borrow_mut();
            match modo {
                Modo::Envio(_) => {
                    if !e.form.iniciar_envio() {
                        return;
                    }
                    j.set_ocupado(true);
                    j.set_aviso(SharedString::new());
                    j.global::<ErroCampo>().set_campo(SharedString::new());
                }
                Modo::Carga => {
                    e.cargas += 1;
                    j.set_carregando(true);
                }
            }
            e.geracao
        };
        let tarefa = self.rt.spawn(tarefa);
        let s = self.clone();
        let agendado = slint::spawn_local(async move {
            let r = tarefa.await;
            if s.estado.borrow().geracao != geracao {
                return; // sessao encerrada no meio: resultado obsoleto
            }
            let Some(j) = s.janela.upgrade() else {
                return;
            };
            s.finalizar(&j, modo);
            match r {
                Ok(Ok(v)) => ao_concluir(&s, &j, v),
                Ok(Err(e)) => s.erro(&j, &e, modo),
                Err(_) => j.set_aviso("INESPERADO".into()),
            }
        });
        if agendado.is_err() {
            self.finalizar(&j, modo);
            j.set_aviso("INESPERADO".into());
        }
    }

    fn finalizar(&self, j: &AppWindow, modo: Modo) {
        let mut e = self.estado.borrow_mut();
        match modo {
            Modo::Envio(_) => {
                e.form.concluir();
                j.set_ocupado(false);
            }
            Modo::Carga => {
                e.cargas = e.cargas.saturating_sub(1);
                j.set_carregando(e.cargas > 0);
            }
        }
    }

    /// Erro tratado pela propria tela (ex.: devolvido como valor): aviso ou fim de sessao.
    pub(crate) fn aviso_de_erro(&self, j: &AppWindow, e: &ErroCliente) {
        self.erro(j, e, Modo::Carga);
    }

    /// Erro de envio tratado pela propria tela: no campo, se for um de `campos`.
    pub(crate) fn erro_de_envio(
        &self,
        j: &AppWindow,
        e: &ErroCliente,
        campos: &'static [&'static str],
    ) {
        self.erro(j, e, Modo::Envio(campos));
    }

    fn erro(&self, j: &AppWindow, e: &ErroCliente, modo: Modo) {
        let (chave, campo, efeito) = tratar_erro(e);
        if efeito == Efeito::EncerrarSessao && self.estado.borrow_mut().sessao.take().is_some() {
            return self.ir_para_login(j, "NAO_AUTENTICADO");
        }
        // A API diz que a senha e temporaria: a sessao so troca a senha ou sai.
        let trocar = efeito == Efeito::TrocarSenha
            && self
                .estado
                .borrow_mut()
                .sessao
                .as_mut()
                .map(|s| s.eu.trocar_senha = true)
                .is_some();
        if trocar {
            j.set_tela_atual(para_ui(Tela::Senha));
            return j.set_aviso(chave.into());
        }
        match (modo, campo) {
            (Modo::Envio(campos), Some(c)) if campos.contains(&c.as_str()) => {
                erro_campo(j, &c, &chave);
            }
            _ => j.set_aviso(chave.into()),
        }
    }

    /// Recarrega os dados da tela atual (navegacao ou troca de filial).
    pub(crate) fn carregar_tela(&self, j: &AppWindow) {
        match j.get_tela_atual() {
            crate::Tela::Inicio => inicio::carregar(self, j),
            crate::Tela::Empresa => empresa::carregar(self),
            crate::Tela::Filiais => filiais::carregar(self),
            crate::Tela::Usuarios => usuarios::carregar(self),
            crate::Tela::Perfis => perfis::carregar(self),
            crate::Tela::Auditoria => auditoria::carregar(self, j),
            crate::Tela::Produtos => produtos::carregar(self, j),
            crate::Tela::Parceiros => parceiros::carregar(self, j),
            crate::Tela::Estoque => estoque::carregar(self, j),
            crate::Tela::Notas => notas::carregar(self, j),
            crate::Tela::Transferencias => transferencias::carregar(self, j),
            crate::Tela::Colaboradores => colaboradores::carregar(self, j),
            crate::Tela::Relatorios => relatorios::carregar(self, j),
            _ => {}
        }
    }

    pub(crate) fn mostrar_sessao(&self, j: &AppWindow) {
        {
            let e = self.estado.borrow();
            let Some(s) = &e.sessao else { return };
            let todas = j.get_rotulo_todas_filiais();
            let filiais = s.filiais_disponiveis();
            let nomes: Vec<SharedString> = filiais
                .iter()
                .map(|(_, n)| {
                    if n == TODAS_AS_FILIAIS {
                        todas.clone()
                    } else {
                        n.into()
                    }
                })
                .collect();
            let indice = filiais
                .iter()
                .position(|(id, _)| *id == s.filial_ativa)
                .unwrap_or(0);
            let perfis: Vec<PerfilUi> =
                s.eu.atribuicoes
                    .iter()
                    .map(|a| PerfilUi {
                        perfil: a.perfil.as_str().into(),
                        filial: a.filial_nome.as_deref().unwrap_or_default().into(),
                    })
                    .collect();
            j.set_nome_empresa(s.eu.empresa.nome_fantasia.as_str().into());
            j.set_nome_usuario(s.eu.usuario.nome.as_str().into());
            j.set_filiais(modelo(nomes));
            j.set_filial_indice(i32::try_from(indice).unwrap_or(0));
            j.set_perfis(modelo(perfis));
            let pode = pode_editar_empresa(s);
            j.global::<crate::EmpresaUi>().set_pode_editar(pode);
            j.global::<crate::FiliaisUi>().set_pode_editar(pode);
        }
        self.atualizar_menu(j);
    }

    /// Recalcula o menu; se a tela atual saiu do menu, volta ao Inicio.
    fn atualizar_menu(&self, j: &AppWindow) {
        let e = self.estado.borrow();
        let Some(s) = &e.sessao else { return };
        let itens = itens_menu(s);
        if !itens.iter().any(|t| para_ui(*t) == j.get_tela_atual()) {
            j.set_tela_atual(para_ui(Tela::Inicio));
        }
        j.set_itens_menu(modelo(itens.into_iter().map(para_ui).collect()));
    }

    /// Encerra a sessao local: nova geracao descarta respostas pendentes e libera o formulario.
    fn ir_para_login(&self, j: &AppWindow, aviso: &str) {
        let mut e = self.estado.borrow_mut();
        e.sessao = None;
        e.desafio = None;
        e.geracao += 1;
        e.form.concluir();
        e.cargas = 0;
        e.empresa = None;
        e.filiais.clear();
        e.usuarios.clear();
        e.perfis.clear();
        e.colaboradores_livres.clear();
        e.auditoria = auditoria::Consulta::default();
        e.produtos = produtos::Consulta::default();
        e.parceiros = parceiros::Consulta::default();
        e.colaboradores = colaboradores::Consulta::default();
        e.estoque = estoque::Consulta::default();
        e.notas = notas::Consulta::default();
        e.transferencias = transferencias::Consulta::default();
        e.relatorios = relatorios::Consulta::default();
        e.itens = itens::Editor::default();
        e.documentos = documentos::Painel::default();
        drop(e);
        j.set_ocupado(false);
        j.set_carregando(false);
        j.global::<ErroCampo>().set_campo(SharedString::new());
        inicio::limpar(j);
        empresa::limpar(j);
        filiais::limpar(j);
        usuarios::limpar(j);
        senha::limpar(j);
        dois_fatores::limpar(j);
        perfis::limpar(j);
        auditoria::limpar(j);
        produtos::limpar(j);
        parceiros::limpar(j);
        colaboradores::limpar(j);
        estoque::limpar(j);
        notas::limpar(j);
        transferencias::limpar(j);
        relatorios::limpar(j);
        itens::limpar(j);
        documentos::limpar(j);
        j.set_confirmar_descarte(false);
        j.set_menu_usuario(false);
        j.set_login_senha(SharedString::new());
        j.set_itens_menu(modelo(Vec::new()));
        j.set_filiais(modelo(Vec::new()));
        j.set_perfis(modelo(Vec::new()));
        j.set_tela_atual(para_ui(Tela::Login));
        j.set_aviso(aviso.into());
    }
}

/// URL aparada se for http(s) valida.
fn url_valida(url: &str) -> Option<String> {
    let url = url.trim().to_owned();
    Config {
        url_api: url.clone(),
        ..Config::default()
    }
    .url_valida()
    .then_some(url)
}

/// Destaca `campo` com a mensagem de `chave` (validacao local ou erro da API).
pub(crate) fn erro_campo(j: &AppWindow, campo: &str, chave: &str) {
    let g = j.global::<ErroCampo>();
    g.set_chave(chave.into());
    g.set_campo(campo.into());
}

pub(crate) fn modelo<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

#[must_use]
pub fn para_ui(t: Tela) -> crate::Tela {
    use crate::Tela as U;
    match t {
        Tela::Configuracao => U::Configuracao,
        Tela::Login => U::Login,
        Tela::Senha => U::Senha,
        Tela::Inicio => U::Inicio,
        Tela::Empresa => U::Empresa,
        Tela::Filiais => U::Filiais,
        Tela::Produtos => U::Produtos,
        Tela::Parceiros => U::Parceiros,
        Tela::Estoque => U::Estoque,
        Tela::Notas => U::Notas,
        Tela::Transferencias => U::Transferencias,
        Tela::Colaboradores => U::Colaboradores,
        Tela::Relatorios => U::Relatorios,
        Tela::Usuarios => U::Usuarios,
        Tela::Perfis => U::Perfis,
        Tela::Auditoria => U::Auditoria,
        Tela::Sobre => U::Sobre,
    }
}
