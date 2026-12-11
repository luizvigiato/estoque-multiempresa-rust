use slint_build::CompilerConfiguration;

fn main() {
    // Debug info permite a busca de elementos (ElementHandle) nos testes; release fica sem.
    let debug = std::env::var("PROFILE").is_ok_and(|p| p == "debug");
    slint_build::compile_with_config(
        "ui/app.slint",
        CompilerConfiguration::new()
            .with_bundled_translations("lang")
            .with_debug_info(debug),
    )
    .expect("falha ao compilar a UI Slint");
}
