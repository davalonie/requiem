//! The iPhone app (#55): the phone interface of Android over a player in Swift, with Requiem Core between them.
//!
//! The page comes from `requiem://localhost`, as on a computer, and its `/api/` is the person's server. The queue lives
//! here and not in the page, which iOS puts to sleep with the screen locked.
//!
//! On Linux, the feature `phone-lab` opens this same app in a window, with libmpv in the place of the iPhone's player.

#[cfg(target_os = "ios")]
pub mod fetch;
mod listens;
mod player;
#[cfg(target_os = "ios")]
mod sound;
#[cfg(not(target_os = "ios"))]
mod sound_lab;
#[cfg(not(target_os = "ios"))]
use sound_lab as sound;

use std::time::Duration;

use serde_json::{Value, json};
use tauri::http::{Response, header};
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder, Wry};
use tauri_plugin_playback::contract::{Command, DataSaver, EntryId, Origin, ShuffleMode};

use crate::home::{downloads, server};
use player::{Desk, List, NOTICE, Player};
use server::Server;

pub const SCHEME: &str = "requiem";
/// The page reads it before its first line: who is signed in decides what it draws.
const STATE: &str = "/phone.js";

pub fn with_server(builder: tauri::Builder<Wry>) -> tauri::Builder<Wry> {
    builder
        .register_asynchronous_uri_scheme_protocol(SCHEME, |context, request, responder| {
            let app = context.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(if request.uri().path() == STATE {
                    state(&app)
                } else {
                    server::answer(&app, request).await
                });
            });
        })
        .invoke_handler(tauri::generate_handler![
            server::login_defaults,
            server::needs_admin,
            server::sign_in,
            server::server_answers,
            downloads::downloads_state,
            downloads::downloads_keep,
            downloads::downloads_follow,
            downloads::downloads_remove,
            downloads::downloads_songs,
            who,
            sign_out,
            open_import,
            player_command,
            player_snapshot,
            phone_settings,
            phone_setting,
            version,
        ])
        .setup(|app| {
            let handle = app.handle();
            app.manage(Server::open(handle)?);
            downloads::Downloads::start(handle)?;
            Player::start(handle, |back| sound::start(handle, back))?;
            let address = format!("{SCHEME}://localhost/").parse()?;
            let window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::CustomProtocol(address));
            #[cfg(not(target_os = "ios"))]
            let window = window.title("Requiem").inner_size(402.0, 874.0);
            let outside = handle.clone();
            window
                .on_new_window(move |url, _| {
                    open_outside(&outside, &url);
                    NewWindowResponse::Deny
                })
                .build()?;
            Ok(())
        })
}

fn state(app: &AppHandle) -> Response<Vec<u8>> {
    let server = app.state::<Server>();
    let state = json!({"signedIn": server.home().is_some(), "forget": false}).to_string();
    let script = format!(
        "globalThis.RequiemPage = {{state: () => {}}};",
        json!(state)
    );
    let mut answer = Response::new(script.into_bytes());
    let headers = answer.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/javascript"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    answer
}

/// A link out of the app, in the person's browser.
fn open_outside(app: &AppHandle, url: &tauri::Url) {
    if matches!(url.scheme(), "https" | "http") {
        let (app, url) = (app.clone(), url.clone());
        // Not in the page's own thread, which is the one that the phone answers in.
        std::thread::spawn(move || sound::open(&app, &url));
    }
}

#[tauri::command]
fn who(server: State<'_, Server>) -> Result<server::Person, String> {
    server.who().ok_or_else(|| "signedOut".into())
}

/// Leaves the account, also without a server to tell. `ended`: it was the server that ended the session.
#[tauri::command]
async fn sign_out(
    server: State<'_, Server>,
    player: State<'_, Player>,
    ended: bool,
) -> Result<(), String> {
    if !ended {
        let told = server.call("POST", "/api/logout", None);
        let _ = tokio::time::timeout(Duration::from_secs(8), told).await;
    }
    server.leave().await;
    player.ask(|_| ()).await // Its queue goes away too.
}

/// «Importar todo» is done on the web, where Spotify comes back to.
#[tauri::command]
async fn open_import(app: AppHandle, server: State<'_, Server>) -> Result<(), String> {
    let (address, _) = server.media("/?abrir=importar-todo").ok_or("signedOut")?;
    let url = address.parse().map_err(|_| "address")?;
    open_outside(&app, &url);
    Ok(())
}

#[tauri::command]
fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// What the page already has of the queue is not sent again.
#[tauri::command]
async fn player_snapshot(
    player: State<'_, Player>,
    revision: Option<u64>,
) -> Result<Value, String> {
    player.ask(move |desk| desk.snapshot(revision)).await
}

/// One order of the page, with the names that the Android app gives them (`MusicCommands.kt`).
#[tauri::command]
async fn player_command(
    player: State<'_, Player>,
    action: String,
    data: Value,
) -> Result<Value, String> {
    player.ask(move |desk| order(desk, &action, data)).await?
}

fn order(desk: &mut Desk, action: &str, mut data: Value) -> Result<Value, String> {
    let index = data["index"].as_u64().unwrap_or(0) as usize;
    let text = |name: &str| data[name].as_str().map(str::to_owned);
    let mut told = json!({});
    match action {
        "play" => {
            let list = text("playlistId").map(|id| List {
                kind: text("kind").unwrap_or_else(|| "local".into()),
                id,
            });
            let from = text("from");
            let Value::Array(tracks) = data["tracks"].take() else {
                return Err("no songs".into());
            };
            desk.play(tracks, index, list, from);
        }
        "toggle" => desk.toggle(),
        "next" => desk.step(1),
        "previous" => desk.previous(),
        "step" => desk.step(data["direction"].as_i64().unwrap_or(1) as isize),
        "jump" => desk.jump(index),
        "seek" => desk.seek(data["fraction"].as_f64().unwrap_or(0.0)),
        "shuffle" => desk.shuffle(),
        "repeat" => desk.repeat(),
        "like" => like(desk, text("at")),
        "starred" => {
            let ids: Vec<String> = serde_json::from_value(data["ids"].take()).unwrap_or_default();
            desk.starred(&ids, data["starred"].as_str().map(str::to_owned));
        }
        "add" | "end" | "playNext" => {
            let track = data["track"].take();
            let token = desk.queue(track, |tracks| match action {
                "add" => Command::Enqueue { tracks },
                "end" => Command::Append { tracks },
                _ => Command::PlayNext { tracks },
            });
            told["token"] = json!(token);
        }
        "undo" => {
            let entry_id = EntryId::new(text("token").ok_or("no token")?);
            desk.command(Command::UndoQueued { entry_id }, Origin::Ui);
        }
        "remove" => desk.remove(index),
        "move" => desk.move_to(index, data["to"].as_u64().unwrap_or(0) as usize),
        "clear" => desk.clear_upcoming(),
        "close" => desk.close(),
        "sleep" => told["sleep"] = desk.sleep(data["minutes"].as_u64()),
        "haptic" => desk.haptic(),
        "dismissError" => desk.dismiss_error(),
        "audition" => {
            let resume_after = data["resumeAfter"] == true;
            desk.audition(data["track"].take(), resume_after);
        }
        "stopAudition" => desk.stop_audition(data["resume"] != false),
        "continuation" => {
            let enabled = data["enabled"] == true;
            desk.command(Command::SetContinuation { enabled }, Origin::Ui);
        }
        _ => return Err("unknown order".into()),
    }
    Ok(told)
}

/// The heart of the song that plays: at once, and back if the server refuses.
fn like(desk: &mut Desk, at: Option<String>) {
    let Some((id, before)) = desk.liked() else {
        return;
    };
    let liked = before.is_some();
    desk.starred(std::slice::from_ref(&id), at.filter(|_| !liked));
    let (app, me) = desk.ways();
    tauri::async_runtime::spawn(async move {
        let order = if liked { "unstar" } else { "star" };
        let Ok(url) = reqwest::Url::parse_with_params("http://x/", [("id", &id)]) else {
            return;
        };
        let path = format!("/api/library/{order}?{}", url.query().unwrap_or_default());
        let said = app.state::<Server>().call("GET", &path, None).await;
        if said.is_some_and(|(_, said)| said["subsonic-response"]["status"] == "ok") {
            let _ = app.emit(NOTICE, json!({"libraryChanged": true}));
        } else {
            me.run(move |desk| desk.starred(&[id], before));
        }
    });
}

#[tauri::command]
async fn phone_settings(player: State<'_, Player>) -> Result<Value, String> {
    let told =
        |desk: &mut Desk| json!({"saver": desk.settings.saver, "shuffleMode": desk.settings.mode});
    player.ask(told).await
}

#[tauri::command]
async fn phone_setting(
    player: State<'_, Player>,
    setting: String,
    value: Value,
) -> Result<(), String> {
    let wrong = |_| "not a choice".to_owned();
    match setting.as_str() {
        "saver" => {
            let saver: DataSaver = serde_json::from_value(value).map_err(wrong)?;
            let change = move |desk: &mut Desk| {
                desk.settings.saver = saver;
                desk.save_settings();
            };
            player.ask(change).await
        }
        "shuffleMode" => {
            let mode: ShuffleMode = serde_json::from_value(value).map_err(wrong)?;
            player.ask(move |desk| desk.shuffle_as(mode)).await
        }
        _ => Err("unknown setting".into()),
    }
}
