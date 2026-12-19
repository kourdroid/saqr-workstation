use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use saqr_find::{BuildOptions, Index, ScanMode, SearchOptions, build_index_with};

fn main() {
    let mut args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        print_usage();
        std::process::exit(2);
    }
    let command = args.remove(0).to_string_lossy().into_owned();
    let result = match command.as_str() {
        "build" => cmd_build(&args),
        "query" => cmd_query(&args),
        "bench" => cmd_bench(&args),
        "help" | "--help" | "-h" => {
            print_usage();
            Ok(())
        }
        other => Err(format!("unknown command '{other}'\n\n{}", usage_text())),
    };
    if let Err(message) = result {
        eprintln!("error: {message}");
        std::process::exit(1);
    }
}

fn usage_text() -> &'static str {
    "usage:
  saqr-find build <roots...> --out <idx.bin> [--threads N]
  saqr-find query <idx.bin> \"<terms>\" [--n 20]
  saqr-find bench <idx.bin> --queries <queries.txt> [--runs 50] [--scan auto|seq|par] [--n 20]"
}

fn print_usage() {
    println!("{}", usage_text());
}

fn flag_value(args: &[OsString], i: &mut usize, flag: &str) -> Result<OsString, String> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn parse_usize(text: &str, flag: &str) -> Result<usize, String> {
    text.parse::<usize>()
        .map_err(|_| format!("invalid value for {flag}: {text}"))
}

fn cmd_build(args: &[OsString]) -> Result<(), String> {
    let mut roots = Vec::new();
    let mut out: Option<PathBuf> = None;
    let mut threads = 0usize;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].to_string_lossy();
        match arg.as_ref() {
            "--out" => out = Some(PathBuf::from(flag_value(args, &mut i, "--out")?)),
            "--threads" => {
                let value = flag_value(args, &mut i, "--threads")?;
                threads = parse_usize(&value.to_string_lossy(), "--threads")?;
            }
            _ if arg.starts_with("--out=") => out = Some(PathBuf::from(&arg[6..])),
            _ if arg.starts_with("--threads=") => threads = parse_usize(&arg[10..], "--threads")?,
            _ => roots.push(PathBuf::from(&args[i])),
        }
        i += 1;
    }
    if roots.is_empty() {
        return Err("build needs at least one root".into());
    }
    let Some(out) = out else {
        return Err("build needs --out <idx.bin>".into());
    };
    let started = Instant::now();
    let outcome = build_index_with(&roots, &BuildOptions { threads });
    let stats = outcome.stats;
    let index = outcome.index;
    let ram_mb = index.memory_bytes() as f64 / (1024.0 * 1024.0);
    let bytes_per_entry = index.bytes_per_entry();
    let save_started = Instant::now();
    index
        .save(&out)
        .map_err(|err| format!("cannot save {}: {err}", out.display()))?;
    let save_seconds = save_started.elapsed().as_secs_f64();
    let seconds = started.elapsed().as_secs_f64();
    let file_mb = std::fs::metadata(&out)
        .map(|meta| meta.len() as f64 / (1024.0 * 1024.0))
        .unwrap_or(0.0);
    println!("entries: {}", stats.entries);
    println!("dirs: {}", stats.dirs);
    println!("denied: {}", stats.denied);
    println!("reparse_skipped: {}", stats.reparse_skipped);
    println!("other_errors: {}", stats.other_errors);
    println!("index_seconds: {:.3}", stats.index_seconds);
    println!("save_seconds: {save_seconds:.3}");
    println!("seconds: {seconds:.3}");
    println!("ram_mb: {ram_mb:.2}");
    println!("bytes_per_entry: {bytes_per_entry:.2}");
    println!("file_mb: {file_mb:.2}");
    Ok(())
}

fn cmd_query(args: &[OsString]) -> Result<(), String> {
    let mut positional = Vec::new();
    let mut limit = 20usize;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].to_string_lossy();
        match arg.as_ref() {
            "--n" => {
                let value = flag_value(args, &mut i, "--n")?;
                limit = parse_usize(&value.to_string_lossy(), "--n")?;
            }
            _ if arg.starts_with("--n=") => limit = parse_usize(&arg[4..], "--n")?,
            _ => positional.push(args[i].clone()),
        }
        i += 1;
    }
    if positional.len() < 2 {
        return Err("query needs <idx.bin> and \"<terms>\"".into());
    }
    let path = PathBuf::from(&positional[0]);
    let query = positional[1..]
        .iter()
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    let load_started = Instant::now();
    let index =
        Index::load(&path).map_err(|err| format!("cannot load {}: {err}", path.display()))?;
    let load_us = load_started.elapsed().as_micros();
    let query_started = Instant::now();
    let outcome = index.search(&query, limit);
    let query_us = query_started.elapsed().as_micros();
    for hit in &outcome.results {
        println!("{}", hit.path);
    }
    println!("shown: {}", outcome.results.len());
    println!("total_matches: {}", outcome.total_matches);
    println!("load_us: {load_us}");
    println!("query_us: {query_us}");
    Ok(())
}

struct BenchQuery {
    query: String,
    count: u64,
    p50_us: f64,
    p95_us: f64,
    min_us: f64,
    max_us: f64,
    mean_us: f64,
}

fn percentile(sorted: &[f64], pct: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((pct / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch < ' ' => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out
}

fn cmd_bench(args: &[OsString]) -> Result<(), String> {
    let mut index_path: Option<PathBuf> = None;
    let mut queries_path: Option<PathBuf> = None;
    let mut runs = 50usize;
    let mut limit = 20usize;
    let mut scan = ScanMode::Auto;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].to_string_lossy();
        match arg.as_ref() {
            "--queries" => {
                queries_path = Some(PathBuf::from(flag_value(args, &mut i, "--queries")?))
            }
            "--runs" => {
                let value = flag_value(args, &mut i, "--runs")?;
                runs = parse_usize(&value.to_string_lossy(), "--runs")?;
            }
            "--n" => {
                let value = flag_value(args, &mut i, "--n")?;
                limit = parse_usize(&value.to_string_lossy(), "--n")?;
            }
            "--scan" => {
                let value = flag_value(args, &mut i, "--scan")?;
                scan = parse_scan(&value.to_string_lossy())?;
            }
            _ if arg.starts_with("--queries=") => queries_path = Some(PathBuf::from(&arg[10..])),
            _ if arg.starts_with("--runs=") => runs = parse_usize(&arg[7..], "--runs")?,
            _ if arg.starts_with("--scan=") => scan = parse_scan(&arg[7..])?,
            _ if index_path.is_none() => index_path = Some(PathBuf::from(&args[i])),
            _ => return Err(format!("unexpected bench argument: {arg}")),
        }
        i += 1;
    }
    let Some(index_path) = index_path else {
        return Err("bench needs <idx.bin>".into());
    };
    let Some(queries_path) = queries_path else {
        return Err("bench needs --queries <queries.txt>".into());
    };
    if runs == 0 {
        return Err("--runs must be at least 1".into());
    }
    let text = std::fs::read_to_string(&queries_path)
        .map_err(|err| format!("cannot read {}: {err}", queries_path.display()))?;
    let queries: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect();
    let load_started = Instant::now();
    let index = Index::load(&index_path)
        .map_err(|err| format!("cannot load {}: {err}", index_path.display()))?;
    let load_ms = load_started.elapsed().as_secs_f64() * 1000.0;
    let options = SearchOptions { limit, scan };
    let mut results = Vec::with_capacity(queries.len());
    for query in &queries {
        let warm = index.search_with(query, &options);
        let count = warm.total_matches;
        let mut times = Vec::with_capacity(runs);
        for _ in 0..runs {
            let started = Instant::now();
            let outcome = index.search_with(query, &options);
            let elapsed = started.elapsed().as_secs_f64() * 1_000_000.0;
            std::hint::black_box(&outcome);
            times.push(elapsed);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mean = times.iter().sum::<f64>() / times.len() as f64;
        results.push(BenchQuery {
            query: query.clone(),
            count,
            p50_us: percentile(&times, 50.0),
            p95_us: percentile(&times, 95.0),
            min_us: times[0],
            max_us: times[times.len() - 1],
            mean_us: mean,
        });
    }
    let scan_label = match scan {
        ScanMode::Auto => "auto",
        ScanMode::Sequential => "seq",
        ScanMode::Parallel => "par",
    };
    let mut json = String::new();
    let _ = write!(
        json,
        "{{\"load_ms\":{load_ms:.3},\"runs\":{runs},\"scan\":\"{scan_label}\",\"limit\":{limit},\"queries\":["
    );
    for (i, result) in results.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        let _ = write!(
            json,
            "{{\"query\":\"{}\",\"count\":{},\"p50_us\":{:.2},\"p95_us\":{:.2},\"min_us\":{:.2},\"max_us\":{:.2},\"mean_us\":{:.2}}}",
            json_escape(&result.query),
            result.count,
            result.p50_us,
            result.p95_us,
            result.min_us,
            result.max_us,
            result.mean_us
        );
    }
    json.push_str("]}");
    println!("{json}");
    Ok(())
}

fn parse_scan(value: &str) -> Result<ScanMode, String> {
    match value {
        "auto" => Ok(ScanMode::Auto),
        "seq" | "sequential" => Ok(ScanMode::Sequential),
        "par" | "parallel" => Ok(ScanMode::Parallel),
        other => Err(format!("invalid --scan value: {other}")),
    }
}
