# Drive Catalog

Short description: offline catalog of drive contents (SQLite), Rust egui window + CLI. Port of
`C:\scripts\drivecat.py`, which still works on the same catalog.

Current status: 0.1.1 released on GitHub; 0.1.0 installed in C:\localbin.
Public repo: https://github.com/pwillard/drivecat (MIT).
Includes search by file names, folder names or both, and drives listed by name.

Next action: user tries the window on real drives.

Last known good state: 0.1.1. `cargo test`, GUI `--self-test` (including mouse clicks), and a
real scan of H: (1,494,086 files, 155,674 folders) identical to the Python catalog.

Important paths:

- `src/db.rs` schema and queries, `src/scan.rs` walker, `src/volume.rs` Win32 volume/disk info
- `src/bin/drivecat.rs` CLI, `src/gui/` window (`work.rs` = background threads, `selftest.rs`)
- `tests/catalog.rs`, `examples/make_icon.rs`

Useful commands: `build.bat` (test, build, self-test, zip into `release\`)

Decisions:

- Every commit updates the version number in `Cargo.toml` (and so `Cargo.lock`).
- This PC has no Visual Studio build tools (checked 2026-12-24), so build.bat falls back to
  rustup's `stable-x86_64-pc-windows-gnullvm` toolchain with the LLVM-MinGW compiler inside
  QB64-PE. The rustup default toolchain is unchanged. Plain `cargo build` fails here because
  Git's `link.exe` is found instead of Microsoft's.
- Catalog uses WAL mode so searches work during a scan. A scan is one transaction.
- Drive identity = volume serial + size; the hardware serial only separates clones, because
  USB docks report all zeros.
- Times before 2007 can differ by an hour from drivecat.py: Python applies today's US daylight
  saving dates to old files, this program uses the rules of that year.
