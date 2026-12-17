//! Standalone, explicitly requested measurement. No permanent service or elevation.
#[path = "lab/frames.rs"]
mod frames;
#[path = "lab/gpu.rs"]
mod gpu;
#[path = "lab/memory.rs"]
mod memory;
#[path = "lab/moments.rs"]
mod moments;
#[path = "lab/record.rs"]
mod record;
#[path = "lab/timeline.rs"]
mod timeline;
use saqr::health::{Memory, Meter};
use std::{
    env,
    fs::{self, File},
    io::{BufReader, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::{Win32::UI::WindowsAndMessaging::*, w};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const HIDDEN: u32 = 0x08000000;
fn analyze(path: &Path, pid: u32) -> Result<frames::Report> {
    let f = File::open(path)?;
    if f.metadata()?.len() > 256 * 1024 * 1024 {
        return Err("trace exceeds 256 MiB".into());
    }
    Ok(frames::read(BufReader::new(f), pid)?)
}
fn foreground() -> u32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
    }
    pid
}
fn controller() -> (&'static str, Option<u32>) {
    let mut text = [0u16; 512];
    let len = unsafe {
        GetWindowTextW(
            FindWindowW(w!("SAQR"), std::ptr::null()),
            text.as_mut_ptr(),
            512,
        )
    };
    let text = String::from_utf16_lossy(&text[..len.max(0) as usize]);
    let state = match text.split(" | ").nth(1) {
        Some("Game - regulating") => "regulating",
        Some("Game - observing") => "observing",
        Some("Paused") => "paused",
        Some("Work - observing") => "work-observing",
        Some("Work - regulating") => "work-regulating",
        Some("Ready") => "ready",
        Some("Restoring") => "restoring",
        _ => "unknown",
    };
    (
        state,
        text.split("lowered=")
            .nth(1)
            .and_then(|s| s.split_whitespace().next()?.parse().ok()),
    )
}
struct Target {
    handle: std::os::windows::io::OwnedHandle,
    old: Option<(Instant, u64)>,
    cores: f64,
}
impl Target {
    fn open(pid: u32) -> Option<Self> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::System::Threading::*;
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        if handle.is_null() {
            return None;
        }
        let handle = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle) };
        let cores = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
        (cores > 0).then_some(Self {
            handle,
            old: None,
            cores: cores as f64,
        })
    }
    fn sample(&mut self) -> Option<f64> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{
            Foundation::WAIT_TIMEOUT, System::Threading::WaitForSingleObject,
        };
        if unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } != WAIT_TIMEOUT {
            return None;
        }
        let ticks = saqr::health::process_ticks(&self.handle)?;
        let now = Instant::now();
        let (last, prev) = self.old.replace((now, ticks))?;
        let elapsed = now.duration_since(last).as_secs_f64();
        let delta = ticks.checked_sub(prev)?;
        (elapsed > 0.).then(|| delta as f64 / 100000. / elapsed / self.cores)
    }
}
fn capture(dir: &Path, pid: Option<u32>, secs: u64) -> Result<()> {
    if !(2..=300).contains(&secs) || pid == Some(0) {
        return Err("use 2 to 300 seconds and a nonzero PID".into());
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let out = dir
        .join("captures")
        .join(format!("{stamp}-{}", std::process::id()));
    fs::create_dir_all(out.parent().unwrap())?;
    fs::create_dir(&out)?;
    println!("{}", out.display());
    let mut report = File::create_new(out.join("summary.txt"))?;
    writeln!(
        report,
        "SAQR Lab {} | {secs}s requested | target {pid:?}",
        env!("CARGO_PKG_VERSION")
    )?;
    let mut file = File::create_new(out.join("sensors.csv"))?;
    writeln!(
        file,
        "elapsed_ms,target_focused,mode,lowered,cpu_pct,target_cpu_pct,available_mib,commit_pct,gpu_pct,gpu_c,vram_mib,gpu_w,sw_thermal,hw_thermal"
    )?;
    let trace = out.join("frames.csv");
    let mut helper = None;
    let mut target = pid.and_then(Target::open);
    let gpu = gpu::Gpu::open();
    if let Some(id) = pid {
        let tool = dir.join("tools/PresentMon-2.6.1-x64.exe");
        let errors = File::create_new(out.join("presentmon.log"))?;
        match Command::new(tool)
            .creation_flags(HIDDEN)
            .args([
                "--process_id",
                &id.to_string(),
                "--session_name",
                &format!("SAQR_{stamp}"),
                "--timed",
                &secs.to_string(),
                "--terminate_after_timed",
                "--no_track_input",
                "--no_console_stats",
                "--v1_metrics",
                "--output_file",
            ])
            .arg(&trace)
            .stderr(errors)
            .stdout(Stdio::null())
            .spawn()
        {
            Ok(child) => helper = Some(child),
            Err(e) => writeln!(report, "FPS unavailable, PresentMon launch failed ({e})")?,
        }
    }
    let mut cpu = Meter::default();
    cpu.update();
    let start = Instant::now();
    let mut samples = 0;
    let mut heat = gpu::Thermal::default();
    let mut gpu_samples = 0;
    let mut complete_gpu = 0;
    let mut peak_lag = 0;
    let mut off_focus = 0;
    let mut modes = std::collections::BTreeSet::new();
    for second in 0..secs {
        sleep(Duration::from_secs(second).saturating_sub(start.elapsed()));
        let elapsed = start.elapsed();
        if elapsed.as_secs() >= secs {
            break;
        }
        peak_lag = peak_lag.max(elapsed.as_millis().saturating_sub(second as u128 * 1000));
        let share = target
            .as_mut()
            .and_then(Target::sample)
            .map(|v| format!("{v:.2}"))
            .unwrap_or_default();
        let focused = pid.map(|v| v == foreground());
        if focused == Some(false) {
            off_focus += 1;
        }
        let (mode, lowered) = controller();
        modes.insert(mode);
        if second != 0 {
            cpu.update();
        }
        let load = cpu.cpu().map(|v| format!("{v:.2}")).unwrap_or_default();
        let memory = Memory::read()
            .map(|m| format!("{},{:.2}", m.available_mib, m.percent()))
            .unwrap_or_else(|| ",".into());
        let video = gpu.as_ref().and_then(gpu::Gpu::sample);
        heat.observe(video.as_deref());
        complete_gpu += usize::from(
            video
                .as_ref()
                .is_some_and(|v| v.split(',').all(|s| !s.is_empty())),
        );
        gpu_samples += usize::from(video.is_some());
        writeln!(
            file,
            "{},{},{mode},{},{load},{share},{memory},{}",
            elapsed.as_millis(),
            focused.map(|v| v.to_string()).unwrap_or_default(),
            lowered.map(|v| v.to_string()).unwrap_or_default(),
            video.as_deref().unwrap_or(",,,,,")
        )?;
        samples += 1;
    }
    sleep(Duration::from_secs(secs).saturating_sub(start.elapsed()));
    writeln!(
        report,
        "{samples} system samples | peak timer delay {peak_lag} ms | {gpu_samples} GPU samples ({complete_gpu} complete) | {off_focus} outside target focus | modes {modes:?}"
    )?;
    writeln!(report, "GPU check | {}", heat.summary())?;
    if off_focus > 0 {
        writeln!(
            report,
            "Focus changed. Exclude this run from matched game comparisons."
        )?;
    }
    if let (Some(mut child), Some(id)) = (helper, pid) {
        loop {
            if let Some(status) = child.try_wait()? {
                if status.success() {
                    match analyze(&trace, id) {
                        Ok(r) => {
                            writeln!(report, "{r}")?;
                            if let Ok(notes) = timeline::run(
                                BufReader::new(File::open(&trace)?),
                                id,
                                &out,
                                None,
                                |_, _| true,
                            ) {
                                writeln!(report, "{notes}")?;
                            }
                        }
                        Err(e) => writeln!(report, "FPS unavailable ({e})")?,
                    }
                } else {
                    writeln!(
                        report,
                        "FPS unavailable, PresentMon {status}. See presentmon.log."
                    )?;
                }
                break;
            }
            if start.elapsed() > Duration::from_secs(secs + 10) {
                writeln!(
                    report,
                    "FPS unavailable, PresentMon exceeded its timed window."
                )?;
                break;
            }
            sleep(Duration::from_millis(100));
        }
    }
    print!("{}", fs::read_to_string(out.join("summary.txt"))?);
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let exe = env::current_exe()?;
    let dir = exe.parent().ok_or("missing application directory")?;
    match args.as_slice() {
        [cmd, id] if cmd == "game" => record::game(dir, id.parse()?)?,
        [cmd, path, id, out] if cmd == "timeline" => {
            let out = Path::new(out);
            fs::create_dir(out)?;
            let summary = timeline::run(
                BufReader::new(File::open(path)?),
                id.parse()?,
                out,
                None,
                |_, _| true,
            )?;
            println!("{summary}");
            fs::write(out.join("summary.txt"), summary)?;
        }
        [cmd, path, id] if cmd == "analyze" => {
            println!("{}", analyze(Path::new(path), id.parse()?)?)
        }
        [cmd, id, secs] if cmd == "capture" => capture(dir, Some(id.parse()?), secs.parse()?)?,
        [cmd, secs] if cmd == "memory" => memory::run(dir, secs.parse()?)?,
        [cmd, secs] if cmd == "sensors" => capture(dir, None, secs.parse()?)?,
        _ => {
            return Err(
                "use saqr-lab memory SECONDS | sensors SECONDS | capture PID SECONDS | game PID | timeline CSV PID NEW_DIRECTORY | analyze CSV PID".into(),
            );
        }
    }
    Ok(())
}
