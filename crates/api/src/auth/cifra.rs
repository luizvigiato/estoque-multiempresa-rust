//! Cifra do segredo TOTP no banco: XChaCha20-Poly1305 com a chave `API_CHAVE_2FA`.
//! O id do usuario entra como dado associado: segredo copiado para outra linha nao decifra.
use chacha20poly1305::{
    Key, KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use uuid::Uuid;

pub struct Chave2fa([u8; 32]);

// A chave nunca vai para log.
impl std::fmt::Debug for Chave2fa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Chave2fa(..)")
    }
}

impl Chave2fa {
    /// 32 bytes em hexadecimal (64 caracteres).
    ///
    /// # Errors
    /// Texto que nao e hex de 32 bytes.
    pub fn de_hex(s: &str) -> anyhow::Result<Self> {
        let bytes = hex::decode(s.trim())
            .ok()
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .ok_or_else(|| anyhow::anyhow!("API_CHAVE_2FA precisa de 32 bytes em hex"))?;
        Ok(Self(bytes))
    }

    /// `(cifrado, nonce)`; nonce aleatorio de 24 bytes (sem risco pratico de repeticao).
    #[must_use]
    pub fn cifrar(&self, usuario_id: Uuid, segredo: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let nonce = rand::random::<[u8; 24]>();
        let cifrado = XChaCha20Poly1305::new(&Key::from(self.0))
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: segredo,
                    aad: usuario_id.as_bytes(),
                },
            )
            .expect("cifrar em memoria nao falha");
        (cifrado, nonce.to_vec())
    }

    /// `None` se a chave mudou, o dado foi adulterado ou pertence a outro usuario.
    #[must_use]
    pub fn decifrar(&self, usuario_id: Uuid, cifrado: &[u8], nonce: &[u8]) -> Option<Vec<u8>> {
        let nonce = <[u8; 24]>::try_from(nonce).ok()?;
        XChaCha20Poly1305::new(&Key::from(self.0))
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: cifrado,
                    aad: usuario_id.as_bytes(),
                },
            )
            .ok()
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn ida_e_volta_so_com_a_mesma_chave_e_usuario() {
        let chave = Chave2fa::de_hex(&"ab".repeat(32)).unwrap();
        let outra = Chave2fa::de_hex(&"cd".repeat(32)).unwrap();
        let (u, v) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let (c, n) = chave.cifrar(u, b"segredo");
        assert_eq!(n.len(), 24);
        assert_eq!(chave.decifrar(u, &c, &n).as_deref(), Some(&b"segredo"[..]));
        assert!(outra.decifrar(u, &c, &n).is_none(), "chave trocada");
        assert!(chave.decifrar(v, &c, &n).is_none(), "outro usuario");
        let mut adulterado = c.clone();
        adulterado[0] ^= 1;
        assert!(chave.decifrar(u, &adulterado, &n).is_none());
        assert!(Chave2fa::de_hex("ab").is_err());
        assert!(Chave2fa::de_hex(&"zz".repeat(32)).is_err());
        assert_eq!(format!("{chave:?}"), "Chave2fa(..)");
    }
}
