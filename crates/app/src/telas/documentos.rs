//! Painel de documentos (global `DocumentosUi`), usado na aba Documentos do fornecedor e do
//! colaborador e nos anexos da nota: lista (`GET /documentos`), envio (`POST`, multipart), download
//! (`GET .../conteudo`, auditado pela API) e remocao com confirmacao (`DELETE`).
//!
//! Os dialogos de arquivo e a leitura/gravacao rodam fora da thread da UI (`spawn_blocking`).
use super::estoque::data_hora;
use super::shell::{Shell, erro_campo, modelo};
use crate::cliente::ErroCliente;
use crate::formato::data_de_texto;
use crate::{AppWindow, DocumentosUi, LinhaDocumento};
use chrono::{Local, NaiveDate};
use dominio::{
    erros::CodigoErro,
    fornecedores::{DocumentoSaida, TipoEntidadeDocumento},
};
use slint::{ComponentHandle, SharedString};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// Teto por arquivo (o mesmo da API).
const LIMITE: u64 = 10 * 1024 * 1024;

/// Ate quantos dias antes de vencer o selo fica ambar.
const DIAS_ALERTA: i64 = 30;

/// Valores de `tipo` na ordem de `DocumentosUi.opcoes-tipo` (fornecedor e nota).
const TIPOS: [&str; 5] = ["certidao", "contrato", "xml_nfe", "danfe", "outro"];

/// Idem para colaborador (`DocumentosUi.rh`).
const TIPOS_RH: [&str; 6] = ["contrato", "rg", "ctps", "atestado", "comprovante", "outro"];

/// Opcoes do combo de tipo para a entidade.
#[must_use]
pub fn tipos(entidade: TipoEntidadeDocumento) -> &'static [&'static str] {
    match entidade {
        TipoEntidadeDocumento::Colaborador => &TIPOS_RH,
        TipoEntidadeDocumento::Parceiro | TipoEntidadeDocumento::Nota => &TIPOS,
        TipoEntidadeDocumento::Produto => &["foto"],
    }
}

/// Selecao de arquivo para enviar e destino do download (dialogos nativos no app; falso nos
/// testes). Chamado fora da thread da UI: pode bloquear.
pub trait Arquivos: Send + Sync {
    fn escolher(&self) -> Option<PathBuf>;
    fn salvar_como(&self, nome: &str) -> Option<PathBuf>;
}

/// Dialogos nativos (`rfd`; no Linux, o portal do desktop).
// shortcut: sem portal XDG o dialogo devolve None e o clique nao faz nada, avisar o usuario
// (ou cair para outro backend do rfd) se aparecer desktop Linux sem portal.
pub struct ArquivosNativos;

impl Arquivos for ArquivosNativos {
    // API assincrona: no macOS o dialogo vai para a thread principal sozinho; aqui so se espera.
    fn escolher(&self) -> Option<PathBuf> {
        pollster::block_on(
            rfd::AsyncFileDialog::new()
                .add_filter("PDF, XML, PNG, JPEG", &["pdf", "xml", "png", "jpg", "jpeg"])
                .pick_file(),
        )
        .map(|f| f.path().to_owned())
    }
    fn salvar_como(&self, nome: &str) -> Option<PathBuf> {
        pollster::block_on(rfd::AsyncFileDialog::new().set_file_name(nome).save_file())
            .map(|f| f.path().to_owned())
    }
}

/// Dono da lista aberta e o arquivo escolhido no dialogo de envio.
#[derive(Default)]
pub(crate) struct Painel {
    alvo: Option<(TipoEntidadeDocumento, Uuid)>,
    docs: Vec<DocumentoSaida>,
    arquivo: Option<PathBuf>,
    /// Muda a cada painel aberto: respostas de um painel anterior sao descartadas.
    geracao: u64,
}

/// Tamanho em pt-BR, base 1024, uma casa sem zero a direita: `1536` -> "1,5 KB".
#[must_use]
pub fn tamanho_legivel(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let mut unidade = 1024;
    for nome in ["KB", "MB", "GB"] {
        let decimos = (bytes.saturating_mul(10) + unidade / 2) / unidade;
        if decimos < 10240 || nome == "GB" {
            return match decimos % 10 {
                0 => format!("{} {nome}", decimos / 10),
                d => format!("{},{d} {nome}", decimos / 10),
            };
        }
        unidade *= 1024;
    }
    unreachable!()
}

/// `(vencimento, dias)`: 0 sem validade, 1 vencido, 2 vence em ate 30 dias, 3 em dia.
#[must_use]
pub fn vencimento(validade: Option<NaiveDate>, hoje: NaiveDate) -> (i32, i32) {
    let Some(v) = validade else { return (0, 0) };
    let dias = (v - hoje).num_days();
    let estado = match dias {
        ..0 => 1,
        0..=DIAS_ALERTA => 2,
        _ => 3,
    };
    (estado, i32::try_from(dias).unwrap_or(i32::MAX))
}

/// Nome sugerido no "Salvar como": so o nome (sem pastas) e sem caracteres que algum sistema
/// recusa; o nome vem da API e nao decide onde gravar.
#[must_use]
pub fn nome_para_salvar(nome: &str) -> String {
    let base = nome.rsplit(['/', '\\']).next().unwrap_or_default();
    let limpo: String = base
        .chars()
        .map(|c| {
            if c.is_control() || ":*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    match limpo.trim_matches([' ', '.']) {
        "" => "documento".to_owned(),
        t => t.to_owned(),
    }
}

fn grande_demais() -> ErroCliente {
    ErroCliente::Api {
        codigo: CodigoErro::ArquivoGrandeDemais,
        campo: Some("arquivo".into()),
    }
}

/// Tamanho do arquivo escolhido (so os metadados; nada e lido).
fn tamanho_aceito(caminho: &Path, limite: u64) -> Result<u64, ErroCliente> {
    let t = std::fs::metadata(caminho)
        .map_err(|_| ErroCliente::Arquivo)?
        .len();
    if t > limite {
        Err(grande_demais())
    } else {
        Ok(t)
    }
}

/// Nome e bytes para enviar, lidos uma vez e nunca mais que `limite` (o arquivo pode ter
/// crescido depois de escolhido).
pub(crate) fn ler(caminho: &Path, limite: u64) -> Result<(String, Vec<u8>), ErroCliente> {
    let tamanho = tamanho_aceito(caminho, limite)?;
    let arquivo = File::open(caminho).map_err(|_| ErroCliente::Arquivo)?;
    let mut bytes = Vec::with_capacity(usize::try_from(tamanho).unwrap_or_default());
    arquivo
        .take(limite + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ErroCliente::Arquivo)?;
    if bytes.len() as u64 > limite {
        return Err(grande_demais());
    }
    Ok((nome_do_arquivo(caminho), bytes))
}

fn nome_do_arquivo(caminho: &Path) -> String {
    caminho
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn linha(d: &DocumentoSaida, hoje: NaiveDate) -> LinhaDocumento {
    let (vencimento, dias) = vencimento(d.validade, hoje);
    LinhaDocumento {
        id: d.id.to_string().into(),
        tipo: d.tipo.as_str().into(),
        nome: d.nome_arquivo.as_str().into(),
        tamanho: tamanho_legivel(u64::try_from(d.tamanho).unwrap_or_default()).into(),
        validade: d
            .validade
            .map(|v| v.format("%d/%m/%Y").to_string())
            .unwrap_or_default()
            .into(),
        vencimento,
        dias,
        enviado_por: d.enviado_por_email.as_str().into(),
        enviado_em: data_hora(d.criado_em).into(),
    }
}

fn mostrar(j: &AppWindow, docs: &[DocumentoSaida]) {
    let hoje = Local::now().date_naive();
    j.global::<DocumentosUi>()
        .set_linhas(modelo(docs.iter().map(|d| linha(d, hoje)).collect()));
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<DocumentosUi>();
    let novo = s.com(|s, j, ()| novo_envio(s, j));
    g.on_novo_envio(move || novo(()));
    let escolher = s.com(|s, _, ()| escolher_arquivo(s));
    g.on_escolher_arquivo(move || escolher(()));
    let enviar = s.com(|s, j, ()| enviar(s, j));
    g.on_enviar(move || enviar(()));
    g.on_baixar(s.com(|s, _, id: SharedString| baixar(s, &id)));
    let remover = s.com(|s, j, ()| remover(s, j));
    g.on_remover(move || remover(()));
}

/// Abre o painel de `entidade`/`id` (vazio) e carrega a lista se `pode_ver`.
pub(crate) fn abrir(
    s: &Shell,
    j: &AppWindow,
    entidade: TipoEntidadeDocumento,
    id: Uuid,
    pode_ver: bool,
    pode_escrever: bool,
) {
    let g = j.global::<DocumentosUi>();
    g.set_rh(entidade == TipoEntidadeDocumento::Colaborador);
    g.set_pode_ver(pode_ver);
    g.set_pode_enviar(pode_ver && pode_escrever);
    g.set_pode_remover(pode_ver && pode_escrever);
    g.set_linhas(modelo(Vec::new()));
    g.set_envio_aberto(false);
    g.set_remocao_aberta(false);
    {
        let mut estado = s.estado.borrow_mut();
        let painel = &mut estado.documentos;
        painel.geracao += 1;
        painel.alvo = Some((entidade, id));
        painel.docs.clear();
        painel.arquivo = None;
    }
    if pode_ver {
        carregar(s);
    }
}

/// Fecha o painel se ele for de `entidade` (descarta respostas pendentes). Os documentos de
/// colaborador sao dados sensiveis: nao ficam na UI depois de sair do detalhe.
pub(crate) fn esquecer(s: &Shell, j: &AppWindow, entidade: TipoEntidadeDocumento) {
    {
        let mut e = s.estado.borrow_mut();
        if !e.documentos.alvo.is_some_and(|(x, _)| x == entidade) {
            return;
        }
        let geracao = e.documentos.geracao + 1;
        e.documentos = Painel {
            geracao,
            ..Painel::default()
        };
    }
    j.global::<DocumentosUi>().set_pode_ver(false);
    limpar(j);
}

fn carregar(s: &Shell) {
    let (cliente, (entidade, id), geracao) = {
        let e = s.estado.borrow();
        let (Some(cliente), Some(alvo)) = (e.cliente_sessao(), e.documentos.alvo) else {
            return;
        };
        (cliente, alvo, e.documentos.geracao)
    };
    s.carregar(
        async move { cliente.documentos(entidade, id).await },
        move |s, j, docs| {
            let mut e = s.estado.borrow_mut();
            if e.documentos.geracao != geracao {
                return;
            }
            mostrar(j, &docs);
            e.documentos.docs = docs;
        },
    );
}

fn novo_envio(s: &Shell, j: &AppWindow) {
    let g = j.global::<DocumentosUi>();
    let nota = {
        let mut e = s.estado.borrow_mut();
        e.documentos.arquivo = None;
        matches!(e.documentos.alvo, Some((TipoEntidadeDocumento::Nota, _)))
    };
    j.global::<crate::ErroCampo>()
        .set_campo(SharedString::new());
    g.set_tipo(if nota { 2 } else { 0 });
    g.set_validade(SharedString::new());
    g.set_arquivo(SharedString::new());
    g.set_arquivo_tamanho(SharedString::new());
    g.set_envio_aberto(true);
}

fn escolher_arquivo(s: &Shell) {
    let arquivos = s.estado.borrow().arquivos.clone();
    let geracao = s.estado.borrow().documentos.geracao;
    s.enviar(
        &["arquivo"],
        async move {
            tokio::task::spawn_blocking(move || {
                arquivos.escolher().map(|c| {
                    let tamanho = tamanho_aceito(&c, LIMITE);
                    (c, tamanho)
                })
            })
            .await
            .map_err(|_| ErroCliente::Arquivo)
        },
        move |s, j, escolhido| {
            let Some((caminho, tamanho)) = escolhido else {
                return; // cancelado: fica o arquivo anterior
            };
            let mut e = s.estado.borrow_mut();
            if e.documentos.geracao != geracao {
                return;
            }
            let g = j.global::<DocumentosUi>();
            // Recusado: esquece tambem o anterior, para Enviar nao mandar o arquivo velho.
            match tamanho {
                Ok(t) => {
                    g.set_arquivo(nome_do_arquivo(&caminho).into());
                    g.set_arquivo_tamanho(tamanho_legivel(t).into());
                    e.documentos.arquivo = Some(caminho);
                }
                Err(erro) => {
                    e.documentos.arquivo = None;
                    drop(e);
                    g.set_arquivo(SharedString::new());
                    g.set_arquivo_tamanho(SharedString::new());
                    s.erro_de_envio(j, &erro, &["arquivo"]);
                }
            }
        },
    );
}

fn enviar(s: &Shell, j: &AppWindow) {
    let g = j.global::<DocumentosUi>();
    let entidade = s.estado.borrow().documentos.alvo.map(|(e, _)| e);
    let Some(tipo) = entidade.and_then(|e| {
        usize::try_from(g.get_tipo())
            .ok()
            .and_then(|i| tipos(e).get(i))
            .copied()
    }) else {
        return erro_campo(j, "tipo", "OBRIGATORIO");
    };
    let validade = match g.get_validade().trim() {
        "" => None,
        texto => match data_de_texto(texto) {
            Some(data) => Some(data),
            None => return erro_campo(j, "validade", "DATA_INVALIDA"),
        },
    };
    let (cliente, alvo, arquivo, geracao) = {
        let estado = s.estado.borrow();
        let painel = &estado.documentos;
        (
            estado.cliente_sessao(),
            painel.alvo,
            painel.arquivo.clone(),
            painel.geracao,
        )
    };
    let Some(arquivo) = arquivo else {
        return erro_campo(j, "arquivo", "OBRIGATORIO");
    };
    let (Some(cliente), Some((entidade, id))) = (cliente, alvo) else {
        return;
    };
    s.enviar(
        &["tipo", "validade", "arquivo"],
        async move {
            let (nome, bytes) = tokio::task::spawn_blocking(move || ler(&arquivo, LIMITE))
                .await
                .map_err(|_| ErroCliente::Arquivo)??;
            cliente
                .enviar_documento(entidade, id, tipo, validade, &nome, bytes)
                .await
        },
        move |s, j, _| {
            j.global::<DocumentosUi>().set_envio_aberto(false);
            j.set_aviso("DOCUMENTO_ENVIADO".into());
            if s.estado.borrow().documentos.geracao == geracao {
                carregar(s);
            }
        },
    );
}

/// "Salvar como" com o nome do documento; so baixa (e a API audita) se o usuario escolher.
fn baixar(s: &Shell, id: &str) {
    let (cliente, arquivos, doc) = {
        let e = s.estado.borrow();
        let doc = e
            .documentos
            .docs
            .iter()
            .find(|d| d.id.to_string() == id)
            .map(|d| (d.id, nome_para_salvar(&d.nome_arquivo)));
        (e.cliente_sessao(), e.arquivos.clone(), doc)
    };
    let (Some(cliente), Some((id, nome))) = (cliente, doc) else {
        return;
    };
    s.enviar(
        &[],
        async move {
            let destino = tokio::task::spawn_blocking(move || arquivos.salvar_como(&nome))
                .await
                .map_err(|_| ErroCliente::Arquivo)?;
            let Some(destino) = destino else {
                return Ok(false);
            };
            let bytes = cliente.baixar_documento(id).await?;
            // shortcut: grava direto no destino (falha no meio deixa arquivo parcial), gravar em
            // temporario e renomear se aparecer arquivo grande ou disco instavel.
            tokio::task::spawn_blocking(move || std::fs::write(destino, bytes))
                .await
                .map_err(|_| ErroCliente::Arquivo)?
                .map_err(|_| ErroCliente::Arquivo)?;
            Ok(true)
        },
        |_, j, salvo| {
            if salvo {
                j.set_aviso("DOCUMENTO_BAIXADO".into());
            }
        },
    );
}

/// Remove o documento confirmado (`DocumentosUi.alvo-id`).
fn remover(s: &Shell, j: &AppWindow) {
    let id = j.global::<DocumentosUi>().get_alvo_id();
    let (Some(cliente), Ok(id), geracao) = (
        s.estado.borrow().cliente_sessao(),
        Uuid::parse_str(&id),
        s.estado.borrow().documentos.geracao,
    ) else {
        return;
    };
    s.enviar(
        &[],
        async move { cliente.remover_documento(id).await },
        move |s, j, ()| {
            j.global::<DocumentosUi>().set_remocao_aberta(false);
            j.set_aviso("DOCUMENTO_REMOVIDO".into());
            if s.estado.borrow().documentos.geracao == geracao {
                carregar(s);
            }
        },
    );
}

/// Esquece a lista e fecha os dialogos (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<DocumentosUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_envio_aberto(false);
    g.set_remocao_aberta(false);
    g.set_arquivo(SharedString::new());
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn tipos_de_rh_so_no_colaborador() {
        assert_eq!(tipos(TipoEntidadeDocumento::Colaborador)[2], "ctps");
        assert_eq!(tipos(TipoEntidadeDocumento::Nota)[2], "xml_nfe");
        assert_eq!(tipos(TipoEntidadeDocumento::Parceiro).len(), 5);
    }

    #[test]
    fn tamanho_legivel_em_pt_br() {
        assert_eq!(tamanho_legivel(0), "0 bytes");
        assert_eq!(tamanho_legivel(1023), "1023 bytes");
        assert_eq!(tamanho_legivel(1024), "1 KB");
        assert_eq!(tamanho_legivel(1536), "1,5 KB");
        assert_eq!(tamanho_legivel(10_485_760), "10 MB");
        assert_eq!(
            tamanho_legivel(1_048_575),
            "1 MB",
            "arredonda para a unidade de cima"
        );
        assert_eq!(tamanho_legivel(3 * 1024 * 1024 * 1024), "3 GB");
    }

    #[test]
    fn vencimento_por_dias() {
        let hoje = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let dia = |d| Some(hoje + chrono::Days::new(d));
        assert_eq!(vencimento(None, hoje), (0, 0));
        assert_eq!(vencimento(hoje.pred_opt(), hoje), (1, -1));
        assert_eq!(vencimento(Some(hoje), hoje), (2, 0));
        assert_eq!(vencimento(dia(30), hoje), (2, 30));
        assert_eq!(vencimento(dia(31), hoje), (3, 31));
    }

    #[test]
    fn nome_para_salvar_sem_pastas() {
        assert_eq!(nome_para_salvar("certidão 2026.pdf"), "certidão 2026.pdf");
        assert_eq!(nome_para_salvar("../../etc/passwd"), "passwd");
        assert_eq!(nome_para_salvar("C:\\x\\a?.pdf"), "a_.pdf");
        assert_eq!(nome_para_salvar("a\nb.pdf"), "a_b.pdf");
        assert_eq!(nome_para_salvar(".."), "documento");
        assert_eq!(nome_para_salvar(""), "documento");
    }

    #[test]
    fn ler_recusa_mais_de_10_mb() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path().join("a.pdf");
        std::fs::File::create(&c)
            .unwrap()
            .set_len(LIMITE + 1)
            .unwrap();
        assert_eq!(ler(&c, LIMITE).unwrap_err(), grande_demais());
        std::fs::write(&c, b"%PDF-1.4").unwrap();
        assert_eq!(
            ler(&c, LIMITE).unwrap(),
            ("a.pdf".to_owned(), b"%PDF-1.4".to_vec())
        );
        assert_eq!(ler(&c, 3).unwrap_err(), grande_demais());
        assert_eq!(
            ler(&dir.path().join("x"), LIMITE).unwrap_err(),
            ErroCliente::Arquivo
        );
    }
}
