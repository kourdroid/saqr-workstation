## What does this change?

<!-- A short description of the problem and the approach. -->

## Why?

<!-- The motivation: bug, measured finding, user need or plan item. -->

## How was it verified?

- [ ] `cargo fmt --check`
- [ ] `cargo clippy --all-targets --locked -- -D warnings`
- [ ] `cargo test --locked`
- [ ] `cargo build --locked --release`
- [ ] Studio built (only if `studio/` changed)

## Notes for review

<!--
- Behaviour changes: document them in docs/MANUAL.md or README.md if they affect users.
- Benchmark claims: include machine, workload, trial count and whether the result is synthetic or a real game.
- Safety: confirm changes remain local, approval-based and reversible. Note any new files SAQR reads or writes.
-->
