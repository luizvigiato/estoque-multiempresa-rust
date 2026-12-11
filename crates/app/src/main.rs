use app::{AppWindow, config::Config, telas::shell};
use slint::ComponentHandle;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Runtime vivo ate o fim: as tarefas de rede rodam nele, fora da thread da UI.
    let runtime = tokio::runtime::Runtime::new()?;
    let caminho = Config::caminho_padrao();
    let config = caminho.exists().then(|| Config::carregar_de(&caminho));
    let janela = AppWindow::new()?;
    shell::conectar(&janela, runtime.handle().clone(), config, caminho);
    janela.run()?;
    Ok(())
}
