//! Conferencia de entrada, avaliacoes, nota de qualidade, historico, ranking e configuracao.
mod comum;

use api::{app, estado::Estado};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use chrono::{Datelike, Days, Months, NaiveDate};
use comum::{auditados, chamar, criar_empresa_teste, criar_usuario_teste, login};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::atomic::{AtomicU32, Ordering};
use uuid::Uuid;

const SENHA: &str = "senha-forte-123";
const TUDO: &[&str] = &[
    "produto.ver",
    "fornecedor.ver",
    "fornecedor.editar",
    "fornecedor.bloquear",
    "estoque.entrada",
    "estoque.saida",
    "estoque.ajustar",
    "empresa.editar",
];

struct Amb {
    app: Router,
    token: String,
    /// So `fornecedor.ver`.
    leitor: String,
    empresa: Uuid,
    filial: Uuid,
    produto: Uuid,
    hoje: NaiveDate,
}

async fn ambiente(pool: &PgPool) -> Amb {
    let (empresa, filial) = criar_empresa_teste(pool, "11222333000181").await;
    criar_usuario_teste(pool, empresa, "a@x.com", SENHA, TUDO, None).await;
    criar_usuario_teste(pool, empresa, "v@x.com", SENHA, &["fornecedor.ver"], None).await;
    let app = app(Estado::novo(pool.clone()));
    let token = login(&app, "a@x.com", SENHA).await;
    let leitor = login(&app, "v@x.com", SENHA).await;
    let produto = sqlx::query_scalar(
        "INSERT INTO produto (empresa_id, codigo, descricao, unidade, rastreio) \
         VALUES ($1, 'P1', 'Produto', 'UN', 'nenhum') RETURNING id",
    )
    .bind(empresa)
    .fetch_one(pool)
    .await
    .unwrap();
    // O mesmo relogio da API: a data do banco.
    let hoje = sqlx::query_scalar("SELECT current_date")
        .fetch_one(pool)
        .await
        .unwrap();
    Amb {
        app,
        token,
        leitor,
        empresa,
        filial,
        produto,
        hoje,
    }
}

fn conf(recebida: NaiveDate, conforme: bool, sem_avaria: bool) -> Value {
    json!({"data_prevista": null, "data_recebida": recebida, "quantidade_conforme": conforme,
           "sem_avaria": sem_avaria, "observacao": null})
}

fn d(s: &str) -> NaiveDate {
    s.parse().unwrap()
}

impl Amb {
    async fn req_com(
        &self,
        token: &str,
        m: Method,
        uri: &str,
        corpo: Option<Value>,
    ) -> (StatusCode, Value) {
        chamar(&self.app, m, uri, Some(token), Some(self.filial), corpo).await
    }

    async fn req(&self, m: Method, uri: &str, corpo: Option<Value>) -> (StatusCode, Value) {
        self.req_com(&self.token, m, uri, corpo).await
    }

    /// Fornecedor ativo com o prazo de entrega dado.
    async fn fornecedor(&self, doc: &str, nome: &str, prazo: Option<i32>) -> Uuid {
        let (s, v) = self
            .req(
                Method::POST,
                "/parceiros",
                Some(json!({"documento": doc, "nome": nome, "fornecedor": true,
                    "cliente": false, "endereco": {}, "contatos": {}, "ativo": true,
                    "prazo_entrega_dias": prazo})),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        let id: Uuid = v["id"].as_str().unwrap().parse().unwrap();
        let (s, v) = self
            .req(
                Method::POST,
                &format!("/parceiros/{id}/situacao"),
                Some(json!({"situacao": "ativo"})),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        id
    }

    async fn nota(
        &self,
        tipo: &str,
        parceiro: Uuid,
        emissao: NaiveDate,
        conferencia: Option<Value>,
    ) -> (StatusCode, Value) {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let mut corpo = json!({"tipo": tipo, "numero": SEQ.fetch_add(1, Ordering::Relaxed).to_string(),
            "serie": "1", "chave": null, "emissao": emissao, "parceiro_id": parceiro,
            "observacao": null,
            "itens": [{"produto_id": self.produto, "quantidade": "1", "valor_unitario": "1"}]});
        if let Some(c) = conferencia {
            corpo["conferencia"] = c;
        }
        self.req(Method::POST, "/notas", Some(corpo)).await
    }

    /// Nota de entrada recebida na data, com a conferencia dada.
    async fn entrada(
        &self,
        f: Uuid,
        recebida: NaiveDate,
        conforme: bool,
        sem_avaria: bool,
    ) -> Value {
        let (s, v) = self
            .nota(
                "entrada",
                f,
                recebida,
                Some(conf(recebida, conforme, sem_avaria)),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        v
    }

    async fn avaliar(&self, f: Uuid, p: u8, a: u8, doc: u8) -> (StatusCode, Value) {
        self.req(
            Method::POST,
            &format!("/parceiros/{f}/avaliacoes"),
            Some(json!({"preco": p, "atendimento": a, "documentacao": doc, "comentario": "ok"})),
        )
        .await
    }

    async fn qualidade(&self, f: Uuid) -> Value {
        let (s, v) = self
            .req_com(
                &self.leitor,
                Method::GET,
                &format!("/parceiros/{f}/qualidade"),
                None,
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn conferencia_obrigatoria_na_entrada(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.fornecedor("45723174000110", "F", None).await;
    let emissao = a.hoje - Days::new(10);
    let (s, v) = a.nota("entrada", f, emissao, None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "conferencia");
    // Recebida antes da emissao ou no futuro.
    for recebida in [emissao - Days::new(1), a.hoje + Days::new(1)] {
        let (s, v) = a
            .nota("entrada", f, emissao, Some(conf(recebida, true, true)))
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert_eq!(v["campo"], "conferencia.data_recebida");
    }
    // Observacao longa e prevista antes da emissao.
    let mut c = conf(a.hoje, true, true);
    c["observacao"] = json!("x".repeat(1001));
    let (s, v) = a.nota("entrada", f, emissao, Some(c)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "conferencia.observacao");
    let mut c = conf(a.hoje, true, true);
    c["data_prevista"] = json!(emissao - Days::new(1));
    let (s, v) = a.nota("entrada", f, emissao, Some(c)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "conferencia.data_prevista");
    assert_eq!(auditados(&pool, "criar", Some("nota")).await, 0);
    // Emissao no passado, recebida hoje, sem prazo: prevista = emissao, atrasada.
    let (s, v) = a
        .nota("entrada", f, emissao, Some(conf(a.hoje, true, true)))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let c = &v["conferencia"];
    assert_eq!(c["data_prevista"], json!(emissao));
    assert_eq!(c["data_recebida"], json!(a.hoje));
    assert_eq!(c["no_prazo"], false);
    assert_eq!(c["nota"], "66.67");
    let (s, lida) = a
        .req(
            Method::GET,
            &format!("/notas/{}", v["id"].as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(lida["conferencia"], *c);
    // A conferencia vai no `depois` da auditoria da nota.
    let depois: Value = sqlx::query_scalar(
        "SELECT depois FROM auditoria WHERE acao = 'criar' AND entidade = 'nota'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(depois["conferencia"], *c);
    // Recebida no dia da emissao com prevista informada.
    let mut c = conf(emissao, true, true);
    c["data_prevista"] = json!(emissao);
    let (s, v) = a.nota("entrada", f, emissao, Some(c)).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["conferencia"]["no_prazo"], true);
    assert_eq!(v["conferencia"]["nota"], "100.00");
}

#[sqlx::test(migrations = "./migrations")]
async fn conferencia_proibida_na_saida(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (s, v) = a
        .req(
            Method::POST,
            "/parceiros",
            Some(
                json!({"documento": "52998224725", "nome": "C", "fornecedor": false,
                "cliente": true, "endereco": {}, "contatos": {}, "ativo": true}),
            ),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let c: Uuid = v["id"].as_str().unwrap().parse().unwrap();
    let (s, v) = a
        .nota("saida", c, a.hoje, Some(conf(a.hoje, true, true)))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "conferencia");
}

#[sqlx::test(migrations = "./migrations")]
async fn prazo_sugerido_pelo_fornecedor(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.fornecedor("45723174000110", "F", Some(5)).await;
    let (s, v) = a
        .nota(
            "entrada",
            f,
            d("2026-12-01"),
            Some(conf(d("2026-12-07"), true, true)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let c = &v["conferencia"];
    assert_eq!(c["data_prevista"], "2026-12-06");
    assert_eq!(c["no_prazo"], false);
    assert_eq!(c["nota"], "66.67");
}

/// Conferencias 100 e 66.67 e avaliacao (3, 4, 5); devolve a nota de 66.67.
async fn cenario_pesos(a: &Amb, f: Uuid) -> Value {
    a.entrada(f, a.hoje, true, true).await;
    let atrasada = a.entrada(f, a.hoje, false, true).await;
    let (s, v) = a.avaliar(f, 3, 4, 5).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    atrasada
}

#[sqlx::test(migrations = "./migrations")]
async fn qualidade_combina_pesos(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.fornecedor("45723174000110", "Forn", None).await;
    cenario_pesos(&a, f).await;
    let q = a.qualidade(f).await;
    assert_eq!(q["parceiro_id"], json!(f));
    assert_eq!(q["nome"], "Forn");
    assert_eq!(q["situacao"], "ativo");
    assert_eq!(q["nota_automatica"], "83.34");
    assert_eq!(q["nota_manual"], "75.00");
    assert_eq!(q["nota"], "80.00");
    assert_eq!(q["classe"], "A");
    assert_eq!(q["conferencias"], 2);
    assert_eq!(q["avaliacoes"], 1);
    assert_eq!(q["sugerir_bloqueio"], false);
}

#[sqlx::test(migrations = "./migrations")]
async fn estorno_tira_da_nota(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.fornecedor("45723174000110", "F", None).await;
    let atrasada = cenario_pesos(&a, f).await;
    let id = atrasada["id"].as_str().unwrap();
    let (s, v) = a
        .req(
            Method::POST,
            &format!("/notas/{id}/estornar"),
            Some(json!({"justificativa": "erro"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let q = a.qualidade(f).await;
    assert_eq!(q["nota_automatica"], "100.00");
    assert_eq!(q["conferencias"], 1);
    // Historico e ranking tambem ignoram a nota estornada.
    let h = historico(&a, f).await;
    assert_eq!(h[11]["nota"], q["nota"], "{h:?}");
    let (s, r) = a
        .req_com(&a.leitor, Method::GET, "/fornecedores/qualidade", None)
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r[0]["parceiro_id"], json!(f));
    assert_eq!(r[0]["nota_automatica"], "100.00");
    assert_eq!(r[0]["conferencias"], 1);
    // Estornar nao apaga a conferencia.
    let (_, v) = a.req(Method::GET, &format!("/notas/{id}"), None).await;
    assert_eq!(v["conferencia"]["nota"], "66.67");
}

#[sqlx::test(migrations = "./migrations")]
async fn sem_dados_sem_classe(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.fornecedor("45723174000110", "F", None).await;
    let q = a.qualidade(f).await;
    assert_eq!(q["nota_automatica"], Value::Null);
    assert_eq!(q["nota_manual"], Value::Null);
    assert_eq!(q["nota"], Value::Null);
    assert_eq!(q["classe"], Value::Null);
    assert_eq!(q["conferencias"], 0);
    assert_eq!(q["sugerir_bloqueio"], false);
    // Parceiro que nao e fornecedor nao tem qualidade.
    let (s, v) = a
        .req(
            Method::POST,
            "/parceiros",
            Some(
                json!({"documento": "52998224725", "nome": "C", "fornecedor": false,
                "cliente": true, "endereco": {}, "contatos": {}, "ativo": true}),
            ),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (s, _) = a
        .req(
            Method::GET,
            &format!("/parceiros/{}/qualidade", v["id"].as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn janela_exclui_antigos(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.fornecedor("45723174000110", "F", None).await;
    let (s, v) = a.avaliar(f, 1, 1, 1).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    sqlx::query("UPDATE avaliacao_fornecedor SET criado_em = now() - interval '13 months'")
        .execute(&pool)
        .await
        .unwrap();
    // Janela de 12 meses terminando hoje: [hoje + 1 dia - 12 meses, hoje].
    let inicio = (a.hoje + Days::new(1)) - Months::new(12);
    a.entrada(f, inicio - Days::new(1), false, false).await;
    a.entrada(f, inicio, true, true).await;
    let q = a.qualidade(f).await;
    assert_eq!(q["nota_manual"], Value::Null);
    assert_eq!(q["avaliacoes"], 0);
    assert_eq!(q["nota_automatica"], "100.00");
    assert_eq!(q["conferencias"], 1);
    assert_eq!(q["nota"], "100.00");
}

#[sqlx::test(migrations = "./migrations")]
async fn so_dados_fora_da_janela_sem_classe(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.fornecedor("45723174000110", "F", None).await;
    let (s, v) = a.avaliar(f, 1, 1, 1).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    sqlx::query("UPDATE avaliacao_fornecedor SET criado_em = now() - interval '13 months'")
        .execute(&pool)
        .await
        .unwrap();
    let inicio = (a.hoje + Days::new(1)) - Months::new(12);
    a.entrada(f, inicio - Days::new(1), false, false).await;
    let q = a.qualidade(f).await;
    assert_eq!(q["nota"], Value::Null);
    assert_eq!(q["classe"], Value::Null);
    assert_eq!(q["conferencias"], 0);
    assert_eq!(q["avaliacoes"], 0);
    assert_eq!(q["sugerir_bloqueio"], false);
}

async fn historico(a: &Amb, f: Uuid) -> Vec<Value> {
    let uri = format!("/parceiros/{f}/qualidade/historico");
    let (s, v) = a.req_com(&a.leitor, Method::GET, &uri, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v.as_array().unwrap().clone()
}

#[sqlx::test(migrations = "./migrations")]
async fn historico_tem_12_meses(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.fornecedor("45723174000110", "F", None).await;
    let mes_atual = a.hoje.with_day(1).unwrap();
    // Recebida no ultimo dia de dois meses atras.
    let recebida = (mes_atual - Months::new(1)) - Days::new(1);
    a.entrada(f, recebida, true, true).await;
    let h = historico(&a, f).await;
    assert_eq!(h.len(), 12);
    let mes = |m: NaiveDate| m.format("%Y-%m").to_string();
    assert_eq!(h[11]["mes"], mes(mes_atual));
    assert_eq!(h[0]["mes"], mes(mes_atual - Months::new(11)));
    let notas: Vec<&Value> = h.iter().map(|m| &m["nota"]).collect();
    assert!(notas[..9].iter().all(|n| n.is_null()), "{h:?}");
    assert!(notas[9..].iter().all(|n| **n == "100.00"), "{h:?}");
    assert_eq!(h[9]["classe"], "A");
    assert_eq!(h[0]["classe"], Value::Null);
    // Janela de 1 mes: so o proprio mes da conferencia.
    let (s, v) = a
        .req(
            Method::PUT,
            "/empresa/qualidade",
            Some(
                json!({"peso_automatico": 60, "janela_meses": 1, "limite_a": "80",
                "limite_b": "60", "limite_alerta": "50"}),
            ),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let h = historico(&a, f).await;
    let com_nota: Vec<usize> = (0..12).filter(|i| !h[*i]["nota"].is_null()).collect();
    assert_eq!(com_nota, vec![9], "{h:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn ranking_ordena(pool: PgPool) {
    let a = ambiente(&pool).await;
    let sem = a.fornecedor("45723174000110", "A sem dados", None).await;
    let medio = a.fornecedor("11444777000161", "B medio", None).await;
    let bom = a.fornecedor("11222333000181", "C bom", None).await;
    a.entrada(medio, a.hoje, true, false).await;
    a.entrada(bom, a.hoje, true, true).await;
    let (s, v) = a
        .req_com(&a.leitor, Method::GET, "/fornecedores/qualidade", None)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let ids: Vec<&Value> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|q| &q["parceiro_id"])
        .collect();
    assert_eq!(ids, vec![&json!(bom), &json!(medio), &json!(sem)]);
    assert_eq!(v[1]["nota"], "66.67");
    assert_eq!(v[1]["classe"], "B");
    assert_eq!(v[2]["nota"], Value::Null);
}

#[sqlx::test(migrations = "./migrations")]
async fn config_valida_e_auditada(pool: PgPool) {
    let a = ambiente(&pool).await;
    let (s, v) = a.req(Method::GET, "/empresa/qualidade", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["peso_automatico"], 60);
    assert_eq!(v["janela_meses"], 12);
    assert_eq!(v["limite_a"], "80.00");
    let nova = json!({"peso_automatico": 70, "janela_meses": 6, "limite_a": "85",
        "limite_b": "65", "limite_alerta": "40"});
    let (s, _) = a
        .req_com(
            &a.leitor,
            Method::PUT,
            "/empresa/qualidade",
            Some(nova.clone()),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let mut invalida = nova.clone();
    invalida["limite_b"] = json!("90");
    let (s, v) = a
        .req(Method::PUT, "/empresa/qualidade", Some(invalida))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "limite_a");
    let mut invalida = nova.clone();
    invalida["janela_meses"] = json!(37);
    let (s, v) = a
        .req(Method::PUT, "/empresa/qualidade", Some(invalida))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "janela_meses");
    // Tres casas: o banco arredondaria para 60.00 e 60.00 (CHECK limite_a > limite_b).
    let mut invalida = nova.clone();
    invalida["limite_a"] = json!("60.004");
    invalida["limite_b"] = json!("60.001");
    let (s, v) = a
        .req(Method::PUT, "/empresa/qualidade", Some(invalida))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "limite_a");
    assert_eq!(
        auditados(&pool, "atualizar", Some("config_qualidade")).await,
        0
    );
    let (s, v) = a
        .req(Method::PUT, "/empresa/qualidade", Some(nova.clone()))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["peso_automatico"], 70);
    let (_, v) = a.req(Method::GET, "/empresa/qualidade", None).await;
    assert_eq!(v["janela_meses"], 6);
    assert_eq!(v["limite_a"], "85.00");
    // Segunda gravacao: atualiza a linha existente.
    let (s, _) = a
        .req(Method::PUT, "/empresa/qualidade", Some(nova.clone()))
        .await;
    assert_eq!(s, StatusCode::OK);
    let linhas: Vec<(Value, Value, String)> = sqlx::query_as(
        "SELECT antes, depois, entidade_id FROM auditoria \
         WHERE acao = 'atualizar' AND entidade = 'config_qualidade' ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(linhas.len(), 2);
    assert_eq!(linhas[0].0["janela_meses"], 12);
    assert_eq!(linhas[0].1["janela_meses"], 6);
    assert_eq!(linhas[1].0["janela_meses"], 6);
    assert_eq!(linhas[0].2, a.empresa.to_string());
}

#[sqlx::test(migrations = "./migrations")]
async fn avaliacao_auditada(pool: PgPool) {
    let a = ambiente(&pool).await;
    let f = a.fornecedor("45723174000110", "F", None).await;
    for (p, at, doc, campo) in [
        (0, 3, 3, "preco"),
        (3, 6, 3, "atendimento"),
        (3, 3, 9, "documentacao"),
    ] {
        let (s, v) = a.avaliar(f, p, at, doc).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert_eq!(v["campo"], campo);
    }
    let (s, _) = a
        .req_com(
            &a.leitor,
            Method::POST,
            &format!("/parceiros/{f}/avaliacoes"),
            Some(json!({"preco": 3, "atendimento": 3, "documentacao": 3, "comentario": null})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v) = a
        .req(
            Method::POST,
            &format!("/parceiros/{f}/avaliacoes"),
            Some(json!({"preco": 3, "atendimento": 3, "documentacao": 3,
                "comentario": "x".repeat(1001)})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["campo"], "comentario");
    let (s, primeira) = a.avaliar(f, 3, 4, 5).await;
    assert_eq!(s, StatusCode::CREATED, "{primeira}");
    assert_eq!(primeira["nota"], "75.00");
    assert_eq!(primeira["avaliado_por_email"], "a@x.com");
    assert_eq!(primeira["comentario"], "ok");
    let (s, segunda) = a.avaliar(f, 5, 5, 5).await;
    assert_eq!(s, StatusCode::CREATED, "{segunda}");
    let (s, v) = a
        .req_com(
            &a.leitor,
            Method::GET,
            &format!("/parceiros/{f}/avaliacoes"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!([segunda, primeira]));
    assert_eq!(
        auditados(&pool, "criar", Some("avaliacao_fornecedor")).await,
        2
    );
    let (depois, entidade_id): (Value, String) = sqlx::query_as(
        "SELECT depois, entidade_id FROM auditoria \
         WHERE entidade = 'avaliacao_fornecedor' ORDER BY id LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut esperado = primeira.clone();
    esperado["parceiro_id"] = json!(f);
    assert_eq!(depois, esperado);
    assert_eq!(entidade_id, primeira["id"].as_str().unwrap());
}
