//! A single local Docker Desktop snapshot. Only an explicit inspection runs these tools.
use crate::{feed::now, windows_dir};
use std::{
    io::Read,
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub struct Container {
    pub name: String,
    pub mib: f64,
    pub cpu: String,
}
pub struct Inspection {
    pub time: u64,
    pub containers: Option<Vec<Container>>,
    pub available: Option<u64>,
    pub inactive: Option<u64>,
    pub swap: Option<u64>,
    pub host_free: Option<usize>,
}
fn output(path: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut child = Command::new(path)
        .args(args)
        .creation_flags(0x08000000)
        .env_remove("DOCKER_CONTEXT")
        .env_remove("DOCKER_HOST")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let pipe = child.stdout.take()?;
    let read = thread::spawn(move || {
        let mut buf = Vec::new();
        pipe.take(262145).read_to_end(&mut buf).ok()?;
        (buf.len() <= 262144).then_some(buf)
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    read.join().ok()?
                } else {
                    None
                };
            }
            Ok(None) if start.elapsed() < Duration::from_secs(8) => {
                thread::sleep(Duration::from_millis(50))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}
fn parse_row(line: &str) -> Option<Container> {
    let mut fields = line.split('|');
    let name = fields.next()?.trim();
    let size = fields.next()?.split('/').next()?.trim();
    let cpu = fields.next()?.trim();
    let split = size.find(|c: char| c.is_ascii_alphabetic())?;
    let value = size[..split].trim().parse::<f64>().ok()?;
    let factor = match &size[split..] {
        "B" => 1. / 1048576.,
        "KiB" => 1. / 1024.,
        "MiB" => 1.,
        "GiB" => 1024.,
        "TiB" => 1048576.,
        _ => return None,
    };
    if !value.is_finite() || value < 0. || name.is_empty() {
        return None;
    }
    Some(Container {
        name: name.to_string(),
        mib: value * factor,
        cpu: cpu.to_string(),
    })
}
fn field(data: &str, key: &str) -> Option<u64> {
    data.lines()
        .find_map(|line| line.strip_prefix(key))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}
fn meminfo() -> Option<String> {
    let wsl = windows_dir().join("System32/wsl.exe");
    let list = output(&wsl, &["--list", "--running", "--quiet"])?;
    let names = String::from_utf8_lossy(&list).replace('\0', "");
    if !names.lines().any(|s| s.trim() == "docker-desktop") {
        return None;
    }
    let data = output(
        &wsl,
        &[
            "--distribution",
            "docker-desktop",
            "--exec",
            "cat",
            "/proc/meminfo",
        ],
    )?;
    String::from_utf8(data).ok()
}
pub fn inspect() -> Inspection {
    let info = meminfo().unwrap_or_default();
    let docker = Path::new(r"C:\Program Files\Docker\Docker\resources\bin\docker.exe");
    let containers = output(
        docker,
        &[
            "--host",
            "npipe:////./pipe/dockerDesktopLinuxEngine",
            "stats",
            "--no-stream",
            "--format",
            "{{.Name}}|{{.MemUsage}}|{{.CPUPerc}}",
        ],
    )
    .and_then(|bytes| {
        let text = String::from_utf8(bytes).ok()?;
        let mut rows: Vec<_> = text.lines().filter_map(parse_row).collect();
        if !text.trim().is_empty() && rows.is_empty() {
            return None;
        }
        rows.sort_by(|a, b| b.mib.total_cmp(&a.mib));
        Some(rows)
    });
    Inspection {
        time: now(),
        containers,
        available: field(&info, "MemAvailable:").map(|n| n / 1024),
        inactive: field(&info, "Inactive(file):").map(|n| n / 1024),
        swap: field(&info, "SwapTotal:")
            .zip(field(&info, "SwapFree:"))
            .map(|(a, b)| a.saturating_sub(b) / 1024),
        host_free: saqr::health::Memory::read().map(|m| m.available_mib),
    }
}
#[test]
fn units_and_cache() {
    assert_eq!(parse_row("server|1.25GiB / 2GiB|8%").unwrap().mib, 1280.);
    assert_eq!(parse_row("runner|512KiB / 1GiB|0%").unwrap().mib, 0.5);
    assert!(parse_row("unknown|--|--").is_none());
    assert_eq!(
        field(
            "Inactive: 999 kB\nInactive(file): 2048 kB",
            "Inactive(file):"
        ),
        Some(2048)
    );
}
