//! Hash de senha com Argon2id (parametros padrao da crate).
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier},
};

#[must_use]
pub fn gerar_hash(senha: &str) -> String {
    Argon2::default()
        .hash_password(senha.as_bytes())
        .expect("falha ao gerar hash Argon2")
        .to_string()
}

/// Hash invalido ou senha errada: `false`.
#[must_use]
pub fn conferir(senha: &str, hash: &str) -> bool {
    Argon2::default()
        .verify_password(senha.as_bytes(), hash)
        .is_ok()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn confere_so_a_senha_certa() {
        let h = gerar_hash("abc");
        assert!(h.starts_with("$argon2id$"));
        assert!(conferir("abc", &h));
        assert!(!conferir("abd", &h));
        assert!(!conferir("abc", "lixo"));
    }
}
