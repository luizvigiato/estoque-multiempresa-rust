// Recompila quando uma migration nova entra (`sqlx::test` embute as migrations).
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
