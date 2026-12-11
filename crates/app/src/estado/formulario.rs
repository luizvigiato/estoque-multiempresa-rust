#[derive(Debug, Default)]
pub struct Formulario {
    ocupado: bool,
}

impl Formulario {
    /// False se ja ha um envio em andamento.
    pub fn iniciar_envio(&mut self) -> bool {
        !std::mem::replace(&mut self.ocupado, true)
    }

    pub fn concluir(&mut self) {
        self.ocupado = false;
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn formulario_ocupado_bloqueia_envio() {
        let mut f = Formulario::default();
        assert!(f.iniciar_envio());
        assert!(!f.iniciar_envio());
        f.concluir();
        assert!(f.iniciar_envio());
    }
}
