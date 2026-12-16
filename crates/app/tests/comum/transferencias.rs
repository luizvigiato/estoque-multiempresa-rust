//! Cenario e passos comuns dos testes da tela Transferencias.
use super::{adicionar_atribuicao, criar_empresa_teste, criar_usuario_teste, esperar, subir_api};
use app::{AppWindow, ItensUi, TransferenciasUi, cliente::Cliente};
use dominio::{
    auth::PedidoLogin,
    estoque::{FiltroSaldos, ItemNotaEntrada, LoteEntrada, NotaEntrada, TipoNota},
};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use slint::{ComponentHandle, Model};
use sqlx::PgPool;
use uuid::Uuid;

pub const SENHA: &str = "senha-segura-123";
pub const EMAIL: &str = "est@x.com";

pub struct Cenario {
    pub url: String,
    pub matriz: Uuid,
    pub norte: Uuid,
}

async fn id(pool: &PgPool, sql: &str, emp: Uuid) -> Uuid {
    sqlx::query_scalar(sql)
        .bind(emp)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn produto(pool: &PgPool, emp: Uuid, codigo: &str, unidade: &str, rastreio: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, $2, 'Produto ' || $2, $3, $4) RETURNING id",
    )
    .bind(emp)
    .bind(codigo)
    .bind(unidade)
    .bind(rastreio)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Matriz com P-1 (10 UN), L-1 (5 KG no lote A) e S-1 (SN-1..SN-3); filial "Loja Norte"
/// ativa e "Antiga" inativa. O usuario transfere na Matriz e na Loja Norte.
pub async fn cenario(pool: PgPool) -> Cenario {
    let (emp, matriz) = criar_empresa_teste(&pool, "11222333000181").await;
    let norte = id(
        &pool,
        "INSERT INTO filial (empresa_id, nome, cnpj, matriz) \
         VALUES ($1, 'Loja Norte', '11444777000161', false) RETURNING id",
        emp,
    )
    .await;
    id(
        &pool,
        "INSERT INTO filial (empresa_id, nome, cnpj, matriz, ativa) \
         VALUES ($1, 'Antiga', '45723174000110', false, false) RETURNING id",
        emp,
    )
    .await;
    let usuario = criar_usuario_teste(
        &pool,
        emp,
        EMAIL,
        SENHA,
        &[
            "produto.ver",
            "fornecedor.ver",
            "estoque.entrada",
            "estoque.transferir",
        ],
        Some(matriz),
    )
    .await;
    adicionar_atribuicao(
        &pool,
        emp,
        usuario,
        &["produto.ver", "estoque.transferir"],
        Some(norte),
    )
    .await;
    let p1 = produto(&pool, emp, "P-1", "UN", "nenhum").await;
    let l1 = produto(&pool, emp, "L-1", "KG", "lote").await;
    let s1 = produto(&pool, emp, "S-1", "UN", "serie").await;
    let fornecedor = id(
        &pool,
        "INSERT INTO parceiro (empresa_id, documento, tipo_documento, nome, fornecedor, \
                               situacao_fornecedor) \
         VALUES ($1, '11444777000161', 'cnpj', 'Fornecedor A', true, 'ativo') RETURNING id",
        emp,
    )
    .await;
    let url = subir_api(pool).await;
    let item = |produto_id, quantidade, valor_unitario| ItemNotaEntrada {
        produto_id,
        quantidade,
        valor_unitario,
        lote: None,
        lote_id: None,
        series: Vec::new(),
    };
    api(&url, matriz)
        .await
        .criar_nota(&NotaEntrada {
            tipo: TipoNota::Entrada,
            numero: "1".into(),
            serie: "1".into(),
            chave: None,
            emissao: "2026-12-01".parse().unwrap(),
            parceiro_id: fornecedor,
            observacao: None,
            conferencia: Some(super::conferencia()),
            itens: vec![
                item(p1, dec!(10), dec!(2)),
                ItemNotaEntrada {
                    lote: Some(LoteEntrada {
                        codigo: "A".into(),
                        validade: None,
                    }),
                    ..item(l1, dec!(5), dec!(4))
                },
                ItemNotaEntrada {
                    series: vec!["SN-1".into(), "SN-2".into(), "SN-3".into()],
                    ..item(s1, dec!(3), dec!(100))
                },
            ],
        })
        .await
        .unwrap();
    Cenario { url, matriz, norte }
}

/// Cliente da API logado, com a filial ativa.
pub async fn api(url: &str, filial: Uuid) -> Cliente {
    let anonimo = Cliente::novo(url);
    let token = anonimo
        .login(&PedidoLogin {
            cnpj: super::CNPJ.into(),
            email: EMAIL.into(),
            senha: SENHA.into(),
        })
        .await
        .unwrap()
        .token;
    anonimo.com_token(token).com_filial(Some(filial))
}

/// Saldo do produto (pelo codigo) na filial.
pub async fn saldo(url: &str, filial: Uuid, codigo: &str) -> Decimal {
    api(url, filial)
        .await
        .saldos(&FiltroSaldos {
            busca: Some(codigo.into()),
            abaixo_minimo: None,
        })
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.codigo == codigo)
        .map_or(Decimal::ZERO, |s| s.quantidade)
}

pub fn ocioso(j: &AppWindow) {
    esperar(j, |j| !j.get_ocupado() && !j.get_carregando());
}

/// Troca a filial do cabecalho pelo nome, como o combo faria.
pub fn selecionar_filial(j: &AppWindow, nome: &str) {
    let i = j
        .get_filiais()
        .iter()
        .position(|n| n == nome)
        .unwrap_or_else(|| panic!("filial {nome}"));
    let i = i32::try_from(i).unwrap();
    j.set_filial_indice(i);
    j.invoke_selecionar_filial(i);
    ocioso(j);
}

/// Busca o produto pelo codigo e adiciona a transferencia.
pub fn adicionar(j: &AppWindow, codigo: &str) {
    let it = j.global::<ItensUi>();
    it.set_busca_produto(codigo.into());
    it.invoke_buscar_produto();
    ocioso(j);
    assert_eq!(it.get_opcoes_produto().row_count(), 1);
    it.set_produto(0);
    let antes = it.get_itens().row_count();
    it.invoke_adicionar_item();
    ocioso(j);
    assert_eq!(it.get_itens().row_count(), antes + 1);
}

/// Abre a transferencia nova para a Loja Norte (unico destino) com 4 UN de P-1.
pub fn nova_com_p1(j: &AppWindow) {
    let t = j.global::<TransferenciasUi>();
    t.invoke_nova();
    ocioso(j);
    assert!(t.get_editando());
    let destinos: Vec<String> = t.get_opcoes_destino().iter().map(Into::into).collect();
    assert_eq!(destinos, ["Loja Norte"], "sem a ativa nem a inativa");
    t.set_destino(0);
    adicionar(j, "P-1");
    editar(j, 0, |i| i.quantidade = "4".into());
}

/// Edita a linha `i` do editor como a UI faria e avisa a tela.
pub fn editar(j: &AppWindow, i: usize, f: impl FnOnce(&mut app::ItemNotaUi)) {
    let it = j.global::<ItensUi>();
    let modelo = it.get_itens();
    let mut item = modelo.row_data(i).unwrap();
    f(&mut item);
    modelo.set_row_data(i, item);
    it.invoke_item_editado();
}
