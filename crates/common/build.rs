// `sqlx::migrate!` embeds db/migrations at compile time; without this, adding a migration file
// does not rebuild the crate and the binary silently ships the old migration set.
fn main() {
    println!("cargo:rerun-if-changed=../../db/migrations");
}
