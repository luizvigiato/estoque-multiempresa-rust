//! Cliente HTTP tipado da API; erros viram `ErroCliente` (chave de `Mensagens.erro`).
use chrono::NaiveDate;
use dominio::{
    auditoria::{FiltroAuditoria, PaginaAuditoria, ResultadoVerificacao},
    auth::{
        CodigoDoisFatores, CodigosRecuperacao, ConfirmacaoDoisFatores, DesafioLogin,
        InicioDoisFatores, NovaSenha, PedidoLogin, RespostaEu, RespostaLogin, SenhaDoisFatores,
        TrocaSenha,
    },
    cadastros::{
        AtribuicoesEntrada, EmpresaEntrada, EmpresaSaida, FilialAtualizacao, FilialEntrada,
        FilialSaida, PerfilEntrada, PerfilSaida, UsuarioEntrada, UsuarioSaida,
    },
    erros::CodigoErro,
    estoque::{
        AjusteEntrada, EstornoEntrada, FiltroNotas, FiltroSaldos, FiltroTransferencias, LoteSaldo,
        MovimentacaoSaida, NotaEntrada, NotaSaida, PaginaNotas, RecebimentoEntrada, SaldoSaida,
        TransferenciaEntrada, TransferenciaSaida,
    },
    fornecedores::{
        AvaliacaoEntrada, AvaliacaoSaida, ConfigQualidade, DocumentoSaida, MesQualidade,
        QualidadeFornecedor, SituacaoEntrada, TipoEntidadeDocumento,
    },
    produtos::{
        FiltroParceiros, FiltroProdutos, MinimoEntrada, ParceiroEntrada, ParceiroSaida,
        ProdutoEntrada, ProdutoSaida,
    },
    relatorios::{FiltroRelatorio, Painel, Tabela, TipoRelatorio},
    rh::{
        CancelamentoEntrada, ColaboradorEntrada, ColaboradorSaida, FeriasEntrada, FeriasSaida,
        FiltroColaboradores, SensiveisEntrada, SensiveisSaida, SituacaoColaboradorEntrada,
    },
};
use reqwest::{
    Method, RequestBuilder, Response,
    header::CONTENT_DISPOSITION,
    multipart::{Form, Part},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{fmt, time::Duration};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroCliente {
    #[error("{}", codigo_fio(*.codigo))]
    Api {
        codigo: CodigoErro,
        campo: Option<String>,
    },
    #[error("REDE")]
    Rede,
    #[error("INESPERADO")]
    Inesperado(u16),
    /// A API (408) ou o cliente desistiu de esperar a resposta.
    #[error("PRAZO_ESGOTADO")]
    Prazo,
    /// Arquivo local que nao deu para ler ou gravar.
    #[error("ARQUIVO_FALHOU")]
    Arquivo,
    /// O sistema nao tem certificados de CA (ex.: falta `ca-certificates`): sem eles nao ha HTTPS.
    #[error("SEM_CERTIFICADOS")]
    SemCertificados,
}

/// Enum como vai no fio (ex.: `SCREAMING_SNAKE_CASE` dos erros, `snake_case` dos relatorios).
fn codigo_fio(c: impl Serialize) -> String {
    serde_json::to_value(c)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

#[derive(Deserialize)]
struct CorpoErro {
    codigo: CodigoErro,
    campo: Option<String>,
}

#[derive(Clone)]
pub struct Cliente {
    http: reqwest::Client,
    base: String,
    token: Option<String>,
    filial: Option<Uuid>,
    sem_certificados: bool,
}

impl fmt::Debug for Cliente {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cliente")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

type R<T> = Result<T, ErroCliente>;

fn construtor() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        // Redirecionamento poderia levar o token para outro host ou para http.
        .redirect(reqwest::redirect::Policy::none())
}

/// Resposta de `POST /auth/login`: sessao, ou desafio do 2FA (202) a trocar por
/// `segundo_fator`. Sem `Debug`: carrega o token ou o desafio.
pub enum Entrada {
    Sessao(RespostaLogin),
    Desafio(DesafioLogin),
}

/// Arquivo de ate 10 MB em link lento (a API da 120 s ao envio) ou relatorio grande (a API
/// corta em 30 s): os 10 s padrao do cliente nao bastam.
const PRAZO_ARQUIVO: Duration = Duration::from_secs(120);

/// Nome do arquivo em `Content-Disposition` (`filename="..."`, que a API ja manda so em ASCII
/// seguro), sem caminho.
fn nome_anexo(disposicao: &str) -> Option<&str> {
    let nome = disposicao.split("filename=\"").nth(1)?.split('"').next()?;
    let nome = nome.rsplit(['/', '\\']).next()?;
    (!nome.is_empty() && nome != "." && nome != "..").then_some(nome)
}

fn entidade_texto(e: TipoEntidadeDocumento) -> &'static str {
    match e {
        TipoEntidadeDocumento::Parceiro => "parceiro",
        TipoEntidadeDocumento::Nota => "nota",
        TipoEntidadeDocumento::Colaborador => "colaborador",
        TipoEntidadeDocumento::Produto => "produto",
    }
}

impl Cliente {
    #[must_use]
    pub fn novo(url_api: &str) -> Cliente {
        // Erro = provider ja instalado (ignorar). Deprecado so por falta de PQ no ring.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        match construtor().build() {
            Ok(http) => Cliente {
                http,
                base: url_api.trim_end_matches('/').to_owned(),
                token: None,
                filial: None,
                sem_certificados: false,
            },
            // So falha ao carregar os certificados do sistema: o app abre e cada pedido avisa.
            Err(_) => Cliente::sem_certificados(url_api),
        }
    }

    fn sem_certificados(url_api: &str) -> Cliente {
        Cliente {
            // Raizes vazias nao leem o sistema; o cliente nunca chega a enviar (ver `enviar`).
            http: construtor()
                .tls_certs_only([])
                .build()
                .expect("cliente reqwest sem raizes"),
            base: url_api.trim_end_matches('/').to_owned(),
            token: None,
            filial: None,
            sem_certificados: true,
        }
    }

    #[must_use]
    pub fn com_token(&self, token: String) -> Cliente {
        Cliente {
            token: Some(token),
            ..self.clone()
        }
    }

    #[must_use]
    pub fn com_filial(&self, filial: Option<Uuid>) -> Cliente {
        Cliente {
            filial,
            ..self.clone()
        }
    }

    fn req(&self, metodo: Method, caminho: &str) -> RequestBuilder {
        let mut r = self.http.request(metodo, format!("{}{caminho}", self.base));
        if let Some(t) = &self.token {
            r = r.bearer_auth(t);
        }
        if let Some(f) = self.filial {
            r = r.header("X-Filial-Id", f.to_string());
        }
        r
    }

    async fn enviar(&self, r: RequestBuilder) -> R<Response> {
        if self.sem_certificados {
            return Err(ErroCliente::SemCertificados);
        }
        let resp = r.send().await.map_err(|e| {
            if e.is_timeout() {
                ErroCliente::Prazo
            } else {
                ErroCliente::Rede
            }
        })?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status().as_u16();
        if status == 408 {
            return Err(ErroCliente::Prazo);
        }
        match resp.json::<CorpoErro>().await {
            Ok(e) => Err(ErroCliente::Api {
                codigo: e.codigo,
                campo: e.campo,
            }),
            Err(_) => Err(ErroCliente::Inesperado(status)),
        }
    }

    async fn json<T: DeserializeOwned>(&self, r: RequestBuilder) -> R<T> {
        let resp = self.enviar(r).await?;
        let status = resp.status().as_u16();
        resp.json()
            .await
            .map_err(|_| ErroCliente::Inesperado(status))
    }

    async fn vazio(&self, r: RequestBuilder) -> R<()> {
        self.enviar(r).await.map(|_| ())
    }

    pub async fn saude(&self) -> R<()> {
        self.vazio(self.req(Method::GET, "/saude")).await
    }
    pub async fn login(&self, p: &PedidoLogin) -> R<RespostaLogin> {
        self.json(self.req(Method::POST, "/auth/login").json(p))
            .await
    }
    /// Login que aceita 2FA (`login` trata o 202 como resposta inesperada).
    pub async fn entrar(&self, p: &PedidoLogin) -> R<Entrada> {
        let resp = self
            .enviar(self.req(Method::POST, "/auth/login").json(p))
            .await?;
        let status = resp.status().as_u16();
        let inesperado = |_| ErroCliente::Inesperado(status);
        if status == 202 {
            resp.json().await.map(Entrada::Desafio).map_err(inesperado)
        } else {
            resp.json().await.map(Entrada::Sessao).map_err(inesperado)
        }
    }
    pub async fn segundo_fator(&self, p: &CodigoDoisFatores) -> R<RespostaLogin> {
        self.json(self.req(Method::POST, "/auth/2fa").json(p)).await
    }
    pub async fn iniciar_2fa(&self, p: &SenhaDoisFatores) -> R<InicioDoisFatores> {
        self.json(self.req(Method::POST, "/auth/2fa/iniciar").json(p))
            .await
    }
    pub async fn confirmar_2fa(&self, p: &ConfirmacaoDoisFatores) -> R<CodigosRecuperacao> {
        self.json(self.req(Method::POST, "/auth/2fa/confirmar").json(p))
            .await
    }
    pub async fn desativar_2fa(&self, p: &SenhaDoisFatores) -> R<()> {
        self.vazio(self.req(Method::POST, "/auth/2fa/desativar").json(p))
            .await
    }
    pub async fn remover_2fa(&self, id: Uuid) -> R<()> {
        self.vazio(self.req(Method::POST, &format!("/usuarios/{id}/2fa/remover")))
            .await
    }
    pub async fn logout(&self) -> R<()> {
        self.vazio(self.req(Method::POST, "/auth/logout")).await
    }
    pub async fn trocar_senha(&self, p: &TrocaSenha) -> R<()> {
        self.vazio(self.req(Method::POST, "/auth/senha").json(p))
            .await
    }
    pub async fn eu(&self) -> R<RespostaEu> {
        self.json(self.req(Method::GET, "/auth/eu")).await
    }
    pub async fn empresa(&self) -> R<EmpresaSaida> {
        self.json(self.req(Method::GET, "/empresa")).await
    }
    pub async fn atualizar_empresa(&self, e: &EmpresaEntrada) -> R<EmpresaSaida> {
        self.json(self.req(Method::PUT, "/empresa").json(e)).await
    }
    pub async fn filiais(&self) -> R<Vec<FilialSaida>> {
        self.json(self.req(Method::GET, "/filiais")).await
    }
    pub async fn criar_filial(&self, e: &FilialEntrada) -> R<FilialSaida> {
        self.json(self.req(Method::POST, "/filiais").json(e)).await
    }
    pub async fn atualizar_filial(&self, id: Uuid, e: &FilialAtualizacao) -> R<FilialSaida> {
        self.json(self.req(Method::PUT, &format!("/filiais/{id}")).json(e))
            .await
    }
    pub async fn perfis(&self) -> R<Vec<PerfilSaida>> {
        self.json(self.req(Method::GET, "/perfis")).await
    }
    pub async fn criar_perfil(&self, e: &PerfilEntrada) -> R<PerfilSaida> {
        self.json(self.req(Method::POST, "/perfis").json(e)).await
    }
    pub async fn atualizar_perfil(&self, id: Uuid, e: &PerfilEntrada) -> R<PerfilSaida> {
        self.json(self.req(Method::PUT, &format!("/perfis/{id}")).json(e))
            .await
    }
    pub async fn excluir_perfil(&self, id: Uuid) -> R<()> {
        self.vazio(self.req(Method::DELETE, &format!("/perfis/{id}")))
            .await
    }
    pub async fn usuarios(&self) -> R<Vec<UsuarioSaida>> {
        self.json(self.req(Method::GET, "/usuarios")).await
    }
    pub async fn criar_usuario(&self, e: &UsuarioEntrada) -> R<UsuarioSaida> {
        self.json(self.req(Method::POST, "/usuarios").json(e)).await
    }
    pub async fn atualizar_atribuicoes(&self, id: Uuid, e: &AtribuicoesEntrada) -> R<UsuarioSaida> {
        self.json(
            self.req(Method::PUT, &format!("/usuarios/{id}/atribuicoes"))
                .json(e),
        )
        .await
    }
    pub async fn desativar_usuario(&self, id: Uuid) -> R<UsuarioSaida> {
        self.json(self.req(Method::POST, &format!("/usuarios/{id}/desativar")))
            .await
    }
    pub async fn redefinir_senha(&self, id: Uuid, p: &NovaSenha) -> R<()> {
        self.vazio(
            self.req(Method::POST, &format!("/usuarios/{id}/senha"))
                .json(p),
        )
        .await
    }
    pub async fn reativar_usuario(&self, id: Uuid) -> R<UsuarioSaida> {
        self.json(self.req(Method::POST, &format!("/usuarios/{id}/reativar")))
            .await
    }
    pub async fn auditoria(&self, f: &FiltroAuditoria) -> R<PaginaAuditoria> {
        self.json(self.req(Method::GET, "/auditoria").query(f))
            .await
    }
    pub async fn verificar_auditoria(&self) -> R<ResultadoVerificacao> {
        self.json(self.req(Method::GET, "/auditoria/verificar"))
            .await
    }

    pub async fn produtos(&self, f: &FiltroProdutos) -> R<Vec<ProdutoSaida>> {
        self.json(self.req(Method::GET, "/produtos").query(f)).await
    }
    pub async fn produto(&self, id: Uuid) -> R<ProdutoSaida> {
        self.json(self.req(Method::GET, &format!("/produtos/{id}")))
            .await
    }
    pub async fn criar_produto(&self, e: &ProdutoEntrada) -> R<ProdutoSaida> {
        self.json(self.req(Method::POST, "/produtos").json(e)).await
    }
    pub async fn atualizar_produto(&self, id: Uuid, e: &ProdutoEntrada) -> R<ProdutoSaida> {
        self.json(self.req(Method::PUT, &format!("/produtos/{id}")).json(e))
            .await
    }
    /// Minimo do produto na filial ativa (204).
    pub async fn definir_minimo(&self, id: Uuid, e: &MinimoEntrada) -> R<()> {
        self.vazio(
            self.req(Method::PUT, &format!("/produtos/{id}/minimo"))
                .json(e),
        )
        .await
    }
    pub async fn parceiros(&self, f: &FiltroParceiros) -> R<Vec<ParceiroSaida>> {
        self.json(self.req(Method::GET, "/parceiros").query(f))
            .await
    }
    pub async fn criar_parceiro(&self, e: &ParceiroEntrada) -> R<ParceiroSaida> {
        self.json(self.req(Method::POST, "/parceiros").json(e))
            .await
    }
    pub async fn atualizar_parceiro(&self, id: Uuid, e: &ParceiroEntrada) -> R<ParceiroSaida> {
        self.json(self.req(Method::PUT, &format!("/parceiros/{id}")).json(e))
            .await
    }
    pub async fn mudar_situacao(&self, id: Uuid, e: &SituacaoEntrada) -> R<ParceiroSaida> {
        self.json(
            self.req(Method::POST, &format!("/parceiros/{id}/situacao"))
                .json(e),
        )
        .await
    }
    pub async fn produtos_do_fornecedor(&self, id: Uuid) -> R<Vec<ProdutoSaida>> {
        self.json(self.req(Method::GET, &format!("/parceiros/{id}/produtos")))
            .await
    }
    /// Substitui o conjunto de produtos fornecidos (204).
    pub async fn definir_produtos_do_fornecedor(&self, id: Uuid, produtos: &[Uuid]) -> R<()> {
        self.vazio(
            self.req(Method::PUT, &format!("/parceiros/{id}/produtos"))
                .json(produtos),
        )
        .await
    }
    pub async fn avaliar(&self, id: Uuid, e: &AvaliacaoEntrada) -> R<AvaliacaoSaida> {
        self.json(
            self.req(Method::POST, &format!("/parceiros/{id}/avaliacoes"))
                .json(e),
        )
        .await
    }
    pub async fn avaliacoes(&self, id: Uuid) -> R<Vec<AvaliacaoSaida>> {
        self.json(self.req(Method::GET, &format!("/parceiros/{id}/avaliacoes")))
            .await
    }
    pub async fn qualidade(&self, id: Uuid) -> R<QualidadeFornecedor> {
        self.json(self.req(Method::GET, &format!("/parceiros/{id}/qualidade")))
            .await
    }
    pub async fn historico_qualidade(&self, id: Uuid) -> R<Vec<MesQualidade>> {
        self.json(self.req(Method::GET, &format!("/parceiros/{id}/qualidade/historico")))
            .await
    }
    pub async fn ranking_qualidade(&self) -> R<Vec<QualidadeFornecedor>> {
        self.json(self.req(Method::GET, "/fornecedores/qualidade"))
            .await
    }
    pub async fn config_qualidade(&self) -> R<ConfigQualidade> {
        self.json(self.req(Method::GET, "/empresa/qualidade")).await
    }
    pub async fn definir_config_qualidade(&self, e: &ConfigQualidade) -> R<ConfigQualidade> {
        self.json(self.req(Method::PUT, "/empresa/qualidade").json(e))
            .await
    }
    pub async fn documentos(
        &self,
        entidade: TipoEntidadeDocumento,
        id: Uuid,
    ) -> R<Vec<DocumentoSaida>> {
        self.json(self.req(Method::GET, "/documentos").query(&[
            ("entidade", entidade_texto(entidade).to_owned()),
            ("entidade_id", id.to_string()),
        ]))
        .await
    }
    /// Documentos de parceiro com validade ate hoje + `dias` (vencidos inclusive).
    pub async fn documentos_vencendo(&self, dias: i32) -> R<Vec<DocumentoSaida>> {
        self.json(
            self.req(Method::GET, "/documentos/vencendo")
                .query(&[("dias", dias)]),
        )
        .await
    }
    /// Multipart na ordem que a API exige: metadados primeiro, `arquivo` por ultimo.
    pub async fn enviar_documento(
        &self,
        entidade: TipoEntidadeDocumento,
        id: Uuid,
        tipo: &str,
        validade: Option<NaiveDate>,
        nome: &str,
        bytes: Vec<u8>,
    ) -> R<DocumentoSaida> {
        let mut form = Form::new()
            .text("entidade", entidade_texto(entidade))
            .text("entidade_id", id.to_string())
            .text("tipo", tipo.to_owned());
        if let Some(v) = validade {
            form = form.text("validade", v.format("%Y-%m-%d").to_string());
        }
        let form = form.part("arquivo", Part::bytes(bytes).file_name(nome.to_owned()));
        self.json(
            self.req(Method::POST, "/documentos")
                .timeout(PRAZO_ARQUIVO)
                .multipart(form),
        )
        .await
    }
    /// Bytes do documento (a API audita o download).
    pub async fn baixar_documento(&self, id: Uuid) -> R<Vec<u8>> {
        let resp = self
            .enviar(
                self.req(Method::GET, &format!("/documentos/{id}/conteudo"))
                    .timeout(PRAZO_ARQUIVO),
            )
            .await?;
        let status = resp.status().as_u16();
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|_| ErroCliente::Inesperado(status))
    }
    pub async fn remover_documento(&self, id: Uuid) -> R<()> {
        self.vazio(self.req(Method::DELETE, &format!("/documentos/{id}")))
            .await
    }
    /// Cartoes do painel da filial ativa (`None` = sem permissao).
    pub async fn painel(&self) -> R<Painel> {
        self.json(self.req(Method::GET, "/painel")).await
    }
    /// Previa do relatorio (JSON; o `formato` do filtro e ignorado).
    pub async fn relatorio(&self, tipo: TipoRelatorio, f: &FiltroRelatorio) -> R<Tabela> {
        let f = FiltroRelatorio {
            formato: dominio::relatorios::FormatoRelatorio::Json,
            ..f.clone()
        };
        let caminho = format!("/relatorios/{}", codigo_fio(tipo));
        self.json(
            self.req(Method::GET, &caminho)
                .query(&f)
                .timeout(PRAZO_ARQUIVO),
        )
        .await
    }
    /// Arquivo do relatorio no `formato` do filtro (a API audita): `(nome do arquivo, bytes)`.
    pub async fn exportar_relatorio(
        &self,
        tipo: TipoRelatorio,
        f: &FiltroRelatorio,
    ) -> R<(String, Vec<u8>)> {
        let caminho = format!("/relatorios/{}", codigo_fio(tipo));
        let resp = self
            .enviar(
                self.req(Method::GET, &caminho)
                    .query(f)
                    .timeout(PRAZO_ARQUIVO),
            )
            .await?;
        let status = resp.status().as_u16();
        let nome = resp
            .headers()
            .get(CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(nome_anexo)
            .map_or_else(
                || format!("{}.{}", codigo_fio(tipo), codigo_fio(f.formato)),
                str::to_owned,
            );
        let bytes = resp
            .bytes()
            .await
            .map_err(|_| ErroCliente::Inesperado(status))?;
        Ok((nome, bytes.to_vec()))
    }
    pub async fn colaboradores(&self, f: &FiltroColaboradores) -> R<Vec<ColaboradorSaida>> {
        self.json(self.req(Method::GET, "/colaboradores").query(f))
            .await
    }
    pub async fn colaborador(&self, id: Uuid) -> R<ColaboradorSaida> {
        self.json(self.req(Method::GET, &format!("/colaboradores/{id}")))
            .await
    }
    pub async fn criar_colaborador(&self, e: &ColaboradorEntrada) -> R<ColaboradorSaida> {
        self.json(self.req(Method::POST, "/colaboradores").json(e))
            .await
    }
    /// `cpf` None mantem o atual (enviar exige `rh.dados_sensiveis` global).
    pub async fn atualizar_colaborador(
        &self,
        id: Uuid,
        e: &ColaboradorEntrada,
    ) -> R<ColaboradorSaida> {
        self.json(
            self.req(Method::PUT, &format!("/colaboradores/{id}"))
                .json(e),
        )
        .await
    }
    pub async fn situacao_colaborador(
        &self,
        id: Uuid,
        e: &SituacaoColaboradorEntrada,
    ) -> R<ColaboradorSaida> {
        self.json(
            self.req(Method::POST, &format!("/colaboradores/{id}/situacao"))
                .json(e),
        )
        .await
    }
    /// Dados sensiveis (a API audita cada leitura como `ver_sensivel`).
    pub async fn sensiveis(&self, id: Uuid) -> R<SensiveisSaida> {
        self.json(self.req(Method::GET, &format!("/colaboradores/{id}/sensiveis")))
            .await
    }
    /// Substitui RG, salario e dados bancarios (ausente = apaga; 204).
    pub async fn definir_sensiveis(&self, id: Uuid, e: &SensiveisEntrada) -> R<()> {
        self.vazio(
            self.req(Method::PUT, &format!("/colaboradores/{id}/sensiveis"))
                .json(e),
        )
        .await
    }
    /// Periodos do colaborador (cancelados inclusive), mais recentes primeiro.
    pub async fn ferias(&self, colaborador: Uuid) -> R<Vec<FeriasSaida>> {
        self.json(self.req(Method::GET, &format!("/colaboradores/{colaborador}/ferias")))
            .await
    }
    pub async fn registrar_ferias(&self, colaborador: Uuid, e: &FeriasEntrada) -> R<FeriasSaida> {
        self.json(
            self.req(
                Method::POST,
                &format!("/colaboradores/{colaborador}/ferias"),
            )
            .json(e),
        )
        .await
    }
    pub async fn cancelar_ferias(&self, id: Uuid, e: &CancelamentoEntrada) -> R<FeriasSaida> {
        self.json(
            self.req(Method::POST, &format!("/ferias/{id}/cancelar"))
                .json(e),
        )
        .await
    }
    pub async fn notas(&self, f: &FiltroNotas) -> R<PaginaNotas> {
        self.json(self.req(Method::GET, "/notas").query(f)).await
    }
    pub async fn nota(&self, id: Uuid) -> R<NotaSaida> {
        self.json(self.req(Method::GET, &format!("/notas/{id}")))
            .await
    }
    pub async fn criar_nota(&self, e: &NotaEntrada) -> R<NotaSaida> {
        self.json(self.req(Method::POST, "/notas").json(e)).await
    }
    pub async fn estornar_nota(&self, id: Uuid, e: &EstornoEntrada) -> R<NotaSaida> {
        self.json(
            self.req(Method::POST, &format!("/notas/{id}/estornar"))
                .json(e),
        )
        .await
    }
    pub async fn saldos(&self, f: &FiltroSaldos) -> R<Vec<SaldoSaida>> {
        self.json(self.req(Method::GET, "/estoque/saldos").query(f))
            .await
    }
    pub async fn lotes(&self, produto_id: Uuid) -> R<Vec<LoteSaldo>> {
        self.json(
            self.req(Method::GET, "/estoque/lotes")
                .query(&[("produto_id", produto_id)]),
        )
        .await
    }
    /// Numeros de serie em estoque na filial ativa.
    pub async fn series(&self, produto_id: Uuid) -> R<Vec<String>> {
        self.json(
            self.req(Method::GET, "/estoque/series")
                .query(&[("produto_id", produto_id)]),
        )
        .await
    }
    pub async fn ajustar(&self, e: &AjusteEntrada) -> R<MovimentacaoSaida> {
        self.json(self.req(Method::POST, "/estoque/ajustes").json(e))
            .await
    }
    pub async fn linha_do_tempo(
        &self,
        produto_id: Uuid,
        serie: Option<&str>,
    ) -> R<Vec<MovimentacaoSaida>> {
        let r = self.req(
            Method::GET,
            &format!("/produtos/{produto_id}/linha-do-tempo"),
        );
        self.json(match serie {
            Some(s) => r.query(&[("serie", s)]),
            None => r,
        })
        .await
    }
    pub async fn transferencias(&self, f: &FiltroTransferencias) -> R<Vec<TransferenciaSaida>> {
        self.json(self.req(Method::GET, "/transferencias").query(f))
            .await
    }
    pub async fn transferencia(&self, id: Uuid) -> R<TransferenciaSaida> {
        self.json(self.req(Method::GET, &format!("/transferencias/{id}")))
            .await
    }
    pub async fn criar_transferencia(&self, e: &TransferenciaEntrada) -> R<TransferenciaSaida> {
        self.json(self.req(Method::POST, "/transferencias").json(e))
            .await
    }
    pub async fn receber_transferencia(
        &self,
        id: Uuid,
        e: &RecebimentoEntrada,
    ) -> R<TransferenciaSaida> {
        self.json(
            self.req(Method::POST, &format!("/transferencias/{id}/receber"))
                .json(e),
        )
        .await
    }
    pub async fn cancelar_transferencia(&self, id: Uuid) -> R<TransferenciaSaida> {
        self.json(self.req(Method::POST, &format!("/transferencias/{id}/cancelar")))
            .await
    }
    pub async fn em_transito(&self) -> R<Vec<TransferenciaSaida>> {
        self.json(self.req(Method::GET, "/estoque/em-transito"))
            .await
    }
}

#[cfg(test)]
mod testes {
    #[test]
    fn sem_certificados_vira_erro() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let c = super::Cliente::sem_certificados("https://exemplo.invalido");
        let e = pollster::block_on(c.empresa()).unwrap_err();
        assert!(matches!(e, super::ErroCliente::SemCertificados));
        assert_eq!(e.to_string(), "SEM_CERTIFICADOS");
    }

    use super::nome_anexo;

    #[test]
    fn nome_do_anexo() {
        let d = "attachment; filename=\"vencendo-2026-12-16.pdf\"; \
                 filename*=UTF-8''vencendo-2026-12-16.pdf";
        assert_eq!(nome_anexo(d), Some("vencendo-2026-12-16.pdf"));
        assert_eq!(
            nome_anexo("attachment; filename=\"../a/b.csv\""),
            Some("b.csv")
        );
        assert_eq!(nome_anexo("attachment; filename=\"..\""), None);
        assert_eq!(nome_anexo("attachment"), None);
    }
}
