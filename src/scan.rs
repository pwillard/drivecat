//! Walks a drive and stores the result. One transaction: a scan that fails or is stopped
//! leaves the previous catalog as it was.
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rusqlite::{Connection, TransactionBehavior, params};

use crate::db::{self, Drive, Res, e2s};
use crate::volume::Volume;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// Update the matching entry or add one; refuse when the hardware serial differs.
    Auto,
    /// Like Auto, but accept a different hardware serial.
    Same,
    /// Always add a separate entry.
    New,
    /// Update this entry.
    Update(i64),
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub files: i64,
    pub dirs: i64,
    pub bytes: i64,
    pub errors: i64,
    pub current: String,
}

#[derive(Clone, Debug)]
pub struct Summary {
    pub id: i64,
    pub name: String,
    pub updated: bool,
    pub counts: Progress,
    pub took: Duration,
}

/// Catalog entries that look like this volume, best match first, then oldest first.
pub fn matches(con: &Connection, v: &Volume) -> Res<Vec<Drive>> {
    let mut m: Vec<Drive> = db::drives(con)?
        .into_iter()
        .filter(|d| d.volume_serial == v.serial && d.total == v.total)
        .collect();
    m.sort_by_key(|d| {
        (
            v.disk_serial.is_empty() || d.disk_serial != v.disk_serial,
            d.id,
        )
    });
    Ok(m)
}

fn pick(con: &Connection, v: &Volume, target: Target) -> Res<Option<Drive>> {
    if target == Target::New {
        return Ok(None);
    }
    if let Target::Update(id) = target {
        return db::drive(con, &id.to_string()).map(Some);
    }
    let Some(m) = matches(con, v)?.into_iter().next() else {
        return Ok(None);
    };
    if target == Target::Auto
        && !v.disk_serial.is_empty()
        && !m.disk_serial.is_empty()
        && m.disk_serial != v.disk_serial
    {
        return Err(format!(
            "This volume looks like '{}' (id {}) but the hardware serial differs. It may be a \
             clone, or the same disk in another enclosure.\n\
             Use --same to update that entry or --new to add another.",
            m.name, m.id
        ));
    }
    Ok(Some(m))
}

/// Windows FILETIME (100 ns since 1601) to Unix seconds.
fn unix(ft: u64) -> f64 {
    (ft as i64 - 116_444_736_000_000_000) as f64 / 1e7
}

pub fn scan(
    con: &mut Connection,
    v: &Volume,
    name: Option<&str>,
    note: Option<&str>,
    target: Target,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Res<Summary> {
    let old = pick(con, v, target)?;
    let start = Instant::now();
    // Dropping the transaction without commit rolls everything back.
    let tx = con
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(e2s)?;
    let id = match &old {
        Some(d) => {
            db::clear(&tx, d.id).map_err(e2s)?;
            d.id
        }
        None => {
            tx.execute("INSERT INTO drives(name) VALUES('')", [])
                .map_err(e2s)?;
            tx.last_insert_rowid()
        }
    };
    let mut p = Progress::default();
    {
        let mut add_dir = tx
            .prepare("INSERT INTO dirs(drive_id,path,mtime) VALUES(?,?,?)")
            .map_err(e2s)?;
        let mut add_file = tx
            .prepare("INSERT INTO files(drive_id,dir_id,name,size,mtime,ctime) VALUES(?,?,?,?,?,?)")
            .map_err(e2s)?;
        let mut add_err = tx
            .prepare("INSERT INTO scan_errors VALUES(?,?,?)")
            .map_err(e2s)?;
        let mut last = Instant::now();
        // The extended prefix allows paths longer than 260 characters.
        let top = Path::new(&format!("\\\\?\\{}", v.root)).to_path_buf();
        let mut stack = vec![(top, String::new(), None::<f64>)];
        while let Some((full, rel, mtime)) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return Err("stopped".into());
            }
            let dir_id = add_dir.insert(params![id, rel, mtime]).map_err(e2s)?;
            p.dirs += i64::from(!rel.is_empty());
            if last.elapsed() > Duration::from_millis(150) {
                last = Instant::now();
                p.current.clone_from(&rel);
                progress(&p);
            }
            let mut fail = |e: std::io::Error, p: &mut Progress| -> Res<()> {
                // If the drive itself vanished, stop rather than save a partial catalog.
                if !Path::new(&v.root).exists() {
                    return Err(format!("{} was disconnected during the scan", v.root));
                }
                if rel.is_empty() {
                    return Err(format!("cannot read {}: {e}", v.root));
                }
                p.errors += 1;
                add_err
                    .execute(params![id, rel, e.to_string()])
                    .map(|_| ())
                    .map_err(e2s)
            };
            let entries = match std::fs::read_dir(&full) {
                Ok(it) => it,
                Err(e) => {
                    fail(e, &mut p)?;
                    continue;
                }
            };
            for entry in entries {
                // On Windows the details come with the directory listing: no extra disk access.
                let (entry, m) = match entry.and_then(|e| e.metadata().map(|m| (e, m))) {
                    Ok(x) => x,
                    Err(e) => {
                        fail(e, &mut p)?;
                        continue;
                    }
                };
                let name = entry.file_name();
                let name = name.to_string_lossy();
                // Links and junctions report is_dir() == false: listed, never followed.
                if m.is_dir() {
                    stack.push((
                        entry.path(),
                        db::join(&rel, &name),
                        Some(unix(m.last_write_time())),
                    ));
                    continue;
                }
                let size = m.file_size() as i64;
                add_file
                    .execute(params![
                        id,
                        dir_id,
                        name,
                        size,
                        unix(m.last_write_time()),
                        unix(m.creation_time())
                    ])
                    .map_err(e2s)?;
                p.files += 1;
                p.bytes += size;
            }
        }
    }
    let name = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| old.as_ref().map(|d| d.name.clone()))
        .or_else(|| (!v.label.is_empty()).then(|| v.label.clone()))
        .unwrap_or_else(|| format!("Drive {}", v.serial));
    let note = note
        .map(str::to_string)
        .or_else(|| old.as_ref().map(|d| d.note.clone()))
        .unwrap_or_default();
    tx.execute(
        "UPDATE drives SET name=?,note=?,label=?,fs=?,volume_serial=?,disk_model=?,disk_serial=?,\
         last_letter=?,total=?,free=?,scanned_at=?,files=?,dirs=?,bytes=?,errors=? WHERE id=?",
        params![
            name,
            note,
            v.label,
            v.fs,
            v.serial,
            v.disk_model,
            v.disk_serial,
            v.letter,
            v.total,
            v.free,
            chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
            p.files,
            p.dirs,
            p.bytes,
            p.errors,
            id
        ],
    )
    .map_err(e2s)?;
    tx.commit().map_err(e2s)?;
    progress(&p);
    Ok(Summary {
        id,
        name,
        updated: old.is_some(),
        counts: p,
        took: start.elapsed(),
    })
}
