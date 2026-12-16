//! Configuracao persistida do app (`url_api`, `cnpj` do ultimo login e `tema`; nunca o
//! token nem a senha).
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::{io, path::Path, path::PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tema {
    Claro,
    Escuro,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub url_api: String,
    /// CNPJ (so digitos) do ultimo login bem-sucedido; vazio = nenhum.
    pub cnpj: String,
    pub tema: Tema,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            url_api: "http://localhost:8080".into(),
            cnpj: String::new(),
            tema: Tema::Claro,
        }
    }
}

impl Config {
    #[must_use]
    pub fn carregar_de(caminho: &Path) -> Config {
        std::fs::read_to_string(caminho)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn salvar_em(&self, caminho: &Path) -> io::Result<()> {
        if let Some(pai) = caminho.parent() {
            std::fs::create_dir_all(pai)?;
        }
        std::fs::write(caminho, serde_json::to_string_pretty(self)?)
    }

    /// `https://` com host; `http://` so no loopback (senha e token nao trafegam em texto
    /// puro pela rede). Ex.: "localhost:8080" sem esquema e invalido.
    #[must_use]
    pub fn url_valida(&self) -> bool {
        reqwest::Url::parse(&self.url_api).is_ok_and(|u| match u.scheme() {
            "https" => u.has_host(),
            "http" => matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
            _ => false,
        })
    }

    #[must_use]
    pub fn caminho_padrao() -> PathBuf {
        ProjectDirs::from("br", "estoque", "estoque-app").map_or_else(
            || PathBuf::from("config.json"),
            |d| d.config_dir().join("config.json"),
        )
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn config_ausente_usa_padrao() {
        let d = tempfile::tempdir().unwrap();
        let c = Config::carregar_de(&d.path().join("nao-existe.json"));
        assert_eq!(c, Config::default());
        assert_eq!(c.url_api, "http://localhost:8080");
        assert_eq!(c.tema, Tema::Claro);
    }

    #[test]
    fn config_corrompida_usa_padrao() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        std::fs::write(&p, "{lixo").unwrap();
        assert_eq!(Config::carregar_de(&p), Config::default());
    }

    #[test]
    fn salvar_e_carregar_ida_e_volta() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/config.json");
        let c = Config {
            url_api: "https://api.exemplo.com".into(),
            cnpj: "11222333000181".into(),
            tema: Tema::Escuro,
        };
        c.salvar_em(&p).unwrap();
        assert_eq!(Config::carregar_de(&p), c);
    }

    #[test]
    fn config_parcial_preserva_url() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        std::fs::write(&p, r#"{"url_api":"https://api.exemplo.com"}"#).unwrap();
        let c = Config::carregar_de(&p);
        assert_eq!(c.url_api, "https://api.exemplo.com");
        assert_eq!(c.cnpj, "");
        assert_eq!(c.tema, Tema::Claro);
    }

    #[test]
    fn url_valida_exige_https_fora_do_loopback() {
        let com = |u: &str| Config {
            url_api: u.into(),
            ..Config::default()
        };
        assert!(com("http://localhost:8080").url_valida());
        assert!(com("http://127.0.0.1:8080").url_valida());
        assert!(com("http://[::1]:8080").url_valida());
        assert!(com("https://api.exemplo.com/").url_valida());
        assert!(com("https://localhost").url_valida());
        // Senha e token nao trafegam em texto puro fora do proprio computador.
        assert!(!com("http://api.exemplo.com").url_valida());
        assert!(!com("http://192.168.0.10:8080").url_valida());
        assert!(!com("http://localhost.exemplo.com").url_valida());
        assert!(!com("localhost:8080").url_valida());
        assert!(!com("ftp://x.com").url_valida());
        assert!(!com("").url_valida());
    }
}
