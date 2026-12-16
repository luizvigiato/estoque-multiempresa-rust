//! Verificacao em duas etapas: o passo do codigo no login (`POST /auth/2fa`, com o codigo do
//! aplicativo ou um de recuperacao) e a Seguranca da conta (`/auth/2fa/iniciar`, `confirmar`,
//! `desativar`). Desafio, segredo, QR e codigos de recuperacao so ficam na memoria enquanto o
//! passo esta aberto: nada vai para o disco, e tudo some ao concluir, cancelar ou sair.
use super::shell::{Shell, erro_campo, modelo};
use crate::cliente::ErroCliente;
use crate::{AppWindow, DoisFatoresUi, ErroCampo};
use dominio::{
    auth::{CodigoDoisFatores, ConfirmacaoDoisFatores, SenhaDoisFatores},
    erros::CodigoErro,
};
use slint::{ComponentHandle, Image, Model, Rgb8Pixel, SharedPixelBuffer, SharedString};

/// Desafio do login (token de uso unico, 5 min) e o CNPJ a lembrar se o codigo valer.
pub(crate) struct Desafio {
    pub(crate) desafio: String,
    pub(crate) cnpj: String,
}

pub(crate) fn conectar(s: &Shell, j: &AppWindow) {
    let g = j.global::<DoisFatoresUi>();
    let enviar = s.com(|s, j, ()| enviar_codigo(s, j));
    g.on_enviar_codigo(move || enviar(()));
    let voltar = s.com(|s, j, ()| voltar_login(s, j));
    g.on_voltar_login(move || voltar(()));
    let abrir = s.com(|s, j, ()| abrir_seguranca(s, j));
    g.on_abrir_seguranca(move || abrir(()));
    let iniciar = s.com(|s, j, ()| iniciar(s, j));
    g.on_iniciar(move || iniciar(()));
    let confirmar = s.com(|s, j, ()| confirmar(s, j));
    g.on_confirmar(move || confirmar(()));
    let desativar = s.com(|s, j, ()| desativar(s, j));
    g.on_desativar(move || desativar(()));
    let fechar = s.com(|_, j, ()| {
        if j.global::<DoisFatoresUi>().get_codigos().row_count() > 0 {
            j.set_aviso("DOIS_FATORES_ATIVADO".into());
        }
        limpar_seguranca(j);
    });
    g.on_fechar_seguranca(move || fechar(()));
}

/// Senha certa de quem tem 2FA: guarda o desafio e mostra o passo do codigo.
pub(crate) fn pedir_codigo(s: &Shell, j: &AppWindow, desafio: String, cnpj: String) {
    s.estado.borrow_mut().desafio = Some(Desafio { desafio, cnpj });
    limpar_login(j);
    j.global::<DoisFatoresUi>().set_desafio_aberto(true);
}

/// Seis digitos (espacos ignorados, como na API).
fn codigo_totp(texto: &str) -> Option<String> {
    let c: String = texto.chars().filter(|c| !c.is_whitespace()).collect();
    (c.len() == 6 && c.bytes().all(|b| b.is_ascii_digit())).then_some(c)
}

fn enviar_codigo(s: &Shell, j: &AppWindow) {
    let g = j.global::<DoisFatoresUi>();
    let codigo = if g.get_recuperacao() {
        let digitado = g.get_codigo().trim().to_owned();
        if digitado.is_empty() {
            return erro_campo(j, "codigo", "OBRIGATORIO");
        }
        digitado
    } else {
        match codigo_totp(&g.get_codigo()) {
            Some(digitado) => digitado,
            None => return erro_campo(j, "codigo", "CODIGO_6_DIGITOS"),
        }
    };
    let (cliente, desafio) = {
        let estado = s.estado.borrow();
        let Some(pendente) = &estado.desafio else {
            return;
        };
        (estado.cliente.clone(), pendente.desafio.clone())
    };
    s.enviar(
        &[],
        // Erros voltam como valor: desafio vencido e codigo errado tem tratamento proprio.
        async move {
            let login = match cliente
                .segundo_fator(&CodigoDoisFatores { desafio, codigo })
                .await
            {
                Ok(login) => login,
                Err(erro) => return Ok(Err(erro)),
            };
            let eu = cliente.com_token(login.token.clone()).eu().await?;
            Ok(Ok((login.token, eu)))
        },
        |s, j, r| match r {
            Ok((token, eu)) => {
                let cnpj = s.estado.borrow_mut().desafio.take().map(|d| d.cnpj);
                limpar_login(j);
                s.abrir_sessao(j, token, eu, cnpj.unwrap_or_default());
            }
            Err(ErroCliente::Api {
                codigo: CodigoErro::NaoAutenticado,
                ..
            }) => {
                voltar_login(s, j);
                j.set_aviso("DESAFIO_VENCIDO".into());
            }
            Err(ErroCliente::Api {
                codigo: CodigoErro::CredenciaisInvalidas,
                ..
            }) => {
                let g = j.global::<DoisFatoresUi>();
                g.set_codigo(SharedString::new());
                let chave = if g.get_recuperacao() {
                    "RECUPERACAO_INVALIDA"
                } else {
                    "CODIGO_INVALIDO"
                };
                erro_campo(j, "codigo", chave);
            }
            Err(e) => s.aviso_de_erro(j, &e),
        },
    );
}

/// Abandona o desafio e volta para a senha.
fn voltar_login(s: &Shell, j: &AppWindow) {
    s.estado.borrow_mut().desafio = None;
    limpar_login(j);
    j.global::<ErroCampo>().set_campo(SharedString::new());
}

fn abrir_seguranca(s: &Shell, j: &AppWindow) {
    let ativo = s
        .estado
        .borrow()
        .sessao
        .as_ref()
        .is_some_and(|x| x.eu.dois_fatores);
    limpar_seguranca(j);
    j.global::<ErroCampo>().set_campo(SharedString::new());
    let g = j.global::<DoisFatoresUi>();
    g.set_ativo(ativo);
    g.set_seguranca_aberta(true);
}

/// Senha errada (422 `senha`) tem mensagem propria no campo.
fn senha_errada(e: &ErroCliente) -> bool {
    matches!(e, ErroCliente::Api { codigo: CodigoErro::DadosInvalidos, campo: Some(c) } if c == "senha")
}

fn senha(j: &AppWindow) -> Option<SenhaDoisFatores> {
    let senha = j.global::<DoisFatoresUi>().get_senha();
    if senha.is_empty() {
        erro_campo(j, "senha", "OBRIGATORIO");
        return None;
    }
    Some(SenhaDoisFatores {
        senha: senha.into(),
    })
}

fn iniciar(s: &Shell, j: &AppWindow) {
    let (Some(pedido), Some(cliente)) = (senha(j), s.estado.borrow().cliente_sessao()) else {
        return;
    };
    s.enviar(
        &[],
        async move { Ok(cliente.iniciar_2fa(&pedido).await) },
        |s, j, r| match r {
            Ok(inicio) => {
                let g = j.global::<DoisFatoresUi>();
                g.set_senha(SharedString::new());
                g.set_codigo(SharedString::new());
                g.set_qr(qr(&inicio.uri));
                g.set_segredo(em_grupos(&inicio.segredo).into());
            }
            Err(e) if senha_errada(&e) => erro_campo(j, "senha", "SENHA_ATUAL_ERRADA"),
            Err(e) => s.erro_de_envio(j, &e, &[]),
        },
    );
}

fn confirmar(s: &Shell, j: &AppWindow) {
    let Some(codigo) = codigo_totp(&j.global::<DoisFatoresUi>().get_codigo()) else {
        return erro_campo(j, "codigo", "CODIGO_6_DIGITOS");
    };
    let Some(cliente) = s.estado.borrow().cliente_sessao() else {
        return;
    };
    s.enviar(
        &[],
        async move {
            Ok(cliente
                .confirmar_2fa(&ConfirmacaoDoisFatores { codigo })
                .await)
        },
        |s, j, r| match r {
            Ok(c) => {
                marcar_ativo(s, true);
                let g = j.global::<DoisFatoresUi>();
                g.set_ativo(true);
                g.set_segredo(SharedString::new());
                g.set_qr(Image::default());
                g.set_codigo(SharedString::new());
                g.set_codigos_texto(c.codigos.join("\n").into());
                g.set_codigos(modelo(
                    c.codigos.into_iter().map(SharedString::from).collect(),
                ));
            }
            Err(ErroCliente::Api {
                codigo: CodigoErro::DadosInvalidos,
                campo: Some(c),
            }) if c == "codigo" => {
                j.global::<DoisFatoresUi>().set_codigo(SharedString::new());
                erro_campo(j, "codigo", "CODIGO_INVALIDO");
            }
            Err(e) => s.erro_de_envio(j, &e, &[]),
        },
    );
}

fn desativar(s: &Shell, j: &AppWindow) {
    let (Some(pedido), Some(cliente)) = (senha(j), s.estado.borrow().cliente_sessao()) else {
        return;
    };
    s.enviar(
        &[],
        async move { Ok(cliente.desativar_2fa(&pedido).await) },
        |s, j, r| match r {
            Ok(()) => {
                marcar_ativo(s, false);
                limpar_seguranca(j);
                j.global::<DoisFatoresUi>().set_ativo(false);
                j.set_aviso("DOIS_FATORES_DESATIVADO".into());
            }
            Err(e) if senha_errada(&e) => erro_campo(j, "senha", "SENHA_ATUAL_ERRADA"),
            Err(e) => s.erro_de_envio(j, &e, &[]),
        },
    );
}

fn marcar_ativo(s: &Shell, ativo: bool) {
    if let Some(x) = s.estado.borrow_mut().sessao.as_mut() {
        x.eu.dois_fatores = ativo;
    }
}

/// `ABCDEFGH...` -> `ABCD EFGH ...` (mais facil de ler e digitar no aplicativo).
fn em_grupos(segredo: &str) -> String {
    segredo
        .as_bytes()
        .chunks(4)
        .map(|g| String::from_utf8_lossy(g).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// QR da URI `otpauth://`, um pixel por modulo e 4 modulos de margem branca (a UI amplia
/// sem suavizar). URI que nao cabe num QR: imagem vazia (a chave em texto continua la).
fn qr(uri: &str) -> Image {
    const MARGEM: usize = 4;
    let Ok(codigo) = qrcode::QrCode::new(uri.as_bytes()) else {
        return Image::default();
    };
    let n = codigo.width();
    let lado = n + 2 * MARGEM;
    let Ok(lado32) = u32::try_from(lado) else {
        return Image::default();
    };
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(lado32, lado32);
    let px = buf.make_mut_slice();
    px.fill(Rgb8Pixel::new(255, 255, 255));
    for (i, cor) in codigo.to_colors().into_iter().enumerate() {
        if cor == qrcode::Color::Dark {
            px[(i / n + MARGEM) * lado + i % n + MARGEM] = Rgb8Pixel::new(0, 0, 0);
        }
    }
    Image::from_rgb8(buf)
}

fn limpar_login(j: &AppWindow) {
    let g = j.global::<DoisFatoresUi>();
    g.set_desafio_aberto(false);
    g.set_recuperacao(false);
    g.set_codigo(SharedString::new());
}

/// Fecha a Seguranca da conta e apaga senha, segredo, QR e codigos de recuperacao.
fn limpar_seguranca(j: &AppWindow) {
    let g = j.global::<DoisFatoresUi>();
    g.set_seguranca_aberta(false);
    g.set_senha(SharedString::new());
    g.set_codigo(SharedString::new());
    g.set_segredo(SharedString::new());
    g.set_qr(Image::default());
    g.set_codigos(modelo(Vec::new()));
    g.set_codigos_texto(SharedString::new());
}

/// Fim de sessao: nada do 2FA fica na UI.
pub(crate) fn limpar(j: &AppWindow) {
    limpar_login(j);
    limpar_seguranca(j);
    j.global::<DoisFatoresUi>().set_ativo(false);
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn codigo_de_seis_digitos() {
        assert_eq!(codigo_totp(" 123 456 ").as_deref(), Some("123456"));
        assert_eq!(codigo_totp("12345"), None);
        assert_eq!(codigo_totp("1234567"), None);
        assert_eq!(codigo_totp("12a456"), None);
    }

    #[test]
    fn chave_em_grupos_de_quatro() {
        assert_eq!(em_grupos("ABCDEFGHIJ"), "ABCD EFGH IJ");
        assert_eq!(em_grupos(""), "");
    }

    #[test]
    fn qr_tem_margem_branca_e_modulos_escuros() {
        let img = qr("otpauth://totp/E:ana%40x.com?secret=ABCD");
        let t = img.size();
        assert_eq!(t.width, t.height);
        let buf = img.to_rgb8().unwrap();
        let px = buf.as_slice();
        // Canto (margem) branco; o canto do padrao de busca, logo depois da margem, escuro.
        assert_eq!(px[0], Rgb8Pixel::new(255, 255, 255));
        let w = t.width as usize;
        assert_eq!(px[4 * w + 4], Rgb8Pixel::new(0, 0, 0));
    }
}
