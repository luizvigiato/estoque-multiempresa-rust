//! Tokens de sessao opacos: o cliente recebe o token, o banco guarda so o SHA-256.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

/// Token base64url de 32 bytes aleatorios e o seu SHA-256.
#[must_use]
pub fn novo_token() -> (String, Vec<u8>) {
    let token = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    let hash = hash_token(&token);
    (token, hash)
}

#[must_use]
pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn token_tem_43_caracteres_e_hash_confere() {
        let (t, h) = novo_token();
        assert_eq!(t.len(), 43);
        assert_eq!(h, hash_token(&t));
        assert_ne!(t, novo_token().0);
    }
}
