//! Plays one address or file with the player of computers and says what happens, one JSON line per fact (#66):
//!   cargo run -p tauri-plugin-playback --example listen -- [--sound] ADDRESS SECONDS [SEEK_MS]
//! The session is read from REQUIEM_SESSION, so that it is not in the list of processes, and the speed of the
//! network that the server is told, in kbit/s, from REQUIEM_RATE. Without `--sound` it plays
//! at its pace on no device. With SEEK_MS it goes to that second after one of playing.

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::time::{Duration, Instant};
    use tauri_plugin_playback::desktop::{Engine, Event, Media, Output};

    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let sound = args.first().is_some_and(|a| a == "--sound");
    if sound {
        args.remove(0);
    }
    let (Some(url), Some(seconds)) = (args.first(), args.get(1)) else {
        return Err("usage: listen [--sound] ADDRESS SECONDS [SEEK_MS]".into());
    };
    let mut seek: Option<u64> = args.get(2).map(|s| s.parse()).transpose()?;
    let engine = Engine::new(if sound {
        Output::System
    } else {
        Output::Silent
    })?;
    let headers = [
        ("X-Session-Id", "REQUIEM_SESSION"),
        ("X-Requiem-Ritmo", "REQUIEM_RATE"),
    ]
    .into_iter()
    .filter_map(|(name, from)| Some((name.to_owned(), std::env::var(from).ok()?)))
    .collect();
    let start = Instant::now();
    let say = |what: String| {
        println!(
            "{}",
            serde_json::json!({"atMs": start.elapsed().as_millis() as u64, "what": what,
                "positionMs": engine.position_ms(), "bufferedMs": engine.buffered_ms()})
        );
    };
    engine.load(
        &Media {
            url: url.clone(),
            headers,
            start_ms: 0,
        },
        true,
    )?;
    let end = start + Duration::from_secs(seconds.parse()?);
    let mut next = start + Duration::from_secs(1);
    let mut sounding = None;
    while Instant::now() < end {
        if let Some(event) = engine.wait(Duration::from_millis(50)) {
            say(format!("{event:?}"));
            match event {
                Event::Finished { .. } => return Ok(()),
                Event::Positioned { .. } if sounding.is_none() => sounding = Some(Instant::now()),
                _ => {}
            }
        }
        if let Some(to) = seek
            && sounding.is_some_and(|s| s.elapsed() > Duration::from_secs(1))
        {
            say(format!("seek {to}"));
            engine.seek(to)?;
            seek = None;
        }
        if Instant::now() > next {
            say("tick".into());
            next += Duration::from_secs(1);
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {}
