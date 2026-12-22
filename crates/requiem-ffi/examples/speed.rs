//! How long Core takes with the shared examples, called from Rust. `tools/lab/core_speed/run.sh` runs it beside the
//! same examples in WebAssembly and through JNI (#92).
//!
//!     cargo run --release -p requiem-ffi --example speed -- tests/contracts/playback 300

use std::time::Instant;

use serde_json::Value;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("the folder of the examples");
    let rounds: usize = args.next().map_or(300, |n| n.parse().expect("rounds"));
    let mut examples = Vec::new();
    for file in std::fs::read_dir(dir).expect("examples") {
        let path = file.expect("file").path();
        if path.extension().is_some_and(|e| e == "json") {
            let doc: Value =
                serde_json::from_str(&std::fs::read_to_string(path).expect("text")).expect("json");
            // None: the example saves the session and opens it again here.
            let steps: Vec<Option<String>> = doc["steps"]
                .as_array()
                .expect("steps")
                .iter()
                .map(|step| (step["restart"] != true).then(|| step["input"].to_string()))
                .collect();
            examples.push((doc["config"].to_string(), steps));
        }
    }
    let inputs: usize = examples.iter().map(|(_, steps)| steps.len()).sum();
    let round = || {
        for (config, steps) in &examples {
            let mut session = requiem_ffi::create(config).expect("create");
            for step in steps {
                if let Some(input) = step {
                    std::hint::black_box(requiem_ffi::handle(session, input).expect("handle"));
                } else {
                    let saved = requiem_ffi::save(session).expect("save");
                    requiem_ffi::release(session);
                    session = requiem_ffi::restore(&saved).expect("restore");
                }
            }
            requiem_ffi::release(session);
        }
    };
    (0..rounds / 10).for_each(|_| round());
    let mut times: Vec<f64> = (0..rounds)
        .map(|_| {
            let start = Instant::now();
            round();
            start.elapsed().as_secs_f64() * 1e6 / inputs as f64
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!(
        "{} examples, {inputs} steps: {:.1} us per step (median), {:.1} (95 %)",
        examples.len(),
        times[rounds / 2],
        times[rounds * 95 / 100]
    );
}
