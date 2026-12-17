//! Disposable CPU load for the crash test. Prints its thread IDs, then spins until the deadline.
use std::{io::Write, sync::mpsc, thread, time::{Duration, Instant}};
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}
fn main() {
    let n = thread::available_parallelism().map_or(8, |n| n.get());
    let end = Instant::now() + Duration::from_secs(45);
    let (tx, rx) = mpsc::channel();
    let jobs: Vec<_> = (0..n)
        .map(|_| {
            let tx = tx.clone();
            thread::spawn(move || {
                tx.send(unsafe { GetCurrentThreadId() }).unwrap();
                let mut x = 1u64;
                while Instant::now() < end {
                    for _ in 0..65536 {
                        x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
                    }
                }
            })
        })
        .collect();
    let ids: Vec<_> = rx.iter().take(n).map(|v| v.to_string()).collect();
    println!("{}", ids.join(" "));
    std::io::stdout().flush().unwrap();
    for j in jobs {
        j.join().unwrap();
    }
}
