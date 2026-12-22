//! `requiem-convert`: turns a stopped 0.X data folder into a new 1.0 one (#90). Apart from the server.
fn main() {
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let args: Vec<_> = std::env::args().skip(1).collect();
    std::process::exit(requiem_server::convert::command(&args));
}
