use std::path::Path;
use std::sync::atomic::AtomicBool;

use drivecat::db;
use drivecat::scan::{self, Target};
use drivecat::volume::Volume;
use rusqlite::Connection;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn vol(root: &Path) -> Volume {
    Volume {
        letter: "Q".into(),
        root: format!("{}\\", root.display()),
        label: "TEST".into(),
        serial: "1234ABCD".into(),
        disk_serial: "SN1".into(),
        total: 1000,
        free: 400,
        ..Default::default()
    }
}

fn run(con: &mut Connection, v: &Volume, t: Target) -> Result<scan::Summary, String> {
    scan::scan(con, v, None, None, t, &AtomicBool::new(false), &mut |_| {})
}

fn names(con: &Connection, text: &str) -> Vec<String> {
    let mut v: Vec<String> = db::find(con, text, None, 100)
        .unwrap()
        .0
        .iter()
        .map(|h| db::join(&h.folder, &h.name))
        .collect();
    v.sort();
    v
}

fn setup() -> (tempfile::TempDir, Volume, Connection) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("drive");
    write(&root, "Pics/2019/a_b.jpg", "hi");
    write(&root, "Pics/2019/aXb.jpg", "hello");
    write(&root, "Pics2/z.txt", "z");
    write(&root, "root \u{fc} 100%!.txt", "x");
    let con = db::open(&t.path().join("cat/catalog.db")).unwrap();
    (t, vol(&root), con)
}

#[test]
fn scan_find_and_list() {
    let (_t, v, mut con) = setup();
    let s = run(&mut con, &v, Target::Auto).unwrap();
    assert_eq!((s.counts.files, s.counts.dirs, s.counts.bytes), (4, 3, 9));
    assert_eq!((s.name.as_str(), s.updated), ("TEST", false));

    assert_eq!(names(&con, "a_b"), ["Pics\\2019\\a_b.jpg"]);
    assert_eq!(names(&con, "100%!"), ["root \u{fc} 100%!.txt"]);
    assert_eq!(names(&con, "pics/2019").len(), 2);
    assert_eq!(names(&con, "*.JPG").len(), 2);
    assert_eq!(names(&con, "a?b.jpg").len(), 2);
    assert_eq!(names(&con, "pics2/*"), ["Pics2\\z.txt"]);
    let (hits, more) = db::find(&con, "*", None, 3).unwrap();
    assert_eq!((hits.len(), more), (3, true));

    let show = |p: &str| -> Vec<(String, bool)> {
        let l = db::list(&con, s.id, p).unwrap();
        l.items.into_iter().map(|i| (i.name, i.is_dir)).collect()
    };
    assert_eq!(
        show(""),
        [
            ("Pics".to_string(), true),
            ("Pics2".to_string(), true),
            ("root \u{fc} 100%!.txt".to_string(), false)
        ]
    );
    // "Pics" must not pick up "Pics2"
    assert_eq!(show("/pics/"), [("2019".to_string(), true)]);
    assert!(db::list(&con, s.id, "nope").is_err());
}

#[test]
fn failed_or_stopped_rescan_keeps_the_catalog() {
    let (_t, v, mut con) = setup();
    run(&mut con, &v, Target::Auto).unwrap();
    let stop = AtomicBool::new(true);
    let r = scan::scan(&mut con, &v, None, None, Target::Auto, &stop, &mut |_| {});
    assert!(r.is_err());
    let gone = Volume {
        root: format!("{}gone\\", v.root),
        ..v.clone()
    };
    assert!(
        run(&mut con, &gone, Target::Auto)
            .unwrap_err()
            .contains("disconnected")
    );
    assert!(run(&mut con, &gone, Target::New).is_err());
    assert_eq!(db::drives(&con).unwrap().len(), 1);
    assert_eq!(names(&con, "*").len(), 4);
}

#[test]
fn rescan_and_clones() {
    let (_t, v, mut con) = setup();
    let id = run(&mut con, &v, Target::Auto).unwrap().id;
    db::rename(&con, id, "Blue disk", "top shelf").unwrap();
    std::fs::remove_file(Path::new(&v.root).join("Pics2/z.txt")).unwrap();
    let s = run(&mut con, &v, Target::Auto).unwrap();
    assert_eq!((s.id, s.updated, s.counts.files), (id, true, 3));
    let d = db::drive(&con, "blue DISK").unwrap();
    assert_eq!((d.note.as_str(), d.files), ("top shelf", 3));

    let clone = Volume {
        disk_serial: "SN2".into(),
        ..v.clone()
    };
    assert!(run(&mut con, &clone, Target::Auto).is_err());
    assert_eq!(run(&mut con, &clone, Target::Same).unwrap().id, id);
    let new = run(&mut con, &v, Target::New).unwrap().id;
    assert_ne!(new, id);
    // each disk now finds its own entry
    assert_eq!(scan::matches(&con, &v).unwrap()[0].id, new);
    assert_eq!(scan::matches(&con, &clone).unwrap()[0].id, id);
    db::remove(&mut con, new).unwrap();
    assert_eq!(names(&con, "*").len(), 3);
}

#[test]
fn junctions_are_listed_not_followed() {
    let (_t, v, mut con) = setup();
    let root = Path::new(&v.root);
    let ok = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(root.join("loop"))
        .arg(root.join("Pics"))
        .output()
        .unwrap();
    assert!(ok.status.success());
    let s = run(&mut con, &v, Target::Auto).unwrap();
    assert_eq!((s.counts.files, s.counts.dirs), (5, 3));
    assert_eq!(names(&con, "loop"), ["loop"]);
}

#[test]
fn search_works_during_a_scan() {
    let (t, v, mut con) = setup();
    run(&mut con, &v, Target::Auto).unwrap();
    let tx = con.transaction().unwrap();
    tx.execute("DELETE FROM files", []).unwrap();
    let other = db::open(&t.path().join("cat/catalog.db")).unwrap();
    assert_eq!(names(&other, "*").len(), 4);
}

#[test]
fn csv_export() {
    let (t, v, mut con) = setup();
    let id = run(&mut con, &v, Target::Auto).unwrap().id;
    let f = t.path().join("o.csv");
    assert_eq!(db::export(&con, id, &f, false).unwrap(), 4);
    assert!(db::export(&con, id, &f, false).is_err());
    assert_eq!(db::export(&con, id, &f, true).unwrap(), 4);
    let text = std::fs::read_to_string(&f).unwrap();
    assert!(text.starts_with("\u{feff}folder,name,bytes,modified,created\r\n"));
    assert!(text.contains("Pics\\2019,a_b.jpg,2,"));
}
