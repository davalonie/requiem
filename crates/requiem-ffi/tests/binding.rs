//! The binding a service uses, against the shared examples (tests/contracts): the same bytes in and out as Core.

use std::path::PathBuf;

use serde_json::Value;

fn contracts(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/contracts")
        .join(name)
}

fn read(path: PathBuf) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn parsed(text: String) -> Value {
    serde_json::from_str(&text).unwrap()
}

#[test]
fn every_shared_example_gives_the_same_answers() {
    let mut examples = 0;
    for file in std::fs::read_dir(contracts("playback")).unwrap() {
        let path = file.unwrap().path();
        let name = path.display().to_string();
        let doc = read(path);
        let mut session = requiem_ffi::create(&doc["config"].to_string()).unwrap();
        for (i, step) in doc["steps"].as_array().unwrap().iter().enumerate() {
            if step["restart"] == true {
                let saved = requiem_ffi::save(session).unwrap();
                requiem_ffi::release(session);
                session = requiem_ffi::restore(&saved).unwrap();
                let snapshot = parsed(requiem_ffi::snapshot(session).unwrap());
                assert_eq!(snapshot, step["expectSnapshot"], "{name} step {i}");
                continue;
            }
            let out = requiem_ffi::handle(session, &step["input"].to_string()).unwrap();
            assert_eq!(parsed(out), step["expect"], "{name} step {i}");
        }
        let snapshot = parsed(requiem_ffi::snapshot(session).unwrap());
        assert_eq!(snapshot, doc["finalSnapshot"], "{name}");
        requiem_ffi::release(session);
        examples += 1;
    }
    assert!(examples >= 13);
}

#[test]
fn every_shared_choice_of_copy_is_the_same() {
    for case in read(contracts("offline/choices.json")).as_array().unwrap() {
        let copies = requiem_ffi::copies();
        let choice = requiem_ffi::choose(copies, &case["request"].to_string(), 0).unwrap();
        assert_eq!(parsed(choice), case["choice"], "{}", case["note"]);
        requiem_ffi::release_copies(copies);
    }
}

#[test]
fn mistakes_are_errors_and_say_nothing_private() {
    let config = r#"{"sessionId":"s1","account":"acct","seed":1}"#;
    let session = requiem_ffi::create(config).unwrap();
    let error = requiem_ffi::handle(session, r#"{"input":"canción secreta"}"#).unwrap_err();
    assert!(!error.to_string().contains("secreta"), "{error}");
    assert!(requiem_ffi::restore("{}").is_err());
    requiem_ffi::release(session);
    requiem_ffi::release(session); // Twice is harmless.
    assert!(matches!(
        requiem_ffi::snapshot(session),
        Err(requiem_ffi::Error::Unknown)
    ));
    // A number is never used again for another session.
    assert!(requiem_ffi::create(config).unwrap() > session);
}

#[test]
fn a_long_queue_travels_only_when_it_changes() {
    let session = requiem_ffi::create(
        r#"{"sessionId":"s1","account":"acct","seed":1,"rules":{"skipWindowMs":0}}"#,
    )
    .unwrap();
    let command = |id: &str, fields: Value| {
        let mut envelope =
            serde_json::json!({"version": 1, "sessionId": "s1", "commandId": id, "atMs": 0});
        let fields = fields.as_object().unwrap().clone();
        envelope.as_object_mut().unwrap().extend(fields);
        let input = serde_json::json!({"input": "command", "envelope": envelope}).to_string();
        parsed(requiem_ffi::handle(session, &input).unwrap())
    };
    let view = |known| parsed(requiem_ffi::view(session, known).unwrap());
    // Whatever the host knew, the two parts make the snapshot.
    let whole = |view: &Value| {
        let mut state = view["state"].clone();
        state["entries"] = view["entries"].clone();
        state["order"] = view["order"].clone();
        assert_eq!(state, parsed(requiem_ffi::snapshot(session).unwrap()));
    };
    whole(&view(0));
    let track = |id: &str| serde_json::json!({"source": "navidrome", "id": id, "title": id, "artist": "Mar"});
    let tracks = [track("a"), track("b"), track("c")];
    command(
        "c1",
        serde_json::json!({"type": "replaceQueue", "tracks": tracks}),
    );
    let first = view(1);
    whole(&first);
    let known = first["queue"].as_u64().unwrap();
    let again = view(known);
    assert!(again.get("entries").is_none() && again.get("order").is_none());

    command("c2", serde_json::json!({"type": "next"}));
    let next = view(known);
    assert!(next.get("entries").is_none(), "Next moves within the queue");
    assert_ne!(next["state"]["current"], first["state"]["current"]);

    command(
        "c3",
        serde_json::json!({"type": "enqueue", "tracks": [track("d")]}),
    );
    let longer = view(known);
    whole(&longer);
    assert!(longer["queue"].as_u64().unwrap() > known);
    requiem_ffi::release(session);
}
