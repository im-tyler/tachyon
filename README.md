# Tachyon (`tach`)

A lightweight, zero-dependency build orchestrator that routes each build phase to the fastest tool for the job — primary support for **Rust**, with **experimental** support for **TypeScript** and **C / C++** — and automatic safe fallbacks to standard toolchains.

> **Transparency note:** Tachyon is **not** a new compiler. It is a thin (~2 ms startup) Rust CLI orchestrator over independent open-source compilers and caches (all MIT / Apache-2.0). `tach` never bundles or redistributes their binaries in this repository; `tach update` fetches **pinned** official releases from each upstream project's GitHub Releases, verifies every download against hardcoded **SHA-256 checksums** in [`src/pins.rs`](src/pins.rs) (pass `--latest` to opt into upstream latest, still verified against GitHub's asset digest), and prints which backend ran on every command.

---

## Quick Start

```bash
# 1. Install `tach` into ~/.cargo/bin (pure Rust std, zero dependencies)
cargo install --path .

# 2. Pull pinned, SHA-256-verified prebuilt tools from upstream GitHub Releases (all optional;
#    the first `tach check`/`build` in a project also offers the ones for its language)
tach update              # installs pinned versions verified against src/pins.rs
# or selectively / opt into upstream latest (still SHA-256 verified):
tach update rust         # Blaze, mbx, Forge (+ Wild & mold on Linux)
tach update ts           # ftl-ts (TypeScript checker, experimental)
tach update cpp          # ftlc (C23/C++23 compiler, experimental)
tach update --latest     # pull latest GitHub releases (verified via GitHub asset digests)
tach update --force      # reinstall tools that are already current

# 3. Verify detected tools, outdated versions, linkers, toolchains, and disk space
tach doctor
tach doctor --online     # also look for newer releases of the tools and of tach

# 4. Run the same commands in Rust, TypeScript, or C/C++ repos
tach check               # Sub-second check with automatic cached fallback
tach build               # Fast dev build (worktree-cached)
tach test                # Fast tests
tach release             # Fast optimized build
tach ship                # Verified production build via official toolchain
tach bench <subcmd>      # Time any subcommand
```

---

## Language Routing (Auto-Detected)

`tach` detects the language from explicit source file arguments (`.rs`, `.ts`/`.tsx`, `.c`/`.cpp`) or the nearest `Cargo.toml`, `tsconfig.json`, `CMakeLists.txt`, or `Makefile` (override anytime with `--lang rust|ts|cpp` or `TACH_LANG`).

| Language | Status | `tach check` | `tach build` / `tach test` | `tach release` | `tach ship` (production) |
|---|---|---|---|---|---|
| **Rust** (`Cargo.toml`) | **Stable** | **[Blaze](https://github.com/indexable-inc/blaze)** → **[mbx](https://github.com/jdx/mr-boxington)** *(cached)* | **`mbx`** (`line-tables-only` debug + Linux `wild`/`mold`) | **[Forge](https://github.com/0xtlt/forge)** (2× faster, zero LLVM) | **stock `cargo --release` (LLVM)** |
| **TypeScript** (`tsconfig.json`) | **Experimental** | **[ftl-ts](https://github.com/rysana-os/ftlc/blob/main/ts/readme.md)** `--noEmit` → the project's own `tsgo`/`tsc` → global **[tsgo](https://github.com/microsoft/typescript-go)** → **[bun check](https://github.com/oven-sh/bun)** (1.5+) → global `tsc` *(cached)* | **`tsgo`** → **`tsc`** *(opt-in `--ftl`)* / the `package.json` `test` script, else Vitest, Jest, or `bun test` | **`tsgo`** → **`tsc`** | **`tsgo`** / **`tsc`** (official emit) |
| **C / C++** (`.c`/`.cpp`, `CMakeLists.txt`, `Makefile`) | **Experimental** | **[ftlc](https://github.com/rysana-os/ftlc)** (direct files) → `clang`/`gcc` `-fsyntax-only` | projects: **`mbx exec`** + `clang`/`gcc` / `ctest` or `make test`; direct files: **`ftlc`** → `clang`/`gcc` | projects: **`mbx exec`** + `clang`/`gcc`; direct files: **`ftlc`** → `clang`/`gcc` | **`clang`/`gcc`** (`-O2`+) |

### Why these defaults?
- **Rust (stable):** `Blaze` checks 350k+ LOC in `0.67 s`; `mbx` shares compiled crates across worktrees using real `rustc` (up to `13×` on an identical-code worktree; typically ~25–50% faster on workspaces with local edits or many incremental test targets); `Forge` cuts release builds up to `2×` with bit-exact codegen; `tach ship` keeps stock `cargo`, LLVM and the default linker for final shipping artifacts.

  `Blaze` checks types and borrows for the host; it runs no rustc lints, including the ones rustc denies by default, and ignores rustflags. `tach check` therefore uses `mbx check` when a project denies lints, sets rustflags or another build target, needs a newer rustc, or uses `#![feature]` on stable, and whenever you pass cargo arguments (`--blaze` uses Blaze regardless). Treat it as the fast inner loop and run `tach check --cargo` or `tach test` before merging.

  `tach release` uses Forge's backend only when an installed rustc is one Forge ships a backend for (its `backend/` directory names them). `tach update` automatically installs Forge's newest matching toolchain via `rustup toolchain install <ver> --profile minimal` (without changing your default toolchain; pass `--no-toolchain` or `TACH_NO_RUSTUP=1` to skip). A project's own compiler always wins: when `rust-toolchain.toml`, a directory override, `RUSTUP_TOOLCHAIN`, or a nightly default selects a rustc Forge has no backend for, `tach release` and `tach test --release` build with `mbx`/`cargo` and LLVM instead (Forge itself would swap the compiler). `tach doctor` and `tach release` both say so and why.
- **TypeScript (experimental):** `ftl-ts` is 2–5× faster than `bun check` on `--noEmit` and uses clean exit codes (`2` = real TS errors vs `1`/`70` = unsupported feature), making automatic fallback surgical. Emit stays on official `tsgo`/`tsc` since `ftl-ts` emit is beta. Marked experimental while `ftl-ts` matures and bundler routing is still evolving.
- **C / C++ (experimental):** `ftlc` is ~40× faster on standalone all-source C23/C++23 compiles, but deliberately skips `.a`/`.so` linking and macOS `-framework`. For CMake/Make projects, `mbx exec` + `clang`/`gcc` caches objects across worktrees, while `ftlc` handles fast direct compiles. `tach release`/`ship` refuse a CMake `build/` configured as Debug; for Make projects the Makefile decides the optimization. Marked experimental while `ftlc` matures and CMake/Make project integration is still early.

### Cross-Platform Fast Linkers

- **macOS (Apple Silicon):** Uses Apple's fast native `ld-prime` (~0.7 s on a 387k-line crate).
- **Linux (`x86_64` / `aarch64`):** `tach update rust` pulls both **[Wild](https://github.com/wild-linker/wild)** and **[mold](https://github.com/rui314/mold)**. `tach` automatically injects Wild for host builds (via `-C linker=clang -C link-arg=--ld-path=<wild>` when `clang` is present, or a GCC-compatible `-B<shim-dir>` with `ld -> wild`), falling back to `mold` (`-fuse-ld=mold`), then `lld`, without overriding custom `RUSTFLAGS`. The injection uses `RUSTFLAGS`, which would make Cargo ignore `rustflags` from `.cargo/config.toml`, so projects that set `rustflags` or a `linker` there keep their settings and Cargo's linker. Override anytime via `TACH_LINKER=wild|mold|lld|default`.

---

## Real-World Benchmarks (387k-Line Rust Crate, Apple M4)

Measured Dec 2026 on an Apple M4 (10 cores, 24 GB) against a 387k-line Rust database engine (`nucleus`, `--lib --bin nucleus`, 316 deps including `tokio`, `sqlparser`, `pgwire`, `aws-lc-sys`, `zstd`, `mimalloc`). All scratch targets and caches were wiped between runs.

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

### What to Expect on Real Workspaces

- **Fresh worktrees (`mbx`):** The `13×` headline above is an identical-code worktree where nearly every crate is a cache hit. On workspaces with local edits or many incremental test targets (which `mbx` rebuilds per worktree by design), expect roughly **25–50% faster** builds (e.g., `57.9 s → 30.4 s` and `91.0 s → 61.2 s` on a 450-crate Linux workspace).
- **Type checks (`Blaze`):** Sub-second on pure-Rust crates; workspaces with unsupported native build scripts fall back to `mbx check` automatically and share that skip once per repository across all worktrees.
- **Release builds (`Forge`):** Requires a `rustc` toolchain Forge ships a backend for (`tach doctor` shows which); otherwise `tach` builds with LLVM. On a 2,137-test float-heavy Linux x86_64 release suite, Forge matched LLVM bit-for-bit (`104 s → 83 s`).
- **Mixing `tach` and plain `cargo`:** On Linux, `tach` injects the fast linker via `RUSTFLAGS`, which changes Cargo's unit fingerprints — avoid alternating `cargo` and `tach` on the same target directory, or set `TACH_LINKER=default` (`tach` warns once when it detects this).

---

## Upstream Projects & Credits

Tachyon stands on the shoulders of these open-source projects — all credit for the underlying compilers, caches, and linkers belongs to their authors:

| Project | Author / Org | License | Role in `tach` |
|---|---|---|---|
| [Blaze](https://github.com/indexable-inc/blaze) | Indexable, Inc. | MIT / Apache-2.0 | Sub-second Rust checks |
| [mr-boxington (`mbx`)](https://github.com/jdx/mr-boxington) | Jeff Dickey (`jdx`) | MIT | Shared Rust & C/C++ worktree cache + disk GC |
| [Forge](https://github.com/0xtlt/forge) | `0xtlt` & contributors | MIT / Apache-2.0 | Fast non-LLVM Rust release codegen |
| [Wild](https://github.com/wild-linker/wild) | David Lattimore & contributors | MIT / Apache-2.0 | Primary fast Linux linker for Rust |
| [mold](https://github.com/rui314/mold) | Rui Ueyama | MIT | Fallback fast Linux linker |
| [FTLC & FTL TS](https://github.com/rysana-os/ftlc) | Rysana, Inc. | MIT (portions Apache-2.0) | Fast TypeScript checking (`ftl-ts`) and fast C23/C++23 compiles (`ftlc`) |
| [typescript-go (`tsgo`)](https://github.com/microsoft/typescript-go) | Microsoft | Apache-2.0 | Official native TypeScript 7 fallback & emit |
| [Bun](https://github.com/oven-sh/bun) | Oven | MIT | TypeScript `bun check` fallback & fast test runner |

---

## Environment Overrides

- `TACH_LANG=rust|ts|cpp` (or `--lang`) — override project language detection
- `TACH_BLAZE`, `TACH_MBX`, `TACH_FORGE`, `TACH_FTL_TS`, `TACH_FTLC`, `TACH_TSGO`, `TACH_BUN`, `TACH_TSC` — explicit binary paths
- `TACH_LINKER=wild|mold|lld|default` — override automatic linker selection
- `TACH_NO_FALLBACK=1` — disable automatic fallback on `Blaze`, `ftl-ts`, and `ftlc`
- `TACH_NO_PROMPT=1` — never offer to install missing tools (CI and scripts are never asked; they get one hint)
- `TACH_NO_RUSTUP=1` — skip automatic `rustup toolchain install --profile minimal` for Forge during `tach update` (same as `--no-toolchain`)
- `TACH_MBX_ALWAYS=1` — force `mbx` even when `CARGO_TARGET_DIR` / `.cargo/config.toml` `target-dir` is set
- `CARGO_PROFILE_DEV_DEBUG` — overrides `tach build`'s default `line-tables-only`

## License

Dual-licensed under **MIT** or **Apache-2.0**.
