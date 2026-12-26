//! `--self-test`: drives the real window against a made-up drive and catalog in the temp
//! folder. The user's own catalog is never opened.
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use drivecat::db::Kind;
use drivecat::scan::Target;
use drivecat::volume::Volume;
use eframe::egui;

use crate::EXIT_CODE;
use crate::app::{App, Col, Tab};

pub fn report(msg: &str) {
    use std::io::Write;
    if let Some(p) = std::env::var_os("DRIVECAT_SELFTEST_LOG")
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
    {
        let _ = writeln!(f, "{msg}");
    }
}

pub struct SelfTest {
    dir: PathBuf,
    step: u32,
    frames: u32,
    failed: u32,
    since: Instant,
    /// Mouse events still to be played, one per frame.
    mouse: VecDeque<egui::Event>,
    clicked: bool,
}

impl SelfTest {
    pub fn setup() -> Self {
        let dir = std::env::temp_dir().join(format!("drivecat-selftest-{}", std::process::id()));
        for (f, size) in [
            ("Pictures\\2019 Colorado\\DSC_0101.jpg", 4_200_000),
            ("Pictures\\2019 Colorado\\DSC_0102.jpg", 3_900_000),
            ("Pictures\\2023 Museum\\locomotive.jpg", 5_100_000),
            ("Projects\\boxcar\\boxcar.blend", 900_000),
            ("Projects\\boxcar\\boxcar_old.blend", 850_000),
            ("Projects\\readme.txt", 1200),
            ("backup.zip", 8_000_000),
        ] {
            let p = dir.join("drive").join(f);
            let _ = std::fs::create_dir_all(p.parent().unwrap_or(&dir));
            let _ = std::fs::write(p, vec![0u8; size]);
        }
        Self {
            dir,
            step: 0,
            frames: 0,
            failed: 0,
            since: Instant::now(),
            mouse: VecDeque::new(),
            clicked: false,
        }
    }

    pub fn db(&self) -> PathBuf {
        self.dir.join("catalog.db")
    }

    fn check(&mut self, ok: bool, what: &str) {
        report(&format!("{} {what}", if ok { "ok  " } else { "FAIL" }));
        self.failed += u32::from(!ok);
    }

    fn volume(&self) -> Volume {
        Volume {
            letter: "Q".into(),
            root: format!("{}\\", self.dir.join("drive").display()),
            label: "PHOTOS".into(),
            fs: "NTFS".into(),
            serial: "0BADCAFE".into(),
            total: 1_000_204_886_016,
            free: 1_000_181_000_000,
            ..Default::default()
        }
    }

    /// Hands made-up mouse events to the window; the real pointer is ignored meanwhile.
    pub fn feed(&mut self, raw: &mut egui::RawInput) {
        raw.events.retain(|e| {
            !matches!(
                e,
                egui::Event::PointerMoved(_)
                    | egui::Event::PointerButton { .. }
                    | egui::Event::PointerGone
                    | egui::Event::MouseMoved(_)
            )
        });
        raw.events.extend(self.mouse.pop_front());
    }

    fn click(&mut self, x: f32, y: f32, button: egui::PointerButton, times: usize) {
        let pos = egui::pos2(x, y);
        self.clicked = true;
        self.mouse.push_back(egui::Event::PointerMoved(pos));
        for pressed in [true, false].repeat(times) {
            self.mouse.push_back(egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }

    pub fn step(&mut self, app: &mut App, ctx: &egui::Context) {
        // let each change settle: finish background work, then draw a few frames
        self.frames += 1;
        let waiting = !self.mouse.is_empty() || !app.idle() || app.volumes.is_empty();
        if waiting && self.since.elapsed() < Duration::from_secs(30) {
            self.frames = 0;
            return;
        }
        // long enough that two steps' clicks are not taken for one double-click
        if self.frames < 5 || (self.clicked && self.since.elapsed() < Duration::from_secs(1)) {
            return;
        }
        if waiting {
            self.check(false, &format!("step {} finished in time", self.step));
            self.step = 98;
        }
        self.frames = 0;
        self.since = Instant::now();
        self.clicked = false;
        self.step += 1;
        match self.step {
            1 => {
                ctx.set_theme(egui::ThemePreference::Dark);
                self.check(app.drives.is_empty(), "starts with an empty catalog");
                app.open_scan_form();
                app.choose_volume(self.volume());
                if let Some(f) = &mut app.scan_form {
                    self.check(f.name == "PHOTOS", "name defaults to the volume label");
                    f.name = "Photo archive".into();
                    f.note = "Blue case, top shelf".into();
                }
            }
            2 => {
                shot(ctx, "1_scan_form");
            }
            3 => app.start_scan(),
            4 => {
                let ok = matches!(&app.notice, Some(Ok(s)) if s.starts_with("Added \"Photo archive\": 7 files, 5 folders"));
                self.check(ok, &format!("scan result shown: {:?}", app.notice));
                self.check(app.drives.len() == 1, "drive listed");
                app.query = "*.jpg".into();
            }
            5 => {
                self.check(app.hits.len() == 3 && !app.more, "wildcard search");
                app.sort_by(Col::Size);
                self.check(app.hits[0].name == "locomotive.jpg", "largest first");
                shot(ctx, "2_search");
            }
            6 => app.query = "boxcar_".into(),
            7 => {
                self.check(app.hits.len() == 1, "underscore matches literally");
                if let Some(h) = app.hits.first().cloned() {
                    app.show_hit(&h);
                }
            }
            8 => {
                let l = app.listing.as_ref();
                self.check(
                    app.tab == Tab::Browse
                        && l.is_some_and(|l| l.path == "Projects\\boxcar" && l.items.len() == 2),
                    "hit shown in its folder",
                );
                ctx.set_theme(egui::ThemePreference::Light);
            }
            9 => {
                shot(ctx, "3_browse_light");
                let id = app.drives[0].id;
                app.open_folder(id, "");
            }
            10 => {
                let n = app.listing.as_ref().map(|l| l.items.len());
                self.check(n == Some(3), "top folder lists 2 folders and 1 file");
                // positions of the drive's box and of the first table row
                self.click(140.0, 100.0, egui::PointerButton::Primary, 1);
            }
            11 => {
                self.check(
                    app.selected == Some(app.drives[0].id),
                    "clicking a drive selects it",
                );
                self.click(400.0, 138.0, egui::PointerButton::Primary, 2);
            }
            12 => {
                let l = app.listing.as_ref();
                self.check(
                    l.is_some_and(|l| l.path == "Pictures"),
                    &format!("double-click opens a folder: {:?}", l.map(|l| &l.path)),
                );
                self.click(140.0, 100.0, egui::PointerButton::Secondary, 1);
            }
            13 => {
                self.check(ctx.any_popup_open(), "right-click opens the drive menu");
                shot(ctx, "5_menu");
                self.click(700.0, 600.0, egui::PointerButton::Primary, 1);
                app.selected = None;
            }
            14 => {
                app.open_scan_form();
                app.choose_volume(self.volume());
                let id = app.drives[0].id;
                let f = app.scan_form.as_ref();
                self.check(
                    f.is_some_and(|f| f.target == Target::Update(id) && f.name == "Photo archive"),
                    "rescan offers to update the known drive",
                );
            }
            15 => {
                shot(ctx, "4_rescan_form");
                if let Some(f) = &mut app.scan_form {
                    f.target = Target::New;
                    f.name = "Photo clone".into();
                }
            }
            16 => app.start_scan(),
            17 => {
                self.check(app.drives.len() == 2, "clone added as a separate drive");
                app.tab = Tab::Search;
                app.query = "backup".into();
            }
            18 => {
                self.check(app.hits.len() == 2, "search covers both drives");
                app.selected = Some(app.drives[1].id);
            }
            19 => {
                self.check(app.hits.len() == 1, "search limited to one drive");
                let d = app.drives[1].clone();
                app.start_remove(&d);
            }
            20 => {
                self.check(
                    app.drives.len() == 1 && app.selected.is_none() && app.hits.len() == 1,
                    "drive removed, search refreshed",
                );
                self.check(
                    app.volumes.iter().any(|v| v.letter == "C"),
                    "plugged-in drives found",
                );
                app.query = "boxcar".into();
            }
            21 => {
                self.check(app.hits.len() == 3, "search finds files and folders");
                shot(ctx, "6_both");
                app.kind = Kind::Files;
            }
            22 => {
                self.check(
                    app.hits.len() == 2 && app.hits.iter().all(|h| !h.is_dir),
                    "search limited to file names",
                );
                app.kind = Kind::Folders;
            }
            23 => {
                self.check(
                    app.hits.len() == 1 && app.hits[0].is_dir,
                    "search limited to folder names",
                );
                if let Some(h) = app.hits.first().cloned() {
                    app.show_hit(&h);
                }
            }
            24 => {
                let l = app.listing.as_ref();
                self.check(
                    app.tab == Tab::Browse && l.is_some_and(|l| l.path == "Projects\\boxcar"),
                    "folder hit opens that folder",
                );
            }
            _ => {
                let _ = std::fs::remove_dir_all(self.dir.join("drive"));
                let _ = std::fs::remove_dir_all(&self.dir);
                report(if self.failed == 0 {
                    "SELF-TEST PASSED"
                } else {
                    "SELF-TEST FAILED"
                });
                EXIT_CODE.store(i32::from(self.failed > 0), Ordering::Relaxed);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

fn shot(ctx: &egui::Context, name: &str) {
    let Some(dir) = std::env::var_os("DRIVECAT_SELFTEST_SHOTS") else {
        return;
    };
    let path = PathBuf::from(dir).join(format!("{name}.png"));
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
        egui::ScreenshotCallback::new(move |img| {
            let [w, h] = img.size;
            let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, rgba)
                && let Err(e) = buf.save(&path)
            {
                report(&format!(
                    "     screenshot {} not saved: {e}",
                    path.display()
                ));
            }
        }),
    ));
}
