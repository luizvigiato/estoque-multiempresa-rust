//! Tela Auditoria: consulta paginada (`GET /auditoria`, cursor `antes_de_id`), detalhe com a
//! diferenca antes/depois por chave e verificacao da cadeia (`GET /auditoria/verificar`).
use super::shell::{Shell, erro_campo, modelo};
use crate::formato::data_de_texto;
use crate::{AppWindow, AuditoriaUi, ErroCampo, LinhaAuditoria, LinhaDiferenca, TipoDiferenca};
use chrono::{DateTime, Local, NaiveDate, NaiveTime, TimeDelta, TimeZone, Utc};
use dominio::auditoria::{FiltroAuditoria, ItemAuditoria};
use serde_json::{Map, Value};
use slint::{ComponentHandle, Model, SharedString, VecModel};
use std::collections::BTreeSet;
use std::fmt::Display;

/// Opcoes do filtro de entidade, na ordem do combo ("" = todas).
pub const ENTIDADES: [&str; 21] = [
    "",
    "empresa",
    "filial",
    "usuario",
    "atribuicao",
    "perfil",
    "produto",
    "parceiro",
    "produto_fornecedor",
    "avaliacao_fornecedor",
    "config_qualidade",
    "produto_minimo",
    "nota",
    "documento",
    "movimentacao",
    "transferencia",
    "colaborador",
    "colaborador_sensivel",
    "ferias",
    "relatorio",
    "auditoria",
];

/// Acoes que a API registra (rotulos em `AuditoriaUi.rotulo-acao`).
pub const ACOES: [&str; 31] = [
    "criar",
    "atualizar",
    "excluir",
    "estornar",
    "ajustar",
    "receber",
    "cancelar",
    "atualizar_atribuicoes",
    "desativar",
    "reativar",
    "login",
    "login_falha",
    "logout",
    "verificar",
    "situacao",
    "baixar",
    "ver_sensivel",
    "exportar",
    "trocar_senha",
    "trocar_senha_falha",
    "redefinir_senha",
    "iniciar_2fa",
    "iniciar_2fa_falha",
    "ativar_2fa",
    "confirmar_2fa_falha",
    "desativar_2fa",
    "desativar_2fa_falha",
    "remover_2fa",
    "login_desafio",
    "login_2fa_falha",
    "recuperacao_usada",
];

/// Consulta em andamento: filtros aplicados (com o cursor da proxima pagina) e
/// numero de sequencia; so a resposta da requisicao mais recente e aceita.
#[derive(Default)]
pub(crate) struct Consulta {
    filtro: FiltroAuditoria,
    seq: u64,
}

/// Dia `dd/mm/aaaa` (ou `aaaa-mm-dd`) no fuso dado -> do inicio ao ultimo microssegundo, em UTC
/// (a API trata `de` e `ate` como inclusivos).
pub fn data_para_intervalo_utc<Tz: TimeZone>(
    texto: &str,
    fuso: &Tz,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let dia = data_de_texto(texto)?;
    // shortcut: meia-noite inexistente (inicio de horario de verao) vira 01:00; basta para filtro.
    let inicio = |d: NaiveDate| {
        let m = d.and_time(NaiveTime::MIN);
        fuso.from_local_datetime(&m)
            .earliest()
            .or_else(|| {
                fuso.from_local_datetime(&(m + TimeDelta::hours(1)))
                    .earliest()
            })
            .map(|x| x.to_utc())
    };
    Some((
        inicio(dia)?,
        inicio(dia.succ_opt()?)? - TimeDelta::microseconds(1),
    ))
}

/// Data e hora no fuso dado, `dd/mm/aaaa hh:mm:ss`.
pub fn data_hora_local<Tz: TimeZone>(t: DateTime<Utc>, fuso: &Tz) -> String
where
    Tz::Offset: Display,
{
    t.with_timezone(fuso)
        .format("%d/%m/%Y %H:%M:%S")
        .to_string()
}

/// Chaves que nunca devem aparecer em claro (a API hoje nao as envia).
fn sensivel(chave: &str) -> bool {
    let c = chave.to_lowercase();
    ["senha", "hash", "token"].iter().any(|s| c.contains(s))
}

/// Objeto como mapa; nulo/ausente = vazio; outro valor vira a chave "valor".
fn campos(v: Option<&Value>) -> Map<String, Value> {
    match v {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(outro) => Map::from_iter([("valor".to_owned(), outro.clone())]),
    }
}

/// Diferenca campo a campo (chaves em ordem alfabetica); valores aninhados em JSON compacto.
#[must_use]
pub fn diferenca_por_chave(antes: Option<&Value>, depois: Option<&Value>) -> Vec<LinhaDiferenca> {
    let (antes, depois) = (campos(antes), campos(depois));
    let chaves: BTreeSet<&String> = antes.keys().chain(depois.keys()).collect();
    chaves
        .into_iter()
        .map(|k| {
            let texto = |v: Option<&Value>| -> SharedString {
                match v {
                    None => SharedString::new(),
                    // shortcut: so chaves de primeiro nivel sao mascaradas; aninhadas se a API passar a envia-las.
                    Some(_) if sensivel(k) => "••••••".into(),
                    Some(Value::String(s)) => s.as_str().into(),
                    Some(v) => v.to_string().into(),
                }
            };
            let (a, d) = (antes.get(k), depois.get(k));
            let tipo = match (a, d) {
                (Some(a), Some(d)) if a == d => TipoDiferenca::Igual,
                (Some(_), Some(_)) => TipoDiferenca::Alterada,
                (None, _) => TipoDiferenca::Adicionada,
                (Some(_), None) => TipoDiferenca::Removida,
            };
            LinhaDiferenca {
                chave: k.as_str().into(),
                antes: texto(a),
                depois: texto(d),
                tipo,
            }
        })
        .collect()
}

fn linha<Tz: TimeZone>(i: &ItemAuditoria, fuso: &Tz) -> LinhaAuditoria
where
    Tz::Offset: Display,
{
    LinhaAuditoria {
        id: i.id.to_string().into(),
        data: data_hora_local(i.criado_em, fuso).into(),
        usuario: i.usuario_email.as_deref().unwrap_or_default().into(),
        acao: i.acao.as_str().into(),
        entidade: i.entidade.as_str().into(),
        entidade_id: i.entidade_id.as_str().into(),
        ip: i.ip.as_deref().unwrap_or_default().into(),
        diferencas: modelo(diferenca_por_chave(i.antes.as_ref(), i.depois.as_ref())),
    }
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<AuditoriaUi>();
    g.set_opcoes_entidades(modelo(
        ENTIDADES
            .iter()
            .map(|e| g.invoke_rotulo_entidade((*e).into()))
            .collect(),
    ));
    let filtrar = s.com(|s, j, ()| carregar(s, j));
    g.on_filtrar(move || filtrar(()));
    let mais = s.com(|s, _, ()| {
        let filtro = s.estado.borrow().auditoria.filtro.clone();
        if filtro.antes_de_id.is_some() {
            buscar(s, filtro);
        }
    });
    g.on_carregar_mais(move || mais(()));
    let verificar = s.com(|s, j, ()| {
        let Some(c) = s.estado.borrow().cliente_sessao() else {
            return;
        };
        j.global::<AuditoriaUi>()
            .set_verificacao(SharedString::new());
        s.enviar(
            &[],
            async move { c.verificar_auditoria().await },
            |s, j, r| {
                let g = j.global::<AuditoriaUi>();
                g.set_verificacao(if r.valida { "ok" } else { "falha" }.into());
                g.set_primeiro_invalido(
                    r.primeiro_invalido
                        .map(|n| n.to_string())
                        .unwrap_or_default()
                        .into(),
                );
                carregar(s, j); // a propria verificacao entra na trilha
            },
        );
    });
    g.on_verificar(move || verificar(()));
}

/// Aplica os filtros da tela e recomeca da pagina mais recente.
pub(crate) fn carregar(s: &Shell, j: &AppWindow) {
    let g = j.global::<AuditoriaUi>();
    j.global::<ErroCampo>().set_campo(SharedString::new());
    let dia = |campo: &str, texto: SharedString| match texto.trim() {
        "" => Ok(None),
        t => data_para_intervalo_utc(t, &Local).map(Some).ok_or_else(|| {
            erro_campo(j, campo, "DATA_INVALIDA");
        }),
    };
    let Ok(de) = dia("de", g.get_de()) else {
        return;
    };
    let Ok(ate) = dia("ate", g.get_ate()) else {
        return;
    };
    let (de, ate) = (de.map(|d| d.0), ate.map(|d| d.1));
    if de.zip(ate).is_some_and(|(de, ate)| de > ate) {
        return erro_campo(j, "ate", "PERIODO_INVALIDO");
    }
    let entidade = usize::try_from(g.get_entidade())
        .ok()
        .and_then(|i| ENTIDADES.get(i))
        .filter(|e| !e.is_empty())
        .map(|e| (*e).to_owned());
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_tem_mais(false);
    buscar(
        s,
        FiltroAuditoria {
            entidade,
            de,
            ate,
            ..FiltroAuditoria::default()
        },
    );
}

/// Busca uma pagina e acrescenta as linhas; respostas de consultas superadas sao descartadas.
fn buscar(s: &Shell, filtro: FiltroAuditoria) {
    let (cliente, seq) = {
        let mut e = s.estado.borrow_mut();
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.auditoria.seq += 1;
        e.auditoria.filtro = filtro.clone();
        (cliente, e.auditoria.seq)
    };
    s.carregar(
        async move { cliente.auditoria(&filtro).await },
        move |s, j, pagina| {
            let mut e = s.estado.borrow_mut();
            if e.auditoria.seq != seq {
                return;
            }
            e.auditoria.filtro.antes_de_id = pagina.proximo;
            let g = j.global::<AuditoriaUi>();
            g.set_tem_mais(pagina.proximo.is_some());
            let novas = pagina.itens.iter().map(|i| linha(i, &Local));
            let atual = g.get_linhas();
            match atual.as_any().downcast_ref::<VecModel<LinhaAuditoria>>() {
                Some(v) => v.extend(novas),
                None => g.set_linhas(modelo(atual.iter().chain(novas).collect())),
            }
        },
    );
}

/// Esquece dados e filtros (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<AuditoriaUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_tem_mais(false);
    g.set_entidade(0);
    g.set_de(SharedString::new());
    g.set_ate(SharedString::new());
    g.set_verificacao(SharedString::new());
}

#[cfg(test)]
mod testes {
    use super::*;
    use chrono::FixedOffset;
    use serde_json::json;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().to_utc()
    }

    #[test]
    fn data_para_intervalo_utc_cobre_o_dia_local() {
        assert_eq!(
            data_para_intervalo_utc("2026-12-11", &Utc),
            Some((
                utc("2026-12-11T00:00:00Z"),
                utc("2026-12-11T23:59:59.999999Z")
            ))
        );
        // Brasilia (-03:00): o dia local comeca as 03:00 UTC.
        let brt = FixedOffset::west_opt(3 * 3600).unwrap();
        assert_eq!(
            data_para_intervalo_utc(" 11/12/2026 ", &brt),
            Some((
                utc("2026-12-11T03:00:00Z"),
                utc("2026-12-12T02:59:59.999999Z")
            ))
        );
    }

    #[test]
    fn data_hora_no_fuso_local() {
        let brt = FixedOffset::west_opt(3 * 3600).unwrap();
        assert_eq!(
            data_hora_local(utc("2026-12-11T02:05:09Z"), &brt),
            "10/12/2026 23:05:09"
        );
    }

    #[test]
    fn data_invalida_rejeitada() {
        for t in [
            "",
            "31/02/2026",
            "2026-13-01",
            "11/12/26",
            "ontem",
            "11-12-2026",
        ] {
            assert_eq!(data_para_intervalo_utc(t, &Utc), None, "{t}");
        }
    }

    #[test]
    fn diferenca_por_chave_marca_alteradas_e_adicionadas() {
        let d = diferenca_por_chave(
            Some(&json!({"a": 1, "b": 2})),
            Some(&json!({"a": 1, "b": 3, "c": {"x": [1, "y"]}})),
        );
        let v: Vec<_> = d
            .iter()
            .map(|l| {
                (
                    l.chave.as_str(),
                    l.antes.as_str(),
                    l.depois.as_str(),
                    l.tipo,
                )
            })
            .collect();
        assert_eq!(
            v,
            [
                ("a", "1", "1", TipoDiferenca::Igual),
                ("b", "2", "3", TipoDiferenca::Alterada),
                ("c", "", r#"{"x":[1,"y"]}"#, TipoDiferenca::Adicionada),
            ]
        );
    }

    #[test]
    fn diferenca_por_chave_remocao_textos_e_segredos() {
        let d = diferenca_por_chave(
            Some(&json!({"nome": "Ana", "senha_hash": "$argon2id$x"})),
            None,
        );
        assert_eq!(d[0].antes, "Ana"); // texto sem aspas
        assert_eq!(d[0].tipo, TipoDiferenca::Removida);
        assert_eq!(d[1].antes, "••••••");
        assert_eq!(diferenca_por_chave(None, Some(&Value::Null)), []);
    }
}
