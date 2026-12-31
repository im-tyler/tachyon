# Tachyon (`tach`)

A lightweight, zero-dependency Rust build orchestrator that routes each build phase to the fastest tool for the job — unifying **[Blaze](https://github.com/indexable-inc/blaze)**, **[mbx](https://github.com/jdx/mr-boxington)**, **[Forge](https://github.com/0xtlt/forge)**, **[Wild](https://github.com/wild-linker/wild)** / **[mold](https://github.com/rui314/mold)**, and stock **Cargo/LLVM** behind one simple CLI (`tach`).

> **Note:** Tachyon is **not** a new compiler. It is a thin, fast (~2 ms startup) Rust CLI wrapper over existing open-source tools (all MIT / Apache-2.0) designed for large Rust codebases, multi-worktree setups, and AI coding agents.

---

## Quick Start

```bash
# 1. Install `tach` into ~/.cargo/bin
cargo install --path .

# 2. Pull the latest Blaze, mbx, Forge (+ Wild & mold on Linux) into .tools/
tach update

# 3. Verify detected tools, linker, toolchains, and disk space
tach doctor

# 4. Use `tach` in any Rust workspace
tach check              # Sub-second checks via Blaze (auto-caches fallback -> mbx until Blaze updates)
tach build              # Debug build via mbx (13x worktree cache + line-tables-only by default)
tach test               # Debug tests via mbx (or Forge with `--release`)
tach release            # 2x faster optimized build via Forge (zero LLVM)
tach ship               # Verified shipping release via stock cargo + LLVM
tach bench <subcmd>     # Time any subcommand
```

### Command Routing

| Command | Backend | Why |
|---|---|---|
| `tach check` | **Blaze** → auto-fallback to **mbx** | Sub-second incremental checks; caches unsupported repos per Blaze version so fallback is instant |
| `tach build` | **mbx** (`line-tables-only` debug by default) | 100% real `rustc`, 13× second-worktree speed, ~42% smaller artifacts (`--full-debug` for full DWARF) |
| `tach test` | **mbx** (debug) / **Forge** (`--release`) | Fast shared worktree tests; release tests without LLVM wait |
| `tach release` | **Forge** (auto-selects compatible Rust toolchain) | 2× faster cold releases, 42% smaller binary (`--llvm` to override) |
| `tach ship` | **stock `cargo build --release` (LLVM)** | Final verified production binaries with zero alternative-backend risk |

### Cross-Platform Fast Linkers

- **macOS (Apple Silicon):** Uses Apple's fast native `ld-prime` (~0.7 s on a 387k-line crate).
- **Linux (`x86_64` / `aarch64`):** `tach update` pulls both **`wild`** and **`mold`**. `tach` automatically injects `-C link-arg=-fuse-ld=wild` (preferred — purpose-built for Rust), falling back to **`mold`** (battle-tested on complex C/C++ deps), then **`lld`**, without overriding custom `RUSTFLAGS`. Override anytime with `TACH_LINKER=wild|mold|lld|default`.

---

## Real-World Benchmarks (387k-Line Single Crate, Apple M4)

Measured Dec 2026 on an Apple M4 (10 cores, 24 GB) against a 387k-line Rust database engine (`nucleus`, `--lib --bin nucleus`, 316 dependencies including `tokio`, `sqlparser`, `pgwire`, `aws-lc-sys`, `zstd`, `mimalloc`). All scratch targets and caches were wiped between runs.

| Scenario | Standard (`cargo`) | Tachyon (`tach`) | Result |
|---|---:|---:|---|
| **1-fn edit `check`** (core-only, ~350k LOC) | 2.2 s | **0.67 s** *(Blaze)* | **3.3× faster** |
| **Fresh worktree debug build** (identical code) | 110.6 s | **8.50 s** *(mbx)* | **13.0× faster** (`316/318` hits, ~3 GB physical via APFS CoW) |
| **Fresh worktree debug build** (with 1-fn edit) | 110.6 s | **87.50 s** *(mbx)* | Skips all 316 deps (`aws-lc-sys`, `zstd`, `mimalloc`, etc.) |
| **Cold release build** (`--release`) | 240.17 s (`52 MB` bin) | **120.53 s** (`30 MB` bin, *Forge*) | **2.0× faster**, 2.5× less CPU, 42% smaller binary |
| **Release unit tests** (`--lib --release`) | — | **88.96 s** build + 97.16 s run *(Forge)* | **5,302 / 5,302 passed** (0 failed, 8 ignored) |
| **Fresh worktree release build** (identical code) | 240.17 s | **46.94 s** *(Forge)* | **5.1× faster** (`346/346` C/C++ objects + 266 Rust units reused) |
| **1-fn edit release rebuild** | ~150 s | **21.13 s** *(Forge)* | **~7× faster** |

### Lightweight Crate Check (`neutron`, 33k LOC async framework)

| Scenario | Standard (`cargo`) | Tachyon (`tach`) | Result |
|---|---:|---:|---|
| Fresh worktree debug build (identical) | 7.66 s | **1.13 s** *(mbx)* | **6.8× faster** |
| Fresh worktree debug build (1-fn edit) | 7.66 s | **1.29 s** *(mbx)* | **5.9× faster** |
| Warm 1-fn edit `check` (bare async + proc-macros) | — | **0.16 s** *(Blaze)* | **160 ms** |

---

## Landscape Survey (Dec 2026)

LOC counts exclude blank lines, comments, and separate test/benchmark directories (measured directly from upstream repos):

| Project | Repo | Lang | License | Code LOC | Role |
|---|---|---|---|---:|---|
| **Blaze** | [indexable-inc/blaze](https://github.com/indexable-inc/blaze) | Zig | MIT / Apache-2.0 | 426k | Clean-slate compiler, per-item cache, lazy JIT (`0.67 s` checks on 350k LOC) |
| **Forge** | [0xtlt/forge](https://github.com/0xtlt/forge) | Rust | MIT / Apache-2.0 | 424k | Non-LLVM `rustc` backend + shared CoW crate/C store (`2×` faster releases) |
| **mr-boxington (`mbx`)** | [jdx/mr-boxington](https://github.com/jdx/mr-boxington) | Rust | MIT | 129k | Shared worktree + C-lib cache with disk budget (`13×` fresh worktrees) |
| **Wild** | [wild-linker/wild](https://github.com/wild-linker/wild) | Rust | MIT / Apache-2.0 | 100k | Fast Rust-native Linux linker (incremental linking in progress) |
| **mold** | [rui314/mold](https://github.com/rui314/mold) | C++ | MIT | — | Battle-tested high-speed linker (Linux / macOS / Windows) |
| **rustd** | [DioxusLabs/rustd](https://github.com/DioxusLabs/rustd) | Rust | MIT / Apache-2.0 | 71k | Prototype daemon on `rust-analyzer` (skips borrowck; no prebuilt binary) |
| **Flint** | [Ataraxy-Labs/flint](https://github.com/Ataraxy-Labs/flint) | Rust | MIT | 122k | Forge-derived backend + store |
| **Whizzler** | [WhizzleWhizzle/whizzler](https://github.com/WhizzleWhizzle/whizzler) | Rust | Apache-2.0 | 666k | Non-LLVM backend + daemon + store |
| **lust-lang** | [t3dotgg/lust-lang](https://github.com/t3dotgg/lust-lang) | Rust | MIT | 267k | Incremental compiler for a Rust subset (no `async`/`unsafe`) |

---

## Honest Trade-Offs

- **Blaze compatibility:** Release `v0.20261222.2` blocks on `aws-lc-sys`'s `--include=` C flag (already fixed upstream on Blaze `main` in PR `#5766`, awaiting the next release tarball). `tach check` automatically caches that failure per workspace and routes straight to `mbx` until `tach update` pulls a newer Blaze.
- **Forge vs LLVM runtime speed:** Forge passed 5,302/5,302 unit tests in release mode, but `tach ship` intentionally stays on stock LLVM for final production releases and runtime microbenchmarks.
- **Single-crate monoliths:** No external cache eliminates recompiling a single 387k-line crate on edits — splitting leaf subsystems into smaller workspace crates (< 25–40k LOC) multiplies every tool in this stack.

---

## Environment Overrides

- `TACH_BLAZE`, `TACH_MBX`, `TACH_FORGE` — explicit binary paths
- `TACH_LINKER=wild|mold|lld|default` — override automatic linker selection
- `TACH_NO_FALLBACK=1` — disable automatic Blaze → `mbx` fallback on `tach check`
- `CARGO_PROFILE_DEV_DEBUG` — overrides `tach build`'s default `line-tables-only`

## License

Dual-licensed under **MIT** or **Apache-2.0** (matching the Rust ecosystem and upstream tools it orchestrates).
