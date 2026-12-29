//! Development only, never shipped: the engine without a window, approving every phone.
//! `headless DIR [SECONDS] [settings as JSON]` prints the pairing address, then one snapshot line a second.
use std::time::Duration;

fn main() {
    // It approves everyone, so it must never be reachable from the network.
    // SAFETY: no other thread runs yet.
    unsafe { std::env::set_var("REPLAY_LOCAL_ONLY", "1") };
    tokio::runtime::Runtime::new().unwrap().block_on(run());
}

async fn run() {
    let a: Vec<String> = std::env::args().collect();
    let secs: u64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(30);
    tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_writer(std::io::stderr).init();
    let mut settings: serde_json::Value = a.get(3).map_or(serde_json::json!({}), |s| serde_json::from_str(s).unwrap());
    settings["require_approval"] = false.into();
    std::fs::create_dir_all(&a[1]).unwrap();
    let file = std::path::Path::new(&a[1]).join("settings.json");
    if let Ok(old) = std::fs::read_to_string(&file) {
        let mut old: serde_json::Value = serde_json::from_str(&old).unwrap();
        old.as_object_mut().unwrap().append(settings.as_object_mut().unwrap());
        settings = old;
    }
    std::fs::write(file, settings.to_string()).unwrap();
    let e = replay_core::Engine::start(std::path::Path::new(&a[1]), || {}).await.unwrap();
    println!("URL {}", e.pairing_url().expect("a network").0);
    // Each line on stdin is a settings patch, {"command": {...}}, or {"do": "new_code" | "disconnect" | "devices"}.
    let ctl = e.clone();
    std::thread::spawn(move || {
        for l in std::io::stdin().lines().map_while(Result::ok) {
            let mut v: serde_json::Value = serde_json::from_str(&l).unwrap();
            match v["do"].as_str() {
                Some("disconnect") => ctl.disconnect(),
                Some("new_code") => ctl.new_code(),
                Some("devices") => println!("DEVICES {}", ctl.devices()),
                _ if v["command"].is_object() => ctl.command(v["command"].take()),
                _ => ctl.update_settings(v).map(|_| ()).unwrap(),
            }
            println!("URL {}", ctl.pairing_url().expect("a network").0);
        }
    });
    for _ in 0..secs {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = e.preview();
        let mut s = e.snapshot();
        let o = s.as_object_mut().unwrap();
        for k in ["url", "adapters", "fingerprint"] {
            o.remove(k);
        }
        println!("{s}");
    }
    e.shutdown();
}
