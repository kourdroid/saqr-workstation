//! Disposable background CPU load for the SAQR frame-pacing benchmark.
//! Usage: load.exe <threads> <seconds>. Prints its worker thread IDs, spins until the deadline,
//! then prints "units N" (one unit = one 65536-iteration chunk finished by a worker).
use std::{
    env,
    io::Write,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

const CHUNK: u64 = 65536;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() != 2 {
        eprintln!("usage: load.exe <threads> <seconds>");
        std::process::exit(2);
    }
    let n: usize = match args[0].parse() {
        Ok(v) if (1..=256).contains(&v) => v,
        _ => {
            eprintln!("threads must be an integer in 1..=256");
            std::process::exit(2);
        }
    };
    let secs: u64 = match args[1].parse() {
        Ok(v) if (1..=3600).contains(&v) => v,
        _ => {
            eprintln!("seconds must be an integer in 1..=3600");
            std::process::exit(2);
        }
    };
    let deadline = Instant::now() + Duration::from_secs(secs);
    let (tx, rx) = mpsc::channel();
    let jobs: Vec<_> = (0..n)
        .map(|i| {
            let tx = tx.clone();
            thread::spawn(move || {
                tx.send(unsafe { GetCurrentThreadId() }).unwrap();
                let seed = 0x9E37_79B9_7F4A_7C15u64.wrapping_mul(i as u64 + 1);
                let mut x = seed | 1;
                let mut units = 0u64;
                while Instant::now() < deadline {
                    for _ in 0..CHUNK {
                        x = std::hint::black_box(
                            x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407),
                        );
                    }
                    units += 1;
                }
                std::hint::black_box(x);
                units
            })
        })
        .collect();
    drop(tx);
    let ids: Vec<_> = rx.iter().take(n).map(|v| v.to_string()).collect();
    println!("{}", ids.join(" "));
    let _ = std::io::stdout().flush();
    let units: u64 = jobs.into_iter().map(|j| j.join().unwrap()).sum();
    println!("units {units}");
}
