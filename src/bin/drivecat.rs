//! drivecat.exe: the command line. Same commands as drivecat.py; `find` also finds folders.
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use drivecat::db::{self, Kind, Res};
use drivecat::scan::{self, Target};
use drivecat::{commas, human, volume, when};

/// Catalog drives so they can be searched while unplugged.
///
/// Records names, folders, sizes and dates. File contents are not read, and nothing is
/// written to the scanned drive.
#[derive(Parser)]
#[command(name = "drivecat", version)]
struct Cli {
    /// Catalog file [default: DriveCatalog\\catalog.db in your user folder]
    #[arg(long, global = true)]
    db: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Scan or rescan a connected drive
    Scan {
        /// Drive letter, e.g. H:
        drive: String,
        /// Friendly name, e.g. what is written on the drive
        #[arg(long)]
        name: Option<String>,
        /// E.g. where the drive is stored
        #[arg(long)]
        note: Option<String>,
        /// Update the entry even though the hardware serial differs
        #[arg(long, conflicts_with = "new")]
        same: bool,
        /// Always add a separate entry (cloned drives)
        #[arg(long)]
        new: bool,
    },
    /// Show cataloged drives
    List,
    /// Search file and folder names: plain text = part of the name, * and ? = wildcards
    ///
    /// Text containing a \\ or / is matched against the full path instead.
    Find {
        text: String,
        /// Search file names only
        #[arg(long, conflicts_with = "folders")]
        files: bool,
        /// Search folder names only
        #[arg(long)]
        folders: bool,
        /// Limit to one drive (number or name)
        #[arg(long)]
        drive: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Browse a cataloged folder
    Ls {
        drive: String,
        #[arg(default_value = "")]
        path: String,
    },
    /// Show items a scan could not read
    Errors { drive: String },
    /// Write a drive's file list to a new CSV file
    Export { drive: String, file: PathBuf },
    /// Delete a drive from the catalog
    Remove {
        drive: String,
        #[arg(long)]
        yes: bool,
    },
}

fn run(cli: Cli) -> Res<()> {
    let mut con = db::open(&cli.db.unwrap_or_else(db::default_path))?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    // A closed pipe (`| more`, `| head`) ends the output quietly.
    macro_rules! say { ($($a:tt)*) => { if writeln!(out, $($a)*).is_err() { return Ok(()); } } }
    match cli.cmd {
        Cmd::Scan {
            drive,
            name,
            note,
            same,
            new,
        } => {
            let letter =
                volume::parse_letter(&drive).ok_or("Give a drive letter, e.g. H:".to_string())?;
            let v = volume::query(letter).map_err(|e| format!("Cannot read {letter}:\\ {e}"))?;
            let target = match (same, new) {
                (true, _) => Target::Same,
                (_, true) => Target::New,
                _ => Target::Auto,
            };
            let mut last = Instant::now();
            let s = scan::scan(
                &mut con,
                &v,
                name.as_deref(),
                note.as_deref(),
                target,
                &AtomicBool::new(false),
                &mut |p| {
                    if last.elapsed() > Duration::from_secs(2) {
                        last = Instant::now();
                        eprintln!("  {} files, {} folders...", commas(p.files), commas(p.dirs));
                    }
                },
            )
            .map_err(|e| format!("Catalog unchanged: {e}"))?;
            let c = &s.counts;
            let errs = if c.errors > 0 {
                format!("; {} unreadable items (drivecat errors {})", c.errors, s.id)
            } else {
                String::new()
            };
            say!(
                "{} [{}] {}: {} files, {} folders, {} in {:.0}s{errs}",
                if s.updated { "Updated" } else { "Added" },
                s.id,
                s.name,
                commas(c.files),
                commas(c.dirs),
                human(c.bytes),
                s.took.as_secs_f64()
            );
        }
        Cmd::List => {
            let or = |s: &str, d: &str| {
                if s.is_empty() {
                    d.to_string()
                } else {
                    s.to_string()
                }
            };
            for d in db::drives(&con)? {
                say!(
                    "[{}] {}  (label: {})  {}, {} free, {} files, scanned {}\n     {}  S/N {}",
                    d.id,
                    d.name,
                    or(&d.label, "-"),
                    human(d.total),
                    human(d.free),
                    commas(d.files),
                    d.scanned_at,
                    or(&d.disk_model, "unknown disk"),
                    or(&d.disk_serial, "-")
                );
                if !d.note.is_empty() {
                    say!("     {}", d.note);
                }
            }
        }
        Cmd::Find {
            text,
            files,
            folders,
            drive,
            limit,
        } => {
            let kind = match (files, folders) {
                (true, _) => Kind::Files,
                (_, true) => Kind::Folders,
                _ => Kind::Both,
            };
            let id = drive
                .map(|k| db::drive(&con, &k))
                .transpose()?
                .map(|d| d.id);
            let (hits, more) = db::find(&con, &text, kind, id, limit)?;
            for h in &hits {
                say!(
                    "[{}] {}: {}  ({}, {})",
                    h.drive_id,
                    h.drive,
                    db::join(&h.folder, &h.name),
                    if h.is_dir {
                        "<DIR>".into()
                    } else {
                        human(h.size)
                    },
                    when(h.mtime)
                );
            }
            say!(
                "-- {}{} matches{}",
                if more { "first " } else { "" },
                hits.len(),
                if more {
                    " (more exist; raise --limit)"
                } else {
                    ""
                }
            );
        }
        Cmd::Ls { drive, path } => {
            let d = db::drive(&con, &drive)?;
            for i in db::list(&con, d.id, &path)?.items {
                let size = if i.is_dir {
                    "<DIR>".into()
                } else {
                    human(i.size)
                };
                say!("{:16}  {size:>10}  {}", when(i.mtime), i.name);
            }
        }
        Cmd::Errors { drive } => {
            let d = db::drive(&con, &drive)?;
            for (p, e) in db::scan_errors(&con, d.id)? {
                say!("{p}: {e}");
            }
        }
        Cmd::Export { drive, file } => {
            let d = db::drive(&con, &drive)?;
            let n = db::export(&con, d.id, &file, false)?;
            say!("Exported {} files to {}", commas(n), file.display());
        }
        Cmd::Remove { drive, yes } => {
            let d = db::drive(&con, &drive)?;
            if !yes {
                return Err(format!(
                    "This deletes the catalog of '{}' (not the drive). Add --yes to confirm.",
                    d.name
                ));
            }
            db::remove(&mut con, d.id)?;
            say!("Removed '{}' from the catalog", d.name);
        }
    }
    Ok(())
}

fn main() {
    volume::quiet_errors();
    if let Err(e) = run(Cli::parse()) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
