//! `requiem-server`: listens on REQUIEM_LISTEN (default 127.0.0.1:8080) and stops cleanly on SIGTERM or Ctrl-C.

use std::net::SocketAddr;

fn main() -> std::io::Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(8)
        .build()?
        .block_on(start())
}

async fn start() -> std::io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        let server = requiem_server::Server::open(requiem_server::Config::from_env()?).await?;
        return server.account_command(&args).await;
    }
    let addr: SocketAddr = std::env::var("REQUIEM_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8080".to_owned())
        .parse()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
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
