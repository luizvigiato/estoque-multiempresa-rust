//! Tela Produtos: busca paginada por codigo (`GET /produtos`, cursor `apos_codigo`), cadastro
//! (`POST`/`PUT /produtos`) e estoque minimo na filial ativa (`PUT /produtos/{id}/minimo`).
use super::busca_com_pausa;
use super::shell::{Shell, erro_campo, modelo};
use crate::cliente::{Cliente, ErroCliente};
use crate::estado::erros::tratar_erro;
use crate::formato::{decimal_de_texto, decimal_para_campo};
use crate::{AppWindow, ErroCampo, LinhaProduto, ProdutosUi};
use dominio::{
    documentos::validar_ean13,
    erros::CodigoErro,
    estoque::FiltroSaldos,
    permissoes::Permissao,
    produtos::{
        FiltroParceiros, FiltroProdutos, MinimoEntrada, ParceiroSaida, ProdutoEntrada,
        ProdutoSaida, Rastreio, Unidade, validar_ncm, validar_quantidade,
    },
};
use rust_decimal::Decimal;
use slint::{ComponentHandle, Model, SharedString, VecModel};
use uuid::Uuid;

/// Ordem de `ProdutosUi.opcoes-unidades`.
pub const UNIDADES: [Unidade; 8] = [
    Unidade::Un,
    Unidade::Cx,
    Unidade::Pc,
    Unidade::Kg,
    Unidade::G,
    Unidade::L,
    Unidade::Ml,
    Unidade::M,
];

/// Ordem de `ProdutosUi.opcoes-rastreio`.
pub const RASTREIOS: [Rastreio; 3] = [Rastreio::Nenhum, Rastreio::Lote, Rastreio::Serie];

const PAGINA: i64 = 50;

/// Campos do dialogo que a API pode apontar.
const CAMPOS: &[&str] = &[
    "codigo",
    "ean",
    "ncm",
    "descricao",
    "fornecedor_principal_id",
    "unidade",
    "rastreio",
    "quantidade",
];

/// Lista carregada, filtro (com o cursor da proxima pagina) e numero de sequencia: so a
/// resposta da busca mais recente e aceita. `opcoes_fornecedor` acompanha o combo do dialogo.
#[derive(Default)]
pub(crate) struct Consulta {
    filtro: FiltroProdutos,
    seq: u64,
    produtos: Vec<ProdutoSaida>,
    fornecedores: Vec<ParceiroSaida>,
    opcoes_fornecedor: Vec<Option<Uuid>>,
    minimo_gravado: Decimal,
}

pub(crate) fn indice<T: PartialEq>(v: &[T], x: &T) -> i32 {
    v.iter()
        .position(|y| y == x)
        .and_then(|i| i32::try_from(i).ok())
        .unwrap_or(0)
}

fn do_indice<T: Copy>(v: &[T], i: i32) -> T {
    usize::try_from(i)
        .ok()
        .and_then(|i| v.get(i).copied())
        .unwrap_or(v[0])
}

/// Codigo da unidade na API (`KG`).
pub(crate) fn sigla(u: Unidade) -> String {
    serde_json::to_value(u)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Unidade e rastreio viram indices nas opcoes traduzidas da UI; a sigla e o codigo da API.
#[must_use]
pub fn linha_do_produto(p: &ProdutoSaida) -> LinhaProduto {
    LinhaProduto {
        id: p.id.to_string().into(),
        codigo: p.codigo.as_str().into(),
        descricao: p.descricao.as_str().into(),
        ean: p.ean.as_deref().unwrap_or_default().into(),
        sigla: sigla(p.unidade).into(),
        unidade: indice(&UNIDADES, &p.unidade),
        rastreio: indice(&RASTREIOS, &p.rastreio),
        ativo: p.ativo,
    }
}

/// Minimo digitado: vazio = 0 (sem minimo); negativo ou fora da regra da unidade = `None`.
fn minimo_de_texto(t: &str, u: Unidade) -> Option<Decimal> {
    if t.trim().is_empty() {
        return Some(Decimal::ZERO);
    }
    let q = decimal_de_texto(t)?;
    (q.is_zero() || (q > Decimal::ZERO && validar_quantidade(q, u).is_ok())).then_some(q)
}

/// Minimo para exibir: sem casas a toa; 0 = vazio.
fn minimo_para_texto(q: Decimal) -> String {
    if q.is_zero() {
        String::new()
    } else {
        decimal_para_campo(q)
    }
}

/// Produto do formulario com EAN e NCM conferidos localmente; `Err(campo)` se invalido.
fn pedido(g: &ProdutosUi<'_>, fornecedor: Option<Uuid>) -> Result<ProdutoEntrada, &'static str> {
    let digitos = |s: SharedString| -> Option<String> {
        let s = s.trim();
        (!s.is_empty()).then(|| s.chars().filter(char::is_ascii_digit).collect())
    };
    let ean = digitos(g.get_ean());
    if ean.as_deref().is_some_and(|e| validar_ean13(e).is_err()) {
        return Err("ean");
    }
    let ncm = digitos(g.get_ncm());
    if ncm.as_deref().is_some_and(|n| !validar_ncm(n)) {
        return Err("ncm");
    }
    let categoria = g.get_categoria().trim().to_owned();
    Ok(ProdutoEntrada {
        codigo: g.get_codigo().trim().to_owned(),
        ean,
        descricao: g.get_descricao().trim().to_owned(),
        unidade: do_indice(&UNIDADES, g.get_unidade()),
        ncm,
        categoria: (!categoria.is_empty()).then_some(categoria),
        fornecedor_principal_id: fornecedor,
        rastreio: do_indice(&RASTREIOS, g.get_rastreio()),
        ativo: g.get_ativo(),
    })
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ProdutosUi>();
    let (agora, pausada) = busca_com_pausa(s, &[crate::Tela::Produtos], carregar);
    g.on_buscar(agora);
    g.on_busca_editada(pausada);
    let mais = s.com(|s, _, ()| {
        let filtro = s.estado.borrow().produtos.filtro.clone();
        if filtro.apos_codigo.is_some() {
            buscar_pagina(s, filtro);
        }
    });
    g.on_carregar_mais(move || mais(()));
    let novo = s.com(|s, j, ()| abrir(s, j, None));
    g.on_novo(move || novo(()));
    let editar = s.com(|s, j, l: LinhaProduto| abrir(s, j, Some(l.id.as_str())));
    g.on_editar(editar);
    let salvar = s.com(|s, j, ()| salvar(s, j));
    g.on_salvar(move || salvar(()));
}

/// Permissoes da tela, filtros da UI e primeira pagina; tambem os fornecedores do combo.
pub(crate) fn carregar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ProdutosUi>();
    let (cliente, ver_fornecedores) = {
        let e = s.estado.borrow();
        let Some(sessao) = &e.sessao else { return };
        g.set_pode_editar(
            sessao
                .permissoes_globais()
                .contains(&Permissao::ProdutoEditar),
        );
        g.set_pode_minimo(
            sessao.filial_ativa.is_some()
                && sessao.permissoes().contains(&Permissao::ProdutoEditar),
        );
        (
            e.cliente_sessao(),
            sessao.permissoes().contains(&Permissao::FornecedorVer),
        )
    };
    let Some(cliente) = cliente else { return };
    let busca = g.get_busca().trim().to_owned();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_tem_mais(false);
    s.estado.borrow_mut().produtos.produtos.clear();
    buscar_pagina(
        s,
        FiltroProdutos {
            busca: (!busca.is_empty()).then_some(busca),
            ativos: g.get_so_ativos().then_some(true),
            apos_codigo: None,
            limite: Some(PAGINA),
        },
    );
    if ver_fornecedores {
        let filtro = FiltroParceiros {
            busca: None,
            papel: Some("fornecedor".into()),
            situacao: None,
        };
        s.carregar(
            async move { cliente.parceiros(&filtro).await },
            |s, _, f| s.estado.borrow_mut().produtos.fornecedores = f,
        );
    }
}

/// Busca uma pagina e acrescenta as linhas; respostas de buscas superadas sao descartadas.
fn buscar_pagina(s: &Shell, filtro: FiltroProdutos) {
    let (cliente, seq) = {
        let mut e = s.estado.borrow_mut();
        let Some(cliente) = e.cliente_sessao() else {
            return;
        };
        e.produtos.seq += 1;
        e.produtos.filtro = filtro.clone();
        (cliente, e.produtos.seq)
    };
    s.carregar(
        async move { cliente.produtos(&filtro).await },
        move |s, j, pagina| {
            let mut e = s.estado.borrow_mut();
            if e.produtos.seq != seq {
                return;
            }
            let cheia = i64::try_from(pagina.len()).is_ok_and(|n| n >= PAGINA);
            e.produtos.filtro.apos_codigo =
                pagina.last().filter(|_| cheia).map(|p| p.codigo.clone());
            let g = j.global::<ProdutosUi>();
            g.set_tem_mais(cheia);
            let novas = pagina.iter().map(linha_do_produto);
            let atual = g.get_linhas();
            match atual.as_any().downcast_ref::<VecModel<LinhaProduto>>() {
                Some(v) => v.extend(novas),
                None => g.set_linhas(modelo(atual.iter().chain(novas).collect())),
            }
            e.produtos.produtos.extend(pagina);
        },
    );
}

/// Abre o dialogo (novo ou do produto `id`) e, com filial ativa, busca o minimo gravado.
fn abrir(s: &Shell, j: &AppWindow, id: Option<&str>) {
    let g = j.global::<ProdutosUi>();
    j.global::<ErroCampo>().set_campo(SharedString::new());
    let mut estado = s.estado.borrow_mut();
    let produto = match id {
        None => None,
        Some(id) => match estado
            .produtos
            .produtos
            .iter()
            .find(|p| p.id.to_string() == id)
        {
            Some(achado) => Some(achado.clone()),
            None => return j.set_aviso("NAO_ENCONTRADO".into()),
        },
    };
    let atual = produto.as_ref().and_then(|p| p.fornecedor_principal_id);
    // Ativos, mais o atual se estiver inativo (ou fora da lista, sem permissao de ve-la).
    let mut ids = vec![None];
    let mut nomes = vec![g.get_rotulo_nenhum()];
    for f in &estado.produtos.fornecedores {
        if f.ativo || Some(f.id) == atual {
            ids.push(Some(f.id));
            nomes.push(f.nome.as_str().into());
        }
    }
    if !ids.contains(&atual) {
        ids.push(atual);
        nomes.push(g.get_rotulo_fornecedor_atual());
    }
    g.set_fornecedor(indice(&ids, &atual));
    g.set_opcoes_fornecedores(modelo(nomes));
    estado.produtos.opcoes_fornecedor = ids;
    estado.produtos.minimo_gravado = Decimal::ZERO;
    let texto = |t: Option<&String>| SharedString::from(t.map_or("", String::as_str));
    g.set_id(
        produto
            .as_ref()
            .map(|p| p.id.to_string())
            .unwrap_or_default()
            .into(),
    );
    g.set_codigo(texto(produto.as_ref().map(|p| &p.codigo)));
    g.set_descricao(texto(produto.as_ref().map(|p| &p.descricao)));
    g.set_ean(texto(produto.as_ref().and_then(|p| p.ean.as_ref())));
    g.set_ncm(texto(produto.as_ref().and_then(|p| p.ncm.as_ref())));
    g.set_categoria(texto(produto.as_ref().and_then(|p| p.categoria.as_ref())));
    g.set_unidade(
        produto
            .as_ref()
            .map_or(0, |p| indice(&UNIDADES, &p.unidade)),
    );
    g.set_rastreio(
        produto
            .as_ref()
            .map_or(0, |p| indice(&RASTREIOS, &p.rastreio)),
    );
    g.set_ativo(produto.as_ref().is_none_or(|p| p.ativo));
    g.set_ja_movimentado(false);
    g.set_minimo(SharedString::new());
    g.set_dialogo_aberto(true);
    let (Some(produto), true, Some(cliente)) =
        (produto, g.get_pode_minimo(), estado.cliente_sessao())
    else {
        return;
    };
    drop(estado);
    // O minimo vem com os saldos da filial (busca pelo codigo; confere o id).
    // shortcut: /estoque/saldos so traz produto inativo se tiver saldo, entao o minimo de um
    // inativo sem saldo aparece vazio (e so e enviado se digitado); criar um GET do minimo
    // na API se o minimo de inativos passar a importar.
    let filtro = FiltroSaldos {
        busca: Some(produto.codigo.clone()),
        abaixo_minimo: None,
    };
    s.carregar(
        async move { cliente.saldos(&filtro).await },
        move |s, j, saldos| {
            let g = j.global::<ProdutosUi>();
            if !g.get_dialogo_aberto() || g.get_id() != produto.id.to_string().as_str() {
                return;
            }
            let q = saldos
                .iter()
                .find(|l| l.produto_id == produto.id)
                .and_then(|l| l.minimo)
                .unwrap_or_default();
            s.estado.borrow_mut().produtos.minimo_gravado = q;
            // Resposta tardia: nao apaga o que o usuario ja digitou.
            if g.get_minimo().is_empty() {
                g.set_minimo(minimo_para_texto(q).into());
            }
        },
    );
}

/// Resultado do envio: o minimo vai depois do produto e pode falhar sozinho.
enum Envio {
    Salvo,
    /// CONFLITO em `unidade` ou `rastreio`: o produto ja movimentou e os dois travam.
    JaMovimentado(String),
    MinimoRecusado(Uuid, ErroCliente),
}

fn salvar(s: &Shell, j: &AppWindow) {
    let g = j.global::<ProdutosUi>();
    let (cliente, fornecedor, gravado) = {
        let estado = s.estado.borrow();
        let fornecedor = do_indice(&estado.produtos.opcoes_fornecedor, g.get_fornecedor());
        (
            estado.cliente_sessao(),
            fornecedor,
            estado.produtos.minimo_gravado,
        )
    };
    let Some(cliente) = cliente else { return };
    let id = Uuid::parse_str(&g.get_id()).ok();
    let produto = if g.get_pode_editar() {
        match pedido(&g, fornecedor) {
            Ok(pedido) => Some(pedido),
            Err(campo) => return erro_campo(j, campo, "DADOS_INVALIDOS"),
        }
    } else {
        None
    };
    let minimo = if g.get_pode_minimo() {
        let unidade = do_indice(&UNIDADES, g.get_unidade());
        match minimo_de_texto(&g.get_minimo(), unidade) {
            Some(q) if q == gravado => None,
            Some(q) => Some(q),
            None => return erro_campo(j, "quantidade", "DADOS_INVALIDOS"),
        }
    } else {
        None
    };
    let (unidade_gravada, rastreio_gravado) = s
        .estado
        .borrow()
        .produtos
        .produtos
        .iter()
        .find(|p| Some(p.id) == id)
        .map_or((0, 0), |p| {
            (
                indice(&UNIDADES, &p.unidade),
                indice(&RASTREIOS, &p.rastreio),
            )
        });
    s.enviar(
        CAMPOS,
        async move { enviar(&cliente, id, produto, minimo).await },
        move |s, j, r| {
            let g = j.global::<ProdutosUi>();
            match r {
                Envio::Salvo => {
                    g.set_dialogo_aberto(false);
                    j.set_aviso("SALVO".into());
                    carregar(s, j);
                }
                Envio::JaMovimentado(campo) => {
                    g.set_ja_movimentado(true);
                    g.set_unidade(unidade_gravada);
                    g.set_rastreio(rastreio_gravado);
                    erro_campo(j, &campo, "CONFLITO");
                }
                Envio::MinimoRecusado(id, erro) => {
                    // O produto ja foi gravado: um novo envio vira edicao.
                    g.set_id(id.to_string().into());
                    let (chave, campo, _) = tratar_erro(&erro);
                    match campo.as_deref() {
                        Some("quantidade") => erro_campo(j, "quantidade", &chave),
                        _ => j.set_aviso(chave.into()),
                    }
                    carregar(s, j);
                }
            }
        },
    );
}

async fn enviar(
    c: &Cliente,
    id: Option<Uuid>,
    produto: Option<ProdutoEntrada>,
    minimo: Option<Decimal>,
) -> Result<Envio, ErroCliente> {
    let salvo = match (id, produto) {
        (Some(id), Some(p)) => c.atualizar_produto(id, &p).await.map(|p| p.id),
        (None, Some(p)) => c.criar_produto(&p).await.map(|p| p.id),
        (Some(id), None) => Ok(id),
        (None, None) => return Err(ErroCliente::Inesperado(0)),
    };
    let id = match salvo {
        Ok(id) => id,
        Err(ErroCliente::Api {
            codigo: CodigoErro::Conflito,
            campo: Some(c),
        }) if c == "rastreio" || c == "unidade" => return Ok(Envio::JaMovimentado(c)),
        Err(e) => return Err(e),
    };
    if let Some(quantidade) = minimo
        && let Err(e) = c.definir_minimo(id, &MinimoEntrada { quantidade }).await
    {
        return Ok(Envio::MinimoRecusado(id, e));
    }
    Ok(Envio::Salvo)
}

/// Esquece dados e filtros e fecha o dialogo (fim de sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<ProdutosUi>();
    g.set_linhas(modelo(Vec::new()));
    g.set_selecionada(-1);
    g.set_tem_mais(false);
    g.set_busca(SharedString::new());
    g.set_so_ativos(true);
    g.set_dialogo_aberto(false);
    g.set_opcoes_fornecedores(modelo(Vec::new()));
}

#[cfg(test)]
mod testes {
    use super::*;
    use rust_decimal_macros::dec;

    fn produto(unidade: Unidade, rastreio: Rastreio) -> ProdutoSaida {
        ProdutoSaida {
            id: Uuid::nil(),
            codigo: "P-1".into(),
            ean: None,
            descricao: "Farinha".into(),
            unidade,
            ncm: None,
            categoria: None,
            fornecedor_principal_id: None,
            rastreio,
            ativo: true,
            criado_em: chrono::Utc::now(),
        }
    }

    #[test]
    fn linha_do_produto_traduz_unidade_e_rastreio() {
        i_slint_backend_testing::init_no_event_loop();
        let j = AppWindow::new().unwrap();
        let g = j.global::<ProdutosUi>();
        let l = linha_do_produto(&produto(Unidade::Kg, Rastreio::Lote));
        assert_eq!((l.sigla.as_str(), l.ean.as_str()), ("KG", ""));
        let rotulo = |m: slint::ModelRc<SharedString>, i: i32| {
            m.row_data(usize::try_from(i).unwrap()).unwrap()
        };
        slint::select_bundled_translation("").unwrap();
        assert_eq!(
            rotulo(g.get_opcoes_unidades(), l.unidade),
            "Quilograma (KG)"
        );
        assert_eq!(
            rotulo(g.get_opcoes_rastreio(), l.rastreio),
            "Lote e validade"
        );
        slint::select_bundled_translation("en").unwrap();
        assert_eq!(rotulo(g.get_opcoes_unidades(), l.unidade), "Kilogram (KG)");
        assert_eq!(
            rotulo(g.get_opcoes_rastreio(), l.rastreio),
            "Batch and expiry"
        );
        slint::select_bundled_translation("").unwrap();
        // Uma opcao por variante, na mesma ordem.
        assert_eq!(g.get_opcoes_unidades().row_count(), UNIDADES.len());
        assert_eq!(g.get_opcoes_rastreio().row_count(), RASTREIOS.len());
        for (i, u) in UNIDADES.iter().enumerate() {
            let l = linha_do_produto(&produto(*u, Rastreio::Serie));
            assert_eq!(l.unidade, i32::try_from(i).unwrap());
            assert!(
                rotulo(g.get_opcoes_unidades(), l.unidade).ends_with(&format!("({})", l.sigla))
            );
            assert_eq!(l.rastreio, 2);
        }
    }

    #[test]
    fn minimo_vazio_zero_ou_conforme_a_unidade() {
        assert_eq!(minimo_de_texto("", Unidade::Un), Some(dec!(0)));
        assert_eq!(minimo_de_texto(" 0 ", Unidade::Un), Some(dec!(0)));
        assert_eq!(minimo_de_texto("5", Unidade::Un), Some(dec!(5)));
        assert_eq!(minimo_de_texto("2,5", Unidade::Kg), Some(dec!(2.5)));
        assert_eq!(minimo_de_texto("2,5", Unidade::Un), None);
        assert_eq!(minimo_de_texto("-1", Unidade::Kg), None);
        assert_eq!(minimo_de_texto("0,00001", Unidade::Kg), None);
        assert_eq!(minimo_de_texto("abc", Unidade::Kg), None);
        assert_eq!(minimo_para_texto(dec!(2.5000)), "2,5");
        assert_eq!(minimo_para_texto(dec!(1500)), "1500");
        assert_eq!(minimo_para_texto(dec!(0)), "");
    }
}
