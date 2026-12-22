const COMMANDS: &[&str] = &["snapshot", "command"];

fn main() {
    tauri_plugin::Builder::new(COMMANDS).build();
}
