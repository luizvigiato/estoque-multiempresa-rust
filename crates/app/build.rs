use slint_build::CompilerConfiguration;

fn main() {
    slint_build::compile_with_config(
        "ui/app.slint",
        CompilerConfiguration::new().with_bundled_translations("lang"),
    )
    .expect("falha ao compilar a UI Slint");
}
