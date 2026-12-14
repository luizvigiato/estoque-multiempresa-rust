//! Limite de tentativas de login por IP (janela fixa, em memoria).
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// shortcut: memoria de um processo so e IP exato (IPv6 troca de endereco dentro do /64);
/// com varias instancias da API ou abuso por IPv6, mover para Redis/proxy e agrupar por /64.
pub struct LimiteLogin {
    maximo: u32,
    janela: Duration,
    estado: Mutex<Contagens>,
}

struct Contagens {
    /// IP -> (inicio da janela, pedidos nela). `None`: conexao sem IP conhecido.
    por_ip: HashMap<Option<IpAddr>, (Instant, u32)>,
    ultima_poda: Instant,
}

impl LimiteLogin {
    #[must_use]
    pub fn novo(maximo: u32, janela: Duration) -> Self {
        Self {
            maximo,
            janela,
            estado: Mutex::new(Contagens {
                por_ip: HashMap::new(),
                ultima_poda: Instant::now(),
            }),
        }
    }

    /// Conta o pedido; `false` se o IP passou do maximo na janela atual.
    pub fn permitir(&self, ip: Option<IpAddr>) -> bool {
        // 0 desliga: atras de proxy todos chegam com o mesmo IP e o limite fica no proxy.
        if self.maximo == 0 {
            return true;
        }
        let agora = Instant::now();
        let mut e = self.estado.lock().unwrap_or_else(PoisonError::into_inner);
        // Uma poda por janela: o mapa guarda so os IPs vistos na ultima janela.
        if agora.duration_since(e.ultima_poda) >= self.janela {
            e.por_ip
                .retain(|_, (inicio, _)| agora.duration_since(*inicio) < self.janela);
            e.ultima_poda = agora;
        }
        let (inicio, n) = e.por_ip.entry(ip).or_insert((agora, 0));
        if agora.duration_since(*inicio) >= self.janela {
            (*inicio, *n) = (agora, 0);
        }
        *n = n.saturating_add(1);
        *n <= self.maximo
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn barra_apos_o_maximo_por_ip() {
        let l = LimiteLogin::novo(2, Duration::from_secs(60));
        let a = Some("10.0.0.1".parse().unwrap());
        let b = Some("10.0.0.2".parse().unwrap());
        assert!(l.permitir(a));
        assert!(l.permitir(a));
        assert!(!l.permitir(a));
        assert!(l.permitir(b), "outro IP tem a propria cota");
    }

    #[test]
    fn nova_janela_zera_e_poda() {
        let desligado = LimiteLogin::novo(0, Duration::from_secs(60));
        assert!((0..100).all(|_| desligado.permitir(None)));
        let l = LimiteLogin::novo(1, Duration::from_millis(20));
        let a = Some("10.0.0.1".parse().unwrap());
        assert!(l.permitir(a));
        assert!(!l.permitir(a));
        std::thread::sleep(Duration::from_millis(30));
        assert!(l.permitir(Some("10.0.0.2".parse().unwrap())));
        assert_eq!(l.estado.lock().unwrap().por_ip.len(), 1, "IP antigo podado");
        assert!(l.permitir(a));
    }
}
