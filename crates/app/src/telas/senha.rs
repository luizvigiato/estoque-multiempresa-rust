//! Troca da propria senha (`POST /auth/senha`): dialogo do menu do usuario ou tela
//! obrigatoria apos entrar com senha temporaria. As senhas digitadas somem da UI ao terminar.
use super::shell::{Shell, erro_campo};
use crate::cliente::ErroCliente;
use crate::{AppWindow, SenhaUi, Tela};
use dominio::{
    auth::{TrocaSenha, senha_valida},
    erros::CodigoErro,
};
use slint::{ComponentHandle, SharedString};

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<SenhaUi>();
    let trocar = s.com(|s, j, ()| trocar(s, j));
    g.on_trocar(move || trocar(()));
    let fechar = s.com(|_, j, ()| limpar(j));
    g.on_fechar(move || fechar(()));
}

fn trocar(s: &Shell, j: &AppWindow) {
    let g = j.global::<SenhaUi>();
    let pedido = TrocaSenha {
        atual: g.get_atual().into(),
        nova: g.get_nova().into(),
    };
    if !senha_valida(&pedido.nova) {
        return erro_campo(j, "nova", "SENHA_TAMANHO");
    }
    if pedido.nova == pedido.atual {
        return erro_campo(j, "nova", "SENHA_IGUAL");
    }
    if g.get_confirmacao() != pedido.nova.as_str() {
        return erro_campo(j, "confirmacao", "SENHAS_DIFERENTES");
    }
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    s.enviar(
        &[],
        // O erro volta como valor: senha atual errada tem mensagem propria no campo.
        async move { Ok(cliente.trocar_senha(&pedido).await) },
        |s, j, r| match r {
            Ok(()) => concluir(s, j),
            Err(ErroCliente::Api {
                codigo: CodigoErro::DadosInvalidos,
                campo: Some(c),
            }) if c == "atual" => erro_campo(j, "atual", "SENHA_ATUAL_ERRADA"),
            Err(e) => s.erro_de_envio(j, &e, &["nova"]),
        },
    );
}

fn concluir(s: &Shell, j: &AppWindow) {
    limpar(j);
    let obrigatoria = s
        .estado
        .borrow_mut()
        .sessao
        .as_mut()
        .is_some_and(|x| std::mem::take(&mut x.eu.trocar_senha));
    if obrigatoria {
        // Agora a sessao e completa: menu, filial e a tela inicial.
        j.set_tela_atual(Tela::Inicio);
        s.mostrar_sessao(j);
        s.carregar_tela(j);
        s.carregar_filiais_da_empresa();
    } else {
        j.set_aviso("SENHA_TROCADA".into());
    }
}

/// Fecha o dialogo e apaga as senhas digitadas (tambem no fim da sessao).
pub(crate) fn limpar(j: &AppWindow) {
    let g = j.global::<SenhaUi>();
    g.set_atual(SharedString::new());
    g.set_nova(SharedString::new());
    g.set_confirmacao(SharedString::new());
    g.set_dialogo_aberto(false);
}
