//! The catalog file. Same schema as drivecat.py, so both programs can share one catalog.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, params};

pub type Res<T> = Result<T, String>;

pub(crate) fn e2s(e: impl std::fmt::Display) -> String {
    e.to_string()
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS drives(
  id INTEGER PRIMARY KEY, name TEXT, note TEXT, label TEXT, fs TEXT,
  volume_serial TEXT, disk_model TEXT, disk_serial TEXT, last_letter TEXT,
  total INTEGER, free INTEGER, scanned_at TEXT,
  files INTEGER, dirs INTEGER, bytes INTEGER, errors INTEGER);
CREATE TABLE IF NOT EXISTS dirs(
  id INTEGER PRIMARY KEY, drive_id INTEGER NOT NULL, path TEXT NOT NULL, mtime REAL);
CREATE TABLE IF NOT EXISTS files(
  id INTEGER PRIMARY KEY, drive_id INTEGER NOT NULL, dir_id INTEGER NOT NULL,
  name TEXT NOT NULL, size INTEGER, mtime REAL, ctime REAL);
CREATE TABLE IF NOT EXISTS scan_errors(drive_id INTEGER, path TEXT, error TEXT);
CREATE INDEX IF NOT EXISTS ix_dirs ON dirs(drive_id, path);
CREATE INDEX IF NOT EXISTS ix_files ON files(dir_id);
CREATE INDEX IF NOT EXISTS ix_files_drive ON files(drive_id);
";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drive {
    pub id: i64,
    pub name: String,
    pub note: String,
    pub label: String,
    pub fs: String,
    pub volume_serial: String,
    pub disk_model: String,
    pub disk_serial: String,
    pub last_letter: String,
    pub total: i64,
    pub free: i64,
    pub scanned_at: String,
    pub files: i64,
    pub dirs: i64,
    pub bytes: i64,
    pub errors: i64,
}

/// What a search looks at.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Both,
    Files,
    Folders,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub drive_id: i64,
    pub drive: String,
    /// The folder it is in; empty for the top of the drive.
    pub folder: String,
    pub name: String,
    pub is_dir: bool,
    pub size: i64,
    pub mtime: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub is_dir: bool,
    pub size: i64,
    pub mtime: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub drive_id: i64,
    /// Folder path as cataloged; empty for the top of the drive.
    pub path: String,
    pub items: Vec<Item>,
}

pub fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_string()
    } else {
        format!("{folder}\\{name}")
    }
}

pub fn default_path() -> PathBuf {
    std::env::home_dir()
        .unwrap_or_default()
        .join("DriveCatalog")
        .join("catalog.db")
}

pub fn open(path: &Path) -> Res<Connection> {
    let fail = |e: String| format!("Cannot open the catalog {}: {e}", path.display());
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| fail(e2s(e)))?;
    }
    let con = Connection::open(path).map_err(|e| fail(e2s(e)))?;
    con.busy_timeout(Duration::from_secs(5)).map_err(e2s)?;
    // WAL lets searches run while a scan is being written.
    con.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))
        .map_err(|e| fail(e2s(e)))?;
    con.execute_batch(SCHEMA).map_err(|e| fail(e2s(e)))?;
    Ok(con)
}

fn drive_row(r: &Row) -> rusqlite::Result<Drive> {
    let s = |i| Ok::<_, rusqlite::Error>(r.get::<_, Option<String>>(i)?.unwrap_or_default());
    let n = |i| Ok::<_, rusqlite::Error>(r.get::<_, Option<i64>>(i)?.unwrap_or(0));
    Ok(Drive {
        id: r.get(0)?,
        name: s(1)?,
        note: s(2)?,
        label: s(3)?,
        fs: s(4)?,
        volume_serial: s(5)?,
        disk_model: s(6)?,
        disk_serial: s(7)?,
        last_letter: s(8)?,
        total: n(9)?,
        free: n(10)?,
        scanned_at: s(11)?,
        files: n(12)?,
        dirs: n(13)?,
        bytes: n(14)?,
        errors: n(15)?,
    })
}

/// All cataloged drives by name (any case).
pub fn drives(con: &Connection) -> Res<Vec<Drive>> {
    let mut st = con
        .prepare(
            "SELECT id,name,note,label,fs,volume_serial,disk_model,disk_serial,last_letter,\
             total,free,scanned_at,files,dirs,bytes,errors FROM drives \
             ORDER BY name COLLATE NOCASE, id",
        )
        .map_err(e2s)?;
    let v = st.query_map([], drive_row).map_err(e2s)?;
    v.collect::<Result<_, _>>().map_err(e2s)
}

/// A drive by id or name (any case).
pub fn drive(con: &Connection, key: &str) -> Res<Drive> {
    let lower = key.to_lowercase();
    let mut v: Vec<Drive> = drives(con)?
        .into_iter()
        .filter(|d| d.id.to_string() == key || d.name.to_lowercase() == lower)
        .collect();
    match v.len() {
        1 => Ok(v.remove(0)),
        0 => Err(format!(
            "No cataloged drive matches '{key}'. Run: drivecat list"
        )),
        _ => Err(format!(
            "More than one cataloged drive matches '{key}'. Use its number from: drivecat list"
        )),
    }
}

/// Searches file names, folder names or both. Plain text matches any part of the name;
/// with * or ? it is a wildcard on the whole name. Text containing a folder separator is matched
/// against the full path instead.
/// Returns at most `limit` hits, folders first, and whether there are more.
pub fn find(
    con: &Connection,
    text: &str,
    kind: Kind,
    drive: Option<i64>,
    limit: usize,
) -> Res<(Vec<Hit>, bool)> {
    // Escape LIKE's own wildcards so that _ and % in names match literally.
    let mut pat = text
        .replace('/', "\\")
        .replace('!', "!!")
        .replace('%', "!%")
        .replace('_', "!_");
    let full = pat.contains('\\');
    if pat.contains(['*', '?']) {
        pat = pat.replace('*', "%").replace('?', "_");
    } else {
        pat = format!("%{pat}%");
    }
    // Length of the parent folder's path with its final separator; 0 at the top of the drive.
    const PARENT: &str = "length(rtrim(d.path, replace(d.path, '\\', '')))";
    let mut parts = Vec::new();
    if kind != Kind::Files {
        let test = if full {
            "d.path LIKE ?1 ESCAPE '!'".to_string()
        } else {
            // The first test is implied by the second, and skips the costly split.
            format!(
                "d.path LIKE '%'||?1 ESCAPE '!' AND substr(d.path, {PARENT}+1) LIKE ?1 ESCAPE '!'"
            )
        };
        parts.push(format!(
            "SELECT v.id, v.name, substr(d.path, 1, max({PARENT}-1, 0)), \
             substr(d.path, {PARENT}+1), 0, d.mtime, 1 \
             FROM dirs d JOIN drives v ON v.id=d.drive_id \
             WHERE d.path<>'' AND (?2 IS NULL OR d.drive_id=?2) AND {test}"
        ));
    }
    if kind != Kind::Folders {
        let col = if full {
            "CASE WHEN d.path='' THEN f.name ELSE d.path||'\\'||f.name END"
        } else {
            "f.name"
        };
        let on_drive = if drive.is_some() {
            "f.drive_id=?2"
        } else {
            "?2 IS NULL"
        };
        parts.push(format!(
            "SELECT v.id, v.name, d.path, f.name, f.size, f.mtime, 0 FROM files f \
             JOIN dirs d ON d.id=f.dir_id JOIN drives v ON v.id=f.drive_id \
             WHERE {on_drive} AND {col} LIKE ?1 ESCAPE '!'"
        ));
    }
    let sql = format!("{} LIMIT ?3", parts.join(" UNION ALL "));
    let mut st = con.prepare(&sql).map_err(e2s)?;
    let rows = st
        .query_map(params![pat, drive, limit as i64 + 1], |r| {
            Ok(Hit {
                drive_id: r.get(0)?,
                drive: r.get(1)?,
                folder: r.get(2)?,
                name: r.get(3)?,
                size: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                mtime: r.get(5)?,
                is_dir: r.get(6)?,
            })
        })
        .map_err(e2s)?;
    let mut hits: Vec<Hit> = rows.collect::<Result<_, _>>().map_err(e2s)?;
    let more = hits.len() > limit;
    hits.truncate(limit);
    Ok((hits, more))
}

/// Contents of one cataloged folder, folders first.
pub fn list(con: &Connection, drive_id: i64, path: &str) -> Res<Listing> {
    let path = path.replace('/', "\\");
    let path = path.trim_matches('\\');
    let get = |sql: &str| {
        con.query_row(sql, params![drive_id, path], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .optional()
        .map_err(e2s)
    };
    let found = match get("SELECT id, path FROM dirs WHERE drive_id=? AND path=?")? {
        Some(x) => Some(x),
        None => get("SELECT id, path FROM dirs WHERE drive_id=? AND path=? COLLATE NOCASE")?,
    };
    let (dir_id, path) = found.ok_or_else(|| format!("No such cataloged folder: {path}"))?;
    let mut items = Vec::new();
    {
        // '\' + 1 is ']', so this range covers exactly the folder's descendants;
        // the instr() test keeps only direct children.
        let (lo, hi, skip) = if path.is_empty() {
            (String::new(), "\u{10FFFF}".to_string(), 1)
        } else {
            (
                format!("{path}\\"),
                format!("{path}]"),
                path.chars().count() as i64 + 2,
            )
        };
        let mut st = con
            .prepare(
                "SELECT substr(path, ?4), mtime FROM dirs WHERE drive_id=?1 AND path>?2 \
                 AND path<?3 AND instr(substr(path, ?4), '\\')=0",
            )
            .map_err(e2s)?;
        let rows = st
            .query_map(params![drive_id, lo, hi, skip], |r| {
                Ok(Item {
                    name: r.get(0)?,
                    is_dir: true,
                    size: 0,
                    mtime: r.get(1)?,
                })
            })
            .map_err(e2s)?;
        for r in rows {
            items.push(r.map_err(e2s)?);
        }
        let mut st = con
            .prepare("SELECT name, size, mtime FROM files WHERE dir_id=?")
            .map_err(e2s)?;
        let rows = st
            .query_map([dir_id], |r| {
                Ok(Item {
                    name: r.get(0)?,
                    is_dir: false,
                    size: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                    mtime: r.get(2)?,
                })
            })
            .map_err(e2s)?;
        for r in rows {
            items.push(r.map_err(e2s)?);
        }
    }
    items.sort_by_cached_key(|i| (!i.is_dir, i.name.to_lowercase()));
    Ok(Listing {
        drive_id,
        path,
        items,
    })
}

pub fn scan_errors(con: &Connection, drive_id: i64) -> Res<Vec<(String, String)>> {
    let mut st = con
        .prepare("SELECT path, error FROM scan_errors WHERE drive_id=?")
        .map_err(e2s)?;
    let v = st
        .query_map([drive_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e2s)?;
    v.collect::<Result<_, _>>().map_err(e2s)
}

/// Writes the drive's file list as CSV (UTF-8 with a mark, so Excel reads it correctly).
pub fn export(con: &Connection, drive_id: i64, file: &Path, overwrite: bool) -> Res<i64> {
    let fail = |e: String| format!("{}: {e}", file.display());
    let mut o = std::fs::OpenOptions::new();
    o.write(true);
    if overwrite {
        o.create(true).truncate(true);
    } else {
        o.create_new(true);
    }
    let mut f = o.open(file).map_err(|e| fail(e2s(e)))?;
    f.write_all("\u{feff}".as_bytes())
        .map_err(|e| fail(e2s(e)))?;
    let mut w = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(std::io::BufWriter::new(f));
    w.write_record(["folder", "name", "bytes", "modified", "created"])
        .map_err(|e| fail(e2s(e)))?;
    let mut st = con
        .prepare(
            "SELECT d.path, f.name, f.size, f.mtime, f.ctime FROM files f \
             JOIN dirs d ON d.id=f.dir_id WHERE f.drive_id=?",
        )
        .map_err(e2s)?;
    let mut rows = st.query([drive_id]).map_err(e2s)?;
    let mut n = 0;
    while let Some(r) = rows.next().map_err(e2s)? {
        let get = || -> rusqlite::Result<[String; 5]> {
            Ok([
                r.get(0)?,
                r.get(1)?,
                r.get::<_, i64>(2)?.to_string(),
                crate::when(r.get(3)?),
                crate::when(r.get(4)?),
            ])
        };
        w.write_record(get().map_err(e2s)?)
            .map_err(|e| fail(e2s(e)))?;
        n += 1;
    }
    w.flush().map_err(|e| fail(e2s(e)))?;
    Ok(n)
}

pub fn rename(con: &Connection, drive_id: i64, name: &str, note: &str) -> Res<()> {
    con.execute(
        "UPDATE drives SET name=?, note=? WHERE id=?",
        params![name, note, drive_id],
    )
    .map(|_| ())
    .map_err(e2s)
}

pub(crate) fn clear(con: &Connection, drive_id: i64) -> rusqlite::Result<()> {
    for t in ["files", "dirs", "scan_errors"] {
        con.execute(&format!("DELETE FROM {t} WHERE drive_id=?"), [drive_id])?;
    }
    Ok(())
}

/// Deletes a drive from the catalog (never touches the drive).
pub fn remove(con: &mut Connection, drive_id: i64) -> Res<()> {
    let mut go = || {
        let tx = con.transaction()?;
        clear(&tx, drive_id)?;
        tx.execute("DELETE FROM drives WHERE id=?", [drive_id])?;
        tx.commit()
    };
    go().map_err(e2s)
}
