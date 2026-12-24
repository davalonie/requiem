//! `requiem-server`: listens on REQUIEM_LISTEN (default 127.0.0.1:8080) and stops cleanly on SIGTERM or Ctrl-C.

fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let Some(code) = requiem_server::setup::command(&args) {
        std::process::exit(code);
    }
    // What the server writes is for its own user: databases, keys, songs and copies.
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let ended = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(8)
        .build()
        .and_then(|runtime| runtime.block_on(start(args)));
    match ended {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("requiem-server: {why}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn start(args: Vec<String>) -> std::io::Result<()> {
    if !args.is_empty() {
        let server = requiem_server::Server::open(requiem_server::Config::from_env()?).await?;
        return server.account_command(&args).await;
    }
    let listener = tokio::net::TcpListener::bind(requiem_server::env::listen()?).await?;
    let server = requiem_server::Server::open(requiem_server::Config::from_env()?).await?;
    eprintln!("requiem-server listening on {}", listener.local_addr()?);
    server.run(listener, shutdown()).await
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
}
