const COMMANDS: &[&str] = &["snapshot", "command"];

fn main() {
    tauri_plugin::Builder::new(COMMANDS).ios_path("ios").build();
    // Windows and macOS have no libmpv of the system: this is the folder that `tools/app/libmpv.sh` fills.
    println!("cargo:rerun-if-env-changed=REQUIEM_LIBMPV");
    if let Ok(folder) = std::env::var("REQUIEM_LIBMPV") {
        println!("cargo:rustc-link-search=native={folder}");
    }
}
