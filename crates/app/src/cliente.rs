//! Cliente HTTP tipado da API; erros viram `ErroCliente` (chave de `Mensagens.erro`).
use dominio::{
    auditoria::{FiltroAuditoria, PaginaAuditoria, ResultadoVerificacao},
    auth::{PedidoLogin, RespostaEu, RespostaLogin},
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
    fornecedores::SituacaoEntrada,
    produtos::{
        FiltroParceiros, FiltroProdutos, MinimoEntrada, ParceiroEntrada, ParceiroSaida,
        ProdutoEntrada, ProdutoSaida,
    },
};
use reqwest::{Method, RequestBuilder, Response};
use serde::{Deserialize, de::DeserializeOwned};
use std::{fmt, time::Duration};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroCliente {
    #[error("{}", chave_codigo(*.codigo))]
    Api {
        codigo: CodigoErro,
        campo: Option<String>,
    },
    #[error("REDE")]
    Rede,
    #[error("INESPERADO")]
    Inesperado(u16),
}

/// Codigo em `SCREAMING_SNAKE_CASE` (mesmo formato do fio).
fn chave_codigo(c: CodigoErro) -> String {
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
}

impl fmt::Debug for Cliente {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cliente")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

type R<T> = Result<T, ErroCliente>;

impl Cliente {
    #[must_use]
    pub fn novo(url_api: &str) -> Cliente {
        // Erro = provider ja instalado (ignorar). Deprecado so por falta de PQ no ring.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        Cliente {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                // Redirecionamento poderia levar o token para outro host ou para http.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("cliente reqwest"),
            base: url_api.trim_end_matches('/').to_owned(),
            token: None,
            filial: None,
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
        let resp = r.send().await.map_err(|_| ErroCliente::Rede)?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status().as_u16();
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
    pub async fn logout(&self) -> R<()> {
        self.vazio(self.req(Method::POST, "/auth/logout")).await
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
    pub async fn situacao_parceiro(&self, id: Uuid, e: &SituacaoEntrada) -> R<ParceiroSaida> {
        self.json(
            self.req(Method::POST, &format!("/parceiros/{id}/situacao"))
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
