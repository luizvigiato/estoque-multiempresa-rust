// Recompila quando uma migration nova entra (`sqlx::migrate!` embute as migrations).
fn main() {
    println!("cargo:rerun-if-changed=../api/migrations");
}
