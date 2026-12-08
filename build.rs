// Migrations are embedded with `sqlx::migrate!`. Cargo doesn't notice new
// files in `migrations/` on its own, so tell it to rebuild when they change.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
