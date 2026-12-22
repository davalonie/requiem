//! The session belongs to the app and not to its window, and the interface may ask only for what it needs (#64).

use serde_json::{Value, json};
use tauri::test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder};
use tauri::webview::InvokeRequest;
use tauri::{App, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

fn app() -> App<MockRuntime> {
    requiem_app::with_plugins(mock_builder())
        .build(tauri::generate_context!())
        .unwrap()
}

fn window(app: &App<MockRuntime>, label: &str) -> WebviewWindow<MockRuntime> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::default())
        .build()
        .unwrap()
}

fn ask(window: &WebviewWindow<MockRuntime>, command: &str, body: Value) -> Result<Value, Value> {
    let request = InvokeRequest {
        cmd: command.into(),
        callback: tauri::ipc::CallbackFn(0),
        error: tauri::ipc::CallbackFn(1),
        url: if cfg!(any(windows, target_os = "android")) {
            "http://tauri.localhost"
        } else {
            "tauri://localhost"
        }
        .parse()
        .unwrap(),
        body: body.into(),
        headers: Default::default(),
        invoke_key: INVOKE_KEY.into(),
    };
    get_ipc_response(window, request).map(|answer| answer.deserialize().unwrap())
}

#[test]
fn a_window_that_opens_again_finds_the_same_session() {
    let app = app();
    let first = window(&app, "main");
    let status = ask(&first, "plugin:playback|snapshot", json!({})).unwrap();
    assert_eq!(status["simulated"], true);
    let session = status["snapshot"]["sessionId"].clone();
    let track = json!({"source": "navidrome", "id": "a", "title": "Bajamar", "artist": "Lúa Norte", "durationMs": 180_000});
    let envelope = json!({
        "version": 1, "sessionId": session, "commandId": "c1", "origin": "ui", "atMs": 0,
        "type": "replaceQueue", "tracks": [track], "startIndex": 0, "play": true,
    });
    let ack = ask(
        &first,
        "plugin:playback|command",
        json!({"envelope": envelope}),
    )
    .unwrap();
    assert_eq!(ack["result"], "applied");
    first.destroy().unwrap();

    // Tauri's test runtime never frees the name of a window it destroyed, so this one has another, with the same
    // permission.
    app.add_capability(
        r#"{"identifier": "again", "windows": ["again"], "permissions": ["playback:default"]}"#,
    )
    .unwrap();
    let second = window(&app, "again");
    let status = ask(&second, "plugin:playback|snapshot", json!({})).unwrap();
    assert_eq!(status["snapshot"]["sessionId"], session);
    assert_eq!(
        status["snapshot"]["entries"][0]["track"]["title"],
        "Bajamar"
    );
    assert_eq!(status["snapshot"]["playback"], "playing");
}

#[test]
fn the_interface_gets_no_other_permission() {
    let app = app();
    let main = window(&app, "main");
    for command in [
        "plugin:window|close",
        "plugin:path|resolve_directory",
        "plugin:app|version",
    ] {
        assert!(ask(&main, command, json!({})).is_err(), "{command}");
    }
    // Another window has none at all.
    let other = window(&app, "other");
    assert!(ask(&other, "plugin:playback|snapshot", json!({})).is_err());
}
