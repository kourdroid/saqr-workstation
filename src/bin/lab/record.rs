//! One game, one PID, one clock. Raw frame data stays in the pipe.
use super::{
    BufReader, Command, CommandExt, Duration, File, HIDDEN, Instant, Memory, Meter, Path, Result,
    Stdio, SystemTime, Target, UNIX_EPOCH, Write, controller, foreground, fs, gpu, timeline,
};
use std::{
    io::Read,
    os::windows::io::AsRawHandle,
    sync::{Arc, Mutex, mpsc},
    thread,
};
use windows_sys::Win32::{
    Foundation::WAIT_TIMEOUT,
    System::{
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        Threading::WaitForSingleObject,
    },
};

#[derive(Default)]
struct Focus(Vec<(u64, bool)>);
impl Focus {
    fn set(&mut self, at: u64, on: bool) {
        if self.0.last().is_none_or(|x| x.1 != on) {
            self.0.push((at, on));
        }
    }
    fn includes(&self, at: u64, dt: f32) -> bool {
        let i = self.0.partition_point(|x| x.0 <= at);
        i > 0 && self.0[i - 1].1 && (at - self.0[i - 1].0) as f32 >= dt
    }
}
fn clock() -> Result<timeline::Clock> {
    let (mut ticks, mut hz) = (0, 0);
    if unsafe {
        QueryPerformanceFrequency(&mut hz) == 0 || QueryPerformanceCounter(&mut ticks) == 0
    } || hz <= 0
    {
        return Err("Windows timer unavailable".into());
    }
    Ok(timeline::Clock {
        ticks: ticks as u64,
        hz: hz as u64,
        unix_ms: SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64,
    })
}

pub fn game(dir: &Path, id: u32) -> Result<()> {
    let mut target = Target::open(id).ok_or("Cannot open game counters")?;
    let out = dir
        .join("captures")
        .join(format!("game-{}-{id}", clock()?.unix_ms));
    fs::create_dir_all(out.parent().unwrap())?;
    fs::create_dir(&out)?;
    let mut report = File::create_new(out.join("summary.txt"))?;
    writeln!(
        report,
        "SAQR {} | Game session | PID {id} | Recorder {}",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    )?;
    let mut file = File::create_new(out.join("sensors.csv"))?;
    writeln!(
        file,
        "elapsed_ms,unix_ms,focused,mode,lowered,cpu_pct,game_cpu_pct,available_mib,commit_pct,gpu_pct,gpu_c,vram_mib,gpu_w,sw_thermal,hw_thermal,pages_in_sec,pages_out_sec,disk_read_mib_s,disk_write_mib_s,disk_read_ms,disk_write_ms"
    )?;
    let gpu = gpu::Gpu::open();
    let mut heat = gpu::Thermal::default();
    let tool = dir.join("tools/PresentMon-2.6.1-x64.exe");
    let log = out.join("presentmon.log");
    let name = format!("SAQR_{}_{}", std::process::id(), clock()?.unix_ms);
    let errors = File::create_new(&log)?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = std::io::stdin().read(&mut [0]);
        let _ = tx.send(());
    });
    let counters = saqr::counters::Counters::paging();
    let disks = saqr::counters::Counters::disk();
    let start = Instant::now();
    let base = clock()?;
    let focus = Arc::new(Mutex::new(Focus::default()));
    focus.lock().unwrap().set(0, foreground() == id);
    let mut helper = Command::new(&tool)
        .creation_flags(HIDDEN)
        .args([
            "--process_id",
            &id.to_string(),
            "--session_name",
            &name,
            "--timed",
            "14400",
            "--terminate_after_timed",
            "--terminate_on_proc_exit",
            "--no_track_input",
            "--no_console_stats",
            "--v1_metrics",
            "--qpc_time",
            "--output_stdout",
        ])
        .stdin(Stdio::null())
        .stderr(errors)
        .stdout(Stdio::piped())
        .spawn()
        .ok();
    let reader = helper
        .as_mut()
        .and_then(|child| child.stdout.take())
        .map(|pipe| {
            let (folder, seen) = (out.clone(), focus.clone());
            thread::spawn(move || {
                timeline::run(BufReader::new(pipe), id, &folder, Some(base), |t, dt| {
                    seen.lock().unwrap().includes(t, dt)
                })
                .map_err(|e| e.to_string())
            })
        });
    let mut cpu = Meter::default();
    let mut frames_failed = false;
    let mut next = Duration::ZERO;
    let result = (|| -> Result<()> {
        loop {
            let elapsed = start.elapsed();
            let ms = elapsed.as_millis() as u64;
            if elapsed.as_secs() >= 14400
                || unsafe { WaitForSingleObject(target.handle.as_raw_handle(), 0) } != WAIT_TIMEOUT
            {
                break;
            }
            let on = foreground() == id;
            focus.lock().unwrap().set(ms, on);
            if elapsed >= next {
                if !frames_failed
                    && (helper.is_none() || reader.as_ref().is_some_and(|r| r.is_finished()))
                {
                    frames_failed = true;
                    let reason = if String::from_utf8_lossy(&fs::read(&log).unwrap_or_default())
                        .replace('\0', "")
                        .to_ascii_lowercase()
                        .contains("access denied")
                    {
                        "Windows denied frame tracing for this recording."
                    } else {
                        "The frame recorder stopped. Check presentmon.log."
                    };
                    writeln!(
                        report,
                        "Frame status | {reason} Sensor recording continues."
                    )?;
                }
                cpu.update();
                let fmt = |v: Option<f64>| v.map(|n| format!("{n:.2}")).unwrap_or_default();
                let (mode, lowered) = controller();
                let mem = Memory::read()
                    .map(|m| format!("{},{:.2}", m.available_mib, m.percent()))
                    .unwrap_or_else(|| ",".into());
                let video = if on {
                    gpu.as_ref().and_then(gpu::Gpu::sample)
                } else {
                    None
                };
                if on {
                    heat.observe(video.as_deref());
                }
                let [input, output, _, _] = counters
                    .as_ref()
                    .map(saqr::counters::Counters::collect)
                    .unwrap_or_default();
                let [read, write, read_time, write_time] = disks
                    .as_ref()
                    .map(saqr::counters::Counters::collect)
                    .unwrap_or_default();
                let extra = [
                    input,
                    output,
                    read.map(|v| v / 1048576.),
                    write.map(|v| v / 1048576.),
                    read_time.map(|v| v * 1000.),
                    write_time.map(|v| v * 1000.),
                ]
                .map(fmt)
                .join(",");
                writeln!(
                    file,
                    "{ms},{},{on},{mode},{},{},{},{mem},{},{extra}",
                    base.unix_ms + ms,
                    lowered.map(|x| x.to_string()).unwrap_or_default(),
                    fmt(cpu.cpu()),
                    fmt(target.sample()),
                    video.as_deref().unwrap_or(",,,,,")
                )?;
                next = Duration::from_secs(elapsed.as_secs() + 1);
            }
            match rx.recv_timeout(Duration::from_millis(250)) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                _ => break,
            }
        }
        Ok(())
    })();
    if let Some(mut child) = helper
        && child.try_wait()?.is_none()
    {
        let _ = Command::new(&tool)
            .creation_flags(HIDDEN)
            .args(["--session_name", &name, "--terminate_existing_session"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        for _ in 0..50 {
            if child.try_wait()?.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        if child.try_wait()?.is_none() {
            child.kill()?;
            child.wait()?;
            writeln!(
                report,
                "Frame status | Recording stopped late. Data may be incomplete."
            )?;
        }
    }
    if let Some(reader) = reader {
        match reader.join() {
            Ok(Ok(note)) => write!(report, "{note}")?,
            Ok(Err(e)) if !frames_failed => writeln!(report, "Frame status | {e}")?,
            Err(_) => writeln!(
                report,
                "Frame status | Frame analysis stopped unexpectedly."
            )?,
            _ => {}
        }
    }
    writeln!(report, "GPU check | {}", heat.summary())?;
    result?;
    drop(file);
    super::moments::summarize(&out, base.unix_ms, &mut report)?;
    writeln!(report, "Session complete")?;
    Ok(())
}

#[test]
fn filters_alt_tab_and_the_interval_across_a_resume() {
    let mut f = Focus::default();
    f.set(0, true);
    f.set(500, false);
    f.set(2000, true);
    assert!(f.includes(499, 16.));
    assert!(!f.includes(560, 16.));
    assert!(!f.includes(2010, 1510.));
    assert!(f.includes(2030, 16.));
}
