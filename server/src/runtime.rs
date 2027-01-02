//! Resources of one server instance. Only the server process owns the database directory.
use crate::{ApiError, http::Clients, session};
use axum::{
    Router,
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use requiem_contract::ErrorCode;
use requiem_store::{Store, migrate, now_ms, recover_interrupted_jobs};
use std::{
    io,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{net::TcpListener, sync::Semaphore, task, time};
use tokio_util::sync::CancellationToken;
use tower_http::{limit::RequestBodyLimitLayer, services::ServeDir};

#[derive(Clone)]
pub struct Config {
    pub data: PathBuf,
    pub web: PathBuf,
    pub music: PathBuf,
    pub public_origin: Option<String>,
    pub navidrome_url: String,
    pub access: crate::AccessConfig,
    pub storage: requiem_store::Config,
    pub sources: crate::SourcesConfig,
    pub(crate) helper: crate::helper::Config,
    pub(crate) pacing: crate::stream::pacing::Pacing,
    pub(crate) low: crate::stream::low::LowConfig,
    pub(crate) copies: crate::stream::cache::CacheConfig,
    /// Tests only: a local media server accepted as the provider's.
    #[cfg(test)]
    pub(crate) media_origin: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            data: "runtime/1.0".into(),
            web: "frontend/dist".into(),
            music: "/music".into(),
            public_origin: None,
            navidrome_url: "http://navidrome:4533/".into(),
            access: crate::AccessConfig::default(),
            storage: requiem_store::Config::default(),
            sources: crate::SourcesConfig::default(),
            helper: crate::helper::Config::default(),
            pacing: crate::stream::pacing::Pacing::default(),
            low: crate::stream::low::LowConfig::default(),
            copies: crate::stream::cache::CacheConfig::default(),
            #[cfg(test)]
            media_origin: None,
        }
    }
}

impl Config {
    pub fn from_env() -> io::Result<Self> {
        use crate::env;
        let mut cfg = Self::default();
        for (key, path) in [
            ("REQUIEM_DATA_DIR", &mut cfg.data),
            ("REQUIEM_WEB_DIR", &mut cfg.web),
            ("MUSIC_DIR", &mut cfg.music),
        ] {
            if let Some(value) = env::path(key) {
                *path = PathBuf::from(value);
            }
        }
        cfg.public_origin = env::text("MUSIC_PUBLIC_ORIGIN");
        if let Some(url) = env::text("NAVIDROME_URL") {
            cfg.navidrome_url = url
        }
        fn number<T: std::str::FromStr>(key: &str, target: &mut T) -> io::Result<()> {
            if let Some(value) = env::number(key)? {
                *target = value;
            }
            Ok(())
        }
        number("REQUIEM_STORE_QUEUE", &mut cfg.storage.queue_capacity)?;
        number("REQUIEM_STORE_READERS", &mut cfg.storage.readers)?;
        number("REQUIEM_SQLITE_CACHE_KIB", &mut cfg.storage.page_cache_kib)?;
        number("REQUIEM_SQLITE_HEAP_BYTES", &mut cfg.storage.heap_bytes)?;
        number("REQUIEM_CACHE_BYTES", &mut cfg.storage.cache_bytes)?;
        cfg.access = crate::AccessConfig::from_env()?;
        cfg.sources = crate::SourcesConfig::from_env()?;
        cfg.helper = crate::helper::Config::from_env()?;
        cfg.pacing = crate::stream::pacing::Pacing::from_env()?;
        cfg.low = crate::stream::low::LowConfig::from_env()?;
        cfg.copies = crate::stream::cache::CacheConfig::from_env()?;
        Ok(cfg)
    }
}

const BLOCKING_SLOTS: u32 = 2;

pub struct Server {
    pub(crate) store: Store,
    pub(crate) config: Config,
    pub(crate) blocking: Arc<Semaphore>,
    pub clients: Clients,
    pub(crate) access: crate::access::Access,
    pub(crate) library: crate::library::Library,
    pub(crate) playlists: crate::playlists::Playlists,
    pub(crate) helper: Arc<crate::helper::Helper>,
    /// Stream locations the helper resolved (#81, #83).
    pub(crate) streams: crate::helper::streams::Streams,
    pub(crate) searches: crate::search::Searches,
    /// The catalogue providers of #86, shared by every account (#88, #89).
    pub(crate) providers: crate::providers::Providers,
    pub(crate) home: crate::home::Home,
    pub(crate) audio: crate::stream::Audio,
    pub(crate) updates: crate::updates::Updates,
    stop: CancellationToken,
    #[cfg(unix)]
    _lock: std::fs::File,
}

impl Server {
    pub async fn open(config: Config) -> io::Result<Arc<Self>> {
        let stop = CancellationToken::new();
        let startup = stop.clone();
        let server = task::spawn_blocking(move || -> io::Result<_> {
            let clients = Clients::new(&config.navidrome_url, startup.clone())?;
            std::fs::create_dir_all(&config.data)?;
            if config.web.try_exists()?
                && config
                    .data
                    .canonicalize()?
                    .starts_with(config.web.canonicalize()?)
            {
                return Err(io::Error::other("database directory inside web root"));
            }
            #[cfg(unix)]
            let lock = {
                let dir = std::fs::File::open(&config.data)?;
                dir.try_lock()
                    .map_err(|_| io::Error::other("data directory already in use"))?;
                dir
            };
            if crate::convert::unfinished(&config.data)? {
                return Err(io::Error::other(
                    "a conversion from 0.X did not finish here: run requiem-convert again",
                ));
            }
            let store =
                Store::open(&config.data, config.storage.clone()).map_err(io::Error::other)?;
            let access = crate::access::Access::open(&config)?;
            if access.managed {
                // A save stopped between storing and linking leaves an unlinked copy (#18).
                let removed = crate::library::sweep_store(&config.music)?;
                if removed > 0 {
                    eprintln!("removed {removed} unlinked copies from the song store");
                }
            }
            Ok(Arc::new(Self {
                library: crate::library::Library::new(&config),
                playlists: crate::playlists::Playlists::new(),
                helper: crate::helper::Helper::new(
                    config.helper.placed(&config.data),
                    Arc::new(crate::helper::RealClock),
                ),
                searches: crate::search::Searches::default(),
                providers: crate::providers::Providers::from_env()?,
                home: crate::home::Home::default(),
                updates: crate::updates::Updates::default(),
                streams: crate::helper::streams::Streams::new(
                    500,
                    Arc::new(crate::helper::RealClock),
                ),
                audio: crate::stream::Audio::new(
                    config.low.placed(&config.data, &config.copies.dir),
                    config
                        .copies
                        .placed(&config.data, &config.music, &config.web)?,
                ),
                access,
                config,
                store,
                clients,
                blocking: Arc::new(Semaphore::new(BLOCKING_SLOTS as usize)),
                stop: startup,
                #[cfg(unix)]
                _lock: lock,
            }))
        })
        .await
        .map_err(|_| io::Error::other("initialization failed"))??;
        let active = server
            .store
            .facts
            .write(|c| {
                if migrate::activation_blockers(c)? != (0, 0) {
                    return Ok(false);
                }
                recover_interrupted_jobs(c, now_ms())?;
                Ok(true)
            })
            .map_err(io::Error::other)?
            .await
            .map_err(io::Error::other)?;
        if !active {
            return Err(io::Error::other(
                "database activation blocked by unresolved rows or foreign keys",
            ));
        }
        Ok(server)
    }

    pub fn router(self: &Arc<Self>) -> Router {
        let limits = RequestBodyLimitLayer::new(1024 * 1024);
        let limited = Router::new()
            .merge(crate::access::routes())
            .merge(crate::library::routes())
            .merge(crate::listening::routes())
            .merge(crate::home::routes())
            .merge(crate::playlists::routes())
            .merge(crate::search::routes())
            .merge(crate::stream::routes())
            .merge(crate::updates::routes())
            .route("/api/stats", get(session::stats))
            .with_state(self.clone())
            .merge(crate::public_routes())
            .fallback_service(ServeDir::new(&self.config.web))
            .layer(limits);
        // A cover upload reads its body in pieces up to its own 8 MiB limit (413 with 0.X's text);
        // imports have their own limits too.
        let routes = crate::playlists::upload_routes()
            .merge(crate::library::import_routes())
            .merge(crate::library::upload_routes())
            .with_state(self.clone())
            .merge(limited);
        routes
            .layer(middleware::map_response(crate::access::redact_rejection))
            .layer(middleware::from_fn_with_state(
                self.stop.clone(),
                request_lifetime,
            ))
            .layer(middleware::from_fn(crate::security_headers))
    }

    pub async fn run(
        self: Arc<Self>,
        listener: TcpListener,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        let stop = self.stop.clone();
        let _cancel_on_drop = stop.clone().drop_guard();
        let maintenance = tokio::spawn(self.clone().housekeeping());
        let signal = stop.clone();
        let serving = axum::serve(
            listener,
            self.router()
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            shutdown.await;
            signal.cancel()
        })
        .into_future();
        tokio::pin!(serving);
        let result = tokio::select! {
            result=&mut serving=>result,
            ()=stop.cancelled()=>time::timeout(Duration::from_secs(5),&mut serving)
                .await.unwrap_or_else(|_|Err(io::Error::new(io::ErrorKind::TimedOut,"HTTP shutdown timed out"))),
        };
        stop.cancel();
        maintenance
            .await
            .map_err(|_| io::Error::other("maintenance task failed"))?;
        // A dropped request may already have handed a sample to a blocking worker.
        let _drained = self.blocking.acquire_many(BLOCKING_SLOTS).await;
        result
    }

    async fn housekeeping(self: Arc<Self>) {
        let mut interval = time::interval(Duration::from_secs(3600));
        interval.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        // Songs in memory nobody listens to any more go within a minute of their time (#84).
        let mut copies = time::interval(Duration::from_secs(60));
        copies.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        // The Python helper: stopped when idle, kept up when persistent (#81).
        let mut helper = time::interval(Duration::from_secs(1));
        helper.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                ()=self.stop.cancelled()=>break,
                _=interval.tick()=>{
                    if self.store.maintain(now_ms()).await.is_err(){
                        eprintln!("database maintenance failed, will retry next hour");
                    }
                    // Data-saving copies past their time, even when nobody asks for one (#83).
                    let low = self.audio.low.clone();
                    let _ = task::spawn_blocking(move || low.sweep()).await;
                }
                _=copies.tick()=>{
                    let copies = self.audio.copies.clone();
                    let _ = task::spawn_blocking(move || copies.sweep(SystemTime::now())).await;
                }
                _=helper.tick()=>{
                    self.helper.check_idle().await;
                    self.helper.keep_running().await;
                }
            }
        }
        self.helper.stop().await;
    }
}

/// How long a request may take before its answer starts. Most answer at once; a few wait for
/// Navidrome to scan or for ffmpeg, and bound that waiting themselves.
fn budget(req: &Request) -> Duration {
    let path = req.uri().path();
    let method = req.method();
    if method == axum::http::Method::POST
        && path.starts_with("/api/sources/")
        && path.ends_with("/save")
    {
        Duration::from_secs(300)
    } else if method == axum::http::Method::DELETE && path.starts_with("/api/track/") {
        Duration::from_secs(90)
    } else if method == axum::http::Method::POST && path == "/api/rescan" {
        Duration::from_secs(30)
    } else if method == axum::http::Method::PUT && path.starts_with("/api/playlist-covers/") {
        // Up to 8 MiB from a phone, then one conversion at a time.
        Duration::from_secs(120)
    } else if crate::stream::is_audio(path) {
        // It has its own limit, which also tells the log what happened.
        crate::stream::ANSWER + Duration::from_secs(5)
    } else {
        Duration::from_secs(15)
    }
}

async fn request_lifetime(
    State(stop): State<CancellationToken>,
    req: Request,
    next: Next,
) -> Response {
    let limit = budget(&req);
    tokio::select! {
        biased;
        ()=stop.cancelled()=>ApiError::busy().into_response(),
        result=time::timeout(limit,next.run(req))=>result.unwrap_or_else(|_|{
            ApiError::new(StatusCode::GATEWAY_TIMEOUT,ErrorCode::NetworkUnavailable).into_response()
        })
    }
}
