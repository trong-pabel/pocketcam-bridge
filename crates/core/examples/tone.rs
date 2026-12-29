//! Development only: a very quiet 440 Hz tone on the default output, for the PC audio tests.
//! `tone SECONDS pulse` beeps for half of every second and prints when each beep is handed to Windows.
//! `tone SECONDS delay` beeps too, and measures how long the capture takes to deliver each beep.
//! A fourth argument picks the output by part of its name.
//! `tone SECONDS`. With `tone SECONDS check` it also captures the output and measures what comes back.
use replay_core::audio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let secs = a[1].parse().unwrap();
    let _com = audio::Com::new();
    let id = audio::outputs().unwrap().into_iter().find(|d| a.get(3).map_or(d.default, |n| d.name.contains(n)) && !d.cable).expect("a default output").id;
    let stop = Arc::new(AtomicBool::new(false));
    let heard = Arc::new(Mutex::new(Vec::<f32>::new()));
    let pulse = a.get(2).is_some_and(|m| m == "pulse" || m == "delay");
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    if a.get(2).is_some_and(|m| m == "delay") {
        let (s, id) = (stop.clone(), id.clone());
        std::thread::spawn(move || {
            let _com = audio::Com::new();
            let (mut quiet, mut last, mut calls, mut gap) = (0, std::time::Instant::now(), 0, 0);
            let _ = audio::capture_loopback(&id, &s, |_, _| Ok(()), |x| {
                calls += 1;
                gap = gap.max(last.elapsed().as_millis());
                last = std::time::Instant::now();
                if x.iter().any(|v| v.abs() > 0.022) {
                    if quiet > 9600 {
                        println!("heard {} (block of {} frames, {calls} calls, longest gap {gap} ms)", now(), x.len() / 2);
                        (calls, gap) = (0, 0);
                    }
                    quiet = 0;
                } else {
                    quiet += x.len();
                }
            });
        });
    }
    let check = a.len() > 2 && !pulse;
    if check {
        let (s, h, id) = (stop.clone(), heard.clone(), id.clone());
        std::thread::spawn(move || {
            let _com = audio::Com::new();
            let _ = audio::capture_loopback(&id, &s, |_, _| Ok(()), |x| h.lock().unwrap().extend(x.iter().step_by(2)));
        });
    }
    let s = stop.clone();
    let t = std::thread::spawn(move || {
        let _com = audio::Com::new();
        let mut n = 0u64;
        audio::play(&id, &s, |out| {
            // A beep starts at the head of a block, so the printed time is the time of its first sample.
            if pulse && n >= 24000 {
                n = if n > 48000 { 0 } else { n + out.len() as u64 };
                if n == 0 {
                    println!("beep {}", now());
                }
                out.fill(0.0);
                return;
            }
            let loud = if pulse { 0.04 } else { 0.01 };
            for o in out {
                *o = loud * (n as f32 * 440.0 * std::f32::consts::TAU / 48000.0).sin();
                n = if pulse { n + 1 } else { (n + 1) % 48000 };
            }
        })
    });
    std::thread::sleep(Duration::from_secs(secs));
    stop.store(true, Ordering::Relaxed);
    t.join().unwrap().unwrap();
    if check {
        let h = heard.lock().unwrap();
        let h = &h[h.len() / 2..][..48000]; // one second, clear of both ends
        let up = h.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        println!("captured {} samples, peak {:.4}, {:.0} Hz", h.len(), h.iter().fold(0f32, |m, x| m.max(x.abs())), up as f32 * 48000.0 / h.len().max(1) as f32);
    }
}
