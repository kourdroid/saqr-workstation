# Contributing to SAQR

Thanks for your interest in contributing. SAQR is a Windows-only Rust project. Contributions of code, documentation, tests, careful bug reports and honest benchmark results are all welcome.

## Ground rules

- **Be honest about evidence.** SAQR's value comes from measured claims and documented failures. If you report a performance change, include the machine, power mode, workload, number of trials and the raw numbers. If something did not help, say so.
- **No telemetry, no network, no LLM.** SAQR makes no outbound connections, includes no analytics or accounts, and every decision is fixed code. Pull requests adding network calls, remote configuration or language models will not be accepted.
- **Reversible by default.** Any change SAQR makes to another process must be recorded before it happens, restored on exit/focus loss, and recoverable after a crash. Never write permanent CPU, registry, power or fan settings.
- **Approval only.** SAQR only slows processes whose exact full path is on an allow list (`workers.txt` / `desktop.txt`). Never slow games, foreground processes or their visible relatives. Do not add heuristics that bypass exact-path approval.
- **Keep personal data out.** No real usernames, machine-specific drive paths, game install paths or personal documents in code, tests, docs or fixture lists. Use neutral placeholders such as `C:\Users\user\...` or `C:\Games\Example\...`.
- **Short, plain UI text.** Screens show numbers and short labels. Studio's wording test (`every_screen_stays_short_and_plain`) enforces this.
- **One formatter.** `src/text.rs` is the single place that formats sizes and names.

## Getting set up

You need:

- Windows 10 or 11 x64.
- A recent stable Rust toolchain (edition 2024; currently tested with Rust 1.100).
- Visual Studio Build Tools with the "Desktop development with C++" workload (MSVC linker).

Before every pull request, run from the repository root:

```powershell
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --locked --release
```

For Studio changes (separate Cargo project, GPUI 0.3):

```powershell
.\studio\build.ps1
```

The end-to-end fault-injection suites live in `tests/e2e` (Python with `psutil`; see [the manual](docs/MANUAL.md#build-and-verification)). Run them against the built release binaries when touching scheduling, recovery or storage cleanup. Exit the installed controller first; the harness targets only its own disposable workers.

## Pull request expectations

- Keep changes focused and explain **why** in the description.
- Add or update tests for behaviour changes, including failure paths (failed saves, crash recovery, denied handles).
- If you change behaviour documented in [docs/MANUAL.md](docs/MANUAL.md) or the [README](README.md), update the docs in the same pull request.
- If you add a benchmark result, state clearly whether it is a synthetic fixture or a real game, and list what was not measured.
- Do not commit build output, `bench/` raw data, `captures/`, runtime CSVs, personal configuration files or generated binaries. The `.gitignore` lists the expected runtime files.

## Reporting bugs

Open an issue using the bug report template and include:

- Windows version and build, CPU (core layout if hybrid), RAM, GPU.
- SAQR version and whether Studio or Lab was running.
- What you expected, what happened, and the steps to reproduce.
- Relevant lines from `Activity` or the local `*.txt` / `*.csv` files next to `saqr.exe` (remove any paths you do not want to share publicly).

For security issues, follow [SECURITY.md](SECURITY.md) instead of opening a public issue.

## Suggesting features

Please describe the problem you want solved, not only a proposed implementation. SAQR deliberately stays small, local and reversible; features that conflict with [the ground rules](#ground-rules) or the [product plan](SAQR-PLAN.md) are unlikely to be accepted.

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).
