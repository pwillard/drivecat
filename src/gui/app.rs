//! Main window: drives on the left, search and folder browser on the right.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use drivecat::db::{self, Drive, Hit, Kind, Listing, Res};
use drivecat::scan::{self, Target};
use drivecat::volume::{self, Volume};
use drivecat::{APP_NAME, VERSION, commas, human, when};
use eframe::egui::{self, Align, Layout, RichText};
use egui_extras::{Column, TableBuilder};
use rusqlite::Connection;

use crate::style;
use crate::work::{Query, Task, watch_volumes};

const MAX_HITS: usize = 5000;

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Search,
    Browse,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Col {
    Name,
    Folder,
    Drive,
    Size,
    Date,
}

pub struct ScanForm {
    pub volume: Option<Volume>,
    pub candidates: Vec<Drive>,
    pub target: Target,
    pub name: String,
    pub note: String,
}

pub struct EditForm {
    id: i64,
    name: String,
    note: String,
}

pub struct App {
    ctx: egui::Context,
    db_path: PathBuf,
    con: Connection,
    pub drives: Vec<Drive>,
    /// None = all drives
    pub selected: Option<i64>,
    pub tab: Tab,
    pub query: String,
    pub kind: Kind,
    asked: (String, Kind, Option<i64>),
    typed_at: Instant,
    search: Query<(Vec<Hit>, bool)>,
    pub hits: Vec<Hit>,
    pub more: bool,
    sort: Option<(Col, bool)>,
    hit_sel: Option<usize>,
    browse: Query<Listing>,
    pub listing: Option<Listing>,
    item_sel: Option<usize>,
    /// File to highlight once its folder is loaded.
    reveal: Option<String>,
    scroll_to: Option<usize>,
    volumes_rx: Receiver<Vec<Volume>>,
    pub volumes: Vec<Volume>,
    pub task: Option<Task>,
    pub scan_form: Option<ScanForm>,
    edit_form: Option<EditForm>,
    confirm_remove: Option<Drive>,
    confirm_close: bool,
    unreadable: Option<(String, Vec<(String, String)>)>,
    pub notice: Option<Res<String>>,
}

impl App {
    pub fn new(ctx: &egui::Context, db_path: PathBuf) -> Res<Self> {
        let con = db::open(&db_path)?;
        let drives = db::drives(&con)?;
        Ok(Self {
            search: Query::new(&db_path, ctx.clone())?,
            browse: Query::new(&db_path, ctx.clone())?,
            volumes_rx: watch_volumes(ctx.clone()),
            ctx: ctx.clone(),
            db_path,
            con,
            drives,
            selected: None,
            tab: Tab::Search,
            query: String::new(),
            kind: Kind::default(),
            asked: Default::default(),
            typed_at: Instant::now(),
            hits: Vec::new(),
            more: false,
            sort: None,
            hit_sel: None,
            listing: None,
            item_sel: None,
            reveal: None,
            scroll_to: None,
            volumes: Vec::new(),
            task: None,
            scan_form: None,
            edit_form: None,
            confirm_remove: None,
            confirm_close: false,
            unreadable: None,
            notice: None,
        })
    }

    pub fn idle(&self) -> bool {
        self.task.is_none()
            && !self.search.busy()
            && !self.browse.busy()
            && self.asked == self.wanted()
    }

    fn wanted(&self) -> (String, Kind, Option<i64>) {
        (self.query.trim().to_string(), self.kind, self.selected)
    }

    fn drive(&self, id: i64) -> Option<&Drive> {
        self.drives.iter().find(|d| d.id == id)
    }

    /// Where a cataloged drive is plugged in right now.
    fn mounted(&self, d: &Drive) -> Option<&Volume> {
        let same = |v: &&Volume| v.serial == d.volume_serial && v.total == d.total;
        let hits: Vec<&Volume> = self.volumes.iter().filter(same).collect();
        // Clones share the volume serial; the hardware serial tells them apart if known.
        hits.iter()
            .find(|v| !v.disk_serial.is_empty() && v.disk_serial == d.disk_serial)
            .or_else(|| {
                hits.iter()
                    .find(|v| v.disk_serial.is_empty() || d.disk_serial.is_empty())
            })
            .copied()
    }

    fn reload(&mut self) {
        match db::drives(&self.con) {
            Ok(d) => self.drives = d,
            Err(e) => self.notice = Some(Err(e)),
        }
        if self.selected.is_some_and(|id| self.drive(id).is_none()) {
            self.selected = None;
        }
        self.asked = Default::default();
        match self.listing.take() {
            Some(l) if self.drive(l.drive_id).is_some() => self.open_folder(l.drive_id, &l.path),
            _ => {}
        }
    }

    pub fn open_folder(&mut self, drive_id: i64, path: &str) {
        let path = path.to_string();
        self.item_sel = None;
        self.browse.run(move |c| db::list(c, drive_id, &path));
    }

    /// Shows a file in its folder, or opens a folder.
    pub fn show_hit(&mut self, h: &Hit) {
        self.tab = Tab::Browse;
        if self.selected.is_some() {
            self.selected = Some(h.drive_id);
        }
        if h.is_dir {
            self.reveal = None;
            self.open_folder(h.drive_id, &db::join(&h.folder, &h.name));
        } else {
            self.reveal = Some(h.name.clone());
            self.open_folder(h.drive_id, &h.folder);
        }
    }

    pub fn open_scan_form(&mut self) {
        self.scan_form = Some(ScanForm {
            volume: None,
            candidates: Vec::new(),
            target: Target::New,
            name: String::new(),
            note: String::new(),
        });
    }

    pub fn choose_volume(&mut self, v: Volume) {
        let candidates = scan::matches(&self.con, &v).unwrap_or_default();
        let Some(f) = &mut self.scan_form else { return };
        match candidates.first() {
            Some(d) => {
                f.target = Target::Update(d.id);
                (f.name, f.note) = (d.name.clone(), d.note.clone());
            }
            None => {
                f.target = Target::New;
                (f.name, f.note) = (v.label.clone(), String::new());
            }
        }
        f.candidates = candidates;
        f.volume = Some(v);
    }

    pub fn start_scan(&mut self) {
        let Some(ScanForm {
            volume: Some(v),
            target,
            name,
            note,
            ..
        }) = self.scan_form.take()
        else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let (stop, path) = (cancel.clone(), self.db_path.clone());
        self.notice = None;
        self.task = Some(Task::start(
            format!("Scanning {}", v.root),
            self.ctx.clone(),
            Some(cancel),
            v.total - v.free,
            move |progress| {
                // Fresh free space, and proof that the drive was not swapped meanwhile.
                let v = match volume::parse_letter(&v.root) {
                    Some(c) => {
                        let now = volume::query(c).map_err(|e| format!("{}: {e}", v.root))?;
                        if now.serial != v.serial {
                            return Err(format!("{} is a different drive now", v.root));
                        }
                        now
                    }
                    None => v,
                };
                let mut con = db::open(&path)?;
                let mut show = |p: &scan::Progress| {
                    if let Ok(mut g) = progress.lock() {
                        g.clone_from(p);
                    }
                };
                let s = scan::scan(
                    &mut con,
                    &v,
                    Some(&name),
                    Some(note.trim()),
                    target,
                    &stop,
                    &mut show,
                )
                .map_err(|e| format!("Scan of {} not saved: {e}", v.root))?;
                let c = &s.counts;
                Ok(format!(
                    "{} \"{}\": {} files, {} folders, {} in {}{}",
                    if s.updated { "Updated" } else { "Added" },
                    s.name,
                    commas(c.files),
                    commas(c.dirs),
                    human(c.bytes),
                    duration(s.took),
                    if c.errors > 0 {
                        format!("; {} items could not be read", c.errors)
                    } else {
                        String::new()
                    }
                ))
            },
        ));
    }

    pub fn start_remove(&mut self, d: &Drive) {
        let (path, id, name) = (self.db_path.clone(), d.id, d.name.clone());
        self.notice = None;
        self.task = Some(Task::start(
            format!("Removing \"{name}\""),
            self.ctx.clone(),
            None,
            0,
            move |_| {
                db::remove(&mut db::open(&path)?, id)?;
                Ok(format!("Removed \"{name}\" from the catalog"))
            },
        ));
    }

    fn start_export(&mut self, d: &Drive) {
        let safe: String = d
            .name
            .chars()
            .map(|c| if "<>:\"/\\|?*".contains(c) { '_' } else { c })
            .collect();
        let Some(file) = rfd::FileDialog::new()
            .set_title("Export file list")
            .set_file_name(format!("{safe}.csv"))
            .add_filter("CSV (Excel)", &["csv"])
            .save_file()
        else {
            return;
        };
        let (path, id) = (self.db_path.clone(), d.id);
        self.notice = None;
        self.task = Some(Task::start(
            format!("Exporting \"{}\"", d.name),
            self.ctx.clone(),
            None,
            0,
            move |_| {
                let n = db::export(&db::open(&path)?, id, &file, true)?;
                Ok(format!(
                    "Exported {} files to {}",
                    commas(n),
                    file.display()
                ))
            },
        ));
    }

    fn sort_hits(&mut self) {
        self.hit_sel = None;
        let Some((col, up)) = self.sort else { return };
        match col {
            Col::Name => self.hits.sort_by_cached_key(|h| h.name.to_lowercase()),
            Col::Folder => self.hits.sort_by_cached_key(|h| h.folder.to_lowercase()),
            Col::Drive => self.hits.sort_by_cached_key(|h| h.drive.to_lowercase()),
            Col::Size => self.hits.sort_by_key(|h| h.size),
            Col::Date => self
                .hits
                .sort_by(|a, b| a.mtime.unwrap_or(0.0).total_cmp(&b.mtime.unwrap_or(0.0))),
        }
        if !up {
            self.hits.reverse();
        }
    }

    pub fn sort_by(&mut self, col: Col) {
        // Sizes and dates start with the largest / newest.
        let first = !matches!(col, Col::Size | Col::Date);
        self.sort = Some(match self.sort {
            Some((c, up)) if c == col => (col, !up),
            _ => (col, first),
        });
        self.sort_hits();
    }

    fn update(&mut self) {
        while let Ok(v) = self.volumes_rx.try_recv() {
            self.volumes = v;
        }
        if let Some(r) = self.task.as_ref().and_then(Task::poll) {
            self.task = None;
            self.notice = Some(r);
            self.reload();
        }
        let want = self.wanted();
        if want != self.asked {
            let pause = Duration::from_millis(250);
            let waited = self.typed_at.elapsed();
            if want.0 == self.asked.0 || waited >= pause {
                self.asked = want.clone();
                if want.0.is_empty() {
                    self.search.cancel();
                    self.hits.clear();
                    self.more = false;
                } else {
                    self.search
                        .run(move |c| db::find(c, &want.0, want.1, want.2, MAX_HITS));
                }
            } else {
                self.ctx.request_repaint_after(pause - waited);
            }
        }
        match self.search.poll() {
            Some(Ok((hits, more))) => {
                (self.hits, self.more) = (hits, more);
                self.sort_hits();
            }
            Some(Err(e)) => self.notice = Some(Err(e)),
            None => {}
        }
        match self.browse.poll() {
            Some(Ok(l)) => {
                if let Some(n) = self.reveal.take() {
                    self.item_sel = l.items.iter().position(|i| !i.is_dir && i.name == n);
                    self.scroll_to = self.item_sel;
                } else {
                    self.scroll_to = (!l.items.is_empty()).then_some(0);
                }
                self.listing = Some(l);
            }
            Some(Err(e)) => self.notice = Some(Err(e)),
            None => {}
        }
        if self.tab == Tab::Browse
            && !self.browse.busy()
            && let Some(id) = self.selected
            && self.listing.as_ref().is_none_or(|l| l.drive_id != id)
        {
            self.open_folder(id, "");
        }
        if self.ctx.input(|i| i.viewport().close_requested()) && self.task.is_some() {
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.update();
        self.status_bar(ui);
        self.drive_panel(ui);
        egui::CentralPanel::default_margins().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Search, "Search");
                ui.selectable_value(&mut self.tab, Tab::Browse, "Browse folders");
            });
            ui.separator();
            match self.tab {
                Tab::Search => self.search_ui(ui),
                Tab::Browse => self.browse_ui(ui),
            }
        });
        self.dialogs();
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.add_space(2.0);
            if let Some(t) = &self.task {
                let p = t.progress.lock().map(|g| g.clone()).unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(&t.title);
                    if let Some(c) = &t.cancel {
                        if t.expect > 0 {
                            let part = (p.bytes as f32 / t.expect as f32).min(0.99);
                            ui.add(
                                egui::ProgressBar::new(part)
                                    .desired_width(160.0)
                                    .show_percentage(),
                            )
                            .on_hover_text("Estimated from the space in use on the drive");
                        }
                        ui.label(format!(
                            "{} files, {} folders",
                            commas(p.files),
                            commas(p.dirs)
                        ));
                        if t.stopping() {
                            ui.label("Stopping\u{2026}");
                        } else if ui.button("Stop").clicked() {
                            c.store(true, Ordering::Relaxed);
                        }
                        ui.add(egui::Label::new(RichText::new(&p.current).weak()).truncate());
                    }
                });
                self.ctx.request_repaint_after(Duration::from_millis(200));
            } else {
                ui.horizontal(|ui| match &self.notice {
                    Some(Ok(s)) => {
                        ui.colored_label(style::good(ui.visuals()), s);
                    }
                    Some(Err(e)) => {
                        ui.colored_label(style::bad(ui.visuals()), e);
                    }
                    None => {
                        let files: i64 = self.drives.iter().map(|d| d.files).sum();
                        ui.weak(format!(
                            "{} cataloged, {} files   \u{2022}   {}   \u{2022}   {APP_NAME} {VERSION}",
                            plural(self.drives.len(), "drive"),
                            commas(files),
                            self.db_path.display()
                        ));
                    }
                });
            }
            ui.add_space(2.0);
        });
    }

    fn drive_panel(&mut self, ui: &mut egui::Ui) {
        let mut act: Option<(&str, Drive)> = None;
        egui::Panel::left("drives")
            .resizable(true)
            .default_size(290.0)
            .min_size(220.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                let scan = egui::Button::new(RichText::new("Scan a drive\u{2026}").strong())
                    .min_size(egui::vec2(ui.available_width(), 30.0));
                if ui.add_enabled(self.task.is_none(), scan).clicked() {
                    self.open_scan_form();
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.drives.is_empty() {
                            ui.weak("Nothing cataloged yet. Plug in a drive and scan it.");
                            return;
                        }
                        let all = format!("All drives ({})", self.drives.len());
                        if card(ui, self.selected.is_none(), |ui| {
                            ui.strong(all);
                        })
                        .clicked()
                        {
                            self.selected = None;
                        }
                        let mut pick = None;
                        for d in &self.drives {
                            let at = self.mounted(d);
                            let r = card(ui, self.selected == Some(d.id), |ui| {
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::Label::new(RichText::new(&d.name).strong())
                                            .truncate(),
                                    );
                                    if let Some(v) = at {
                                        let c = style::good(ui.visuals());
                                        ui.colored_label(c, format!("plugged in as {}:", v.letter));
                                    }
                                });
                                ui.small(format!(
                                    "{} files   \u{2022}   {}, {} free",
                                    commas(d.files),
                                    human(d.total),
                                    human(d.free)
                                ));
                                ui.small(format!("Scanned {}", d.scanned_at));
                                if !d.note.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(&d.note).small()).wrap());
                                }
                            });
                            if r.clicked() {
                                pick = Some(d.id);
                            }
                            r.clone().on_hover_ui(|ui| {
                                let or = |s: &str| {
                                    if s.is_empty() {
                                        "unknown".to_string()
                                    } else {
                                        s.to_string()
                                    }
                                };
                                ui.label(format!("Disk: {}", or(&d.disk_model)));
                                ui.label(format!("Serial number: {}", or(&d.disk_serial)));
                                ui.label(format!("Volume label: {} ({})", or(&d.label), d.fs));
                                ui.label("Right-click for more");
                            });
                            r.context_menu(|ui| {
                                let free = self.task.is_none();
                                for (label, on) in [
                                    ("Browse", true),
                                    ("Rename or edit note\u{2026}", free),
                                    ("Rescan\u{2026}", free && at.is_some()),
                                    ("Export to CSV\u{2026}", free),
                                    ("Unreadable items\u{2026}", d.errors > 0),
                                    ("Remove from catalog\u{2026}", free),
                                ] {
                                    if ui.add_enabled(on, egui::Button::new(label)).clicked() {
                                        act = Some((label, d.clone()));
                                        ui.close();
                                    }
                                }
                            });
                        }
                        if pick.is_some() {
                            self.selected = pick;
                        }
                    });
            });
        let Some((what, d)) = act else { return };
        match what.split([' ', '\u{2026}']).next().unwrap_or("") {
            "Browse" => {
                self.selected = Some(d.id);
                self.tab = Tab::Browse;
            }
            "Rename" => {
                self.edit_form = Some(EditForm {
                    id: d.id,
                    name: d.name,
                    note: d.note,
                })
            }
            "Rescan" => {
                if let Some(v) = self.mounted(&d).cloned() {
                    self.open_scan_form();
                    self.choose_volume(v);
                    if let Some(f) = &mut self.scan_form {
                        f.target = Target::Update(d.id);
                        (f.name, f.note) = (d.name, d.note);
                    }
                }
            }
            "Export" => self.start_export(&d),
            "Unreadable" => match db::scan_errors(&self.con, d.id) {
                Ok(v) => self.unreadable = Some((d.name, v)),
                Err(e) => self.notice = Some(Err(e)),
            },
            _ => self.confirm_remove = Some(d),
        }
    }

    fn search_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .id_salt("search")
                    .hint_text("Part of a name; *.zip and 2019\\*.jpg work too")
                    .desired_width((ui.available_width() - 90.0).max(120.0)),
            );
            if r.changed() {
                self.typed_at = Instant::now();
            }
            // Ready to type at start, and Ctrl+F from anywhere.
            let find = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F));
            if find || (self.ctx.cumulative_frame_nr() < 3) {
                r.request_focus();
            }
            if self.search.busy() {
                ui.spinner();
            } else if !self.query.is_empty() && ui.button("Clear").clicked() {
                self.query.clear();
                r.request_focus();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Search in:");
            for (k, t) in [
                (Kind::Both, "Files and folders"),
                (Kind::Files, "File names"),
                (Kind::Folders, "Folder names"),
            ] {
                ui.radio_value(&mut self.kind, k, t);
            }
        });
        let place = match self.selected.and_then(|id| self.drive(id)) {
            Some(d) => format!("on \"{}\"", d.name),
            None => "on all drives".into(),
        };
        if self.query.trim().is_empty() {
            ui.weak(format!(
                "Searching {place}. Pick a drive on the left to narrow it."
            ));
            return;
        }
        let n = self.hits.len();
        ui.weak(if self.search.busy() || self.asked.0 != self.query.trim() {
            format!("Searching {place}\u{2026}")
        } else if self.more {
            format!(
                "First {} matches {place}; type more to narrow it",
                commas(n as i64)
            )
        } else if n == 1 {
            format!("1 match {place}")
        } else {
            format!("{} matches {place}", commas(n as i64))
        });
        if n == 0 {
            return;
        }
        let mut sort = None;
        let mut act = None;
        let mut sel = self.hit_sel;
        table(ui, "hits")
            .column(Column::initial(250.0).at_least(80.0).clip(true))
            .column(Column::initial(260.0).at_least(80.0).clip(true))
            .column(Column::initial(100.0).at_least(50.0).clip(true))
            .column(Column::initial(80.0).at_least(60.0))
            .column(Column::remainder().at_least(125.0))
            .header(24.0, |mut h| {
                for (c, t) in [
                    (Col::Name, "Name"),
                    (Col::Folder, "Folder"),
                    (Col::Drive, "Drive"),
                    (Col::Size, "Size"),
                    (Col::Date, "Modified"),
                ] {
                    h.col(|ui| {
                        let on = self.sort.filter(|s| s.0 == c);
                        if header(ui, t, on.map(|s| s.1)) {
                            sort = Some(c);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(23.0, n, |mut row| {
                    let i = row.index();
                    let h = &self.hits[i];
                    row.set_selected(sel == Some(i));
                    row.col(|ui| {
                        let t = RichText::new(&h.name);
                        let c = style::folder(ui.visuals());
                        cell(ui, if h.is_dir { t.color(c).strong() } else { t });
                    });
                    row.col(|ui| cell(ui, RichText::new(&h.folder)));
                    row.col(|ui| cell(ui, RichText::new(&h.drive)));
                    row.col(|ui| {
                        let t = if h.is_dir {
                            "Folder".into()
                        } else {
                            human(h.size)
                        };
                        cell(ui, RichText::new(t));
                    });
                    row.col(|ui| cell(ui, RichText::new(when(h.mtime))));
                    let r = row.response();
                    if r.clicked() || r.secondary_clicked() {
                        sel = Some(i);
                    }
                    if r.double_clicked() {
                        act = Some(("Show", i));
                    }
                    let here = self.drive(h.drive_id).and_then(|d| self.mounted(d));
                    r.context_menu(|ui| {
                        if ui.button("Show in folder browser").clicked() {
                            act = Some(("Show", i));
                            ui.close();
                        }
                        let open = egui::Button::new("Open in Explorer");
                        if ui
                            .add_enabled(here.is_some(), open)
                            .on_disabled_hover_text("This drive is not plugged in")
                            .clicked()
                        {
                            act = Some(("Explorer", i));
                            ui.close();
                        }
                        if ui.button("Copy path").clicked() {
                            act = Some(("Copy", i));
                            ui.close();
                        }
                    });
                });
            });
        self.hit_sel = sel;
        if let Some(c) = sort {
            self.sort_by(c);
        }
        if let Some((what, i)) = act {
            let h = self.hits[i].clone();
            match what {
                "Show" => self.show_hit(&h),
                "Explorer" => self.explorer(h.drive_id, &db::join(&h.folder, &h.name)),
                _ => self.ctx.copy_text(db::join(&h.folder, &h.name)),
            }
        }
    }

    fn browse_ui(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &self.listing else {
            if self.browse.busy() {
                ui.spinner();
            } else {
                ui.weak("Pick a drive on the left to look through its folders.");
            }
            return;
        };
        let id = l.drive_id;
        let mut go: Option<String> = None;
        ui.horizontal_wrapped(|ui| {
            let up = ui.add_enabled(!l.path.is_empty(), egui::Button::new("Up"));
            let back = !l.path.is_empty()
                && ui.memory(|m| m.focused().is_none())
                && ui.input(|i| i.key_pressed(egui::Key::Backspace));
            if up.clicked() || back {
                go = Some(l.path.rsplit_once('\\').map_or("", |x| x.0).to_string());
            }
            let top = self.drive(id).map_or("Drive", |d| d.name.as_str());
            if ui.link(RichText::new(top).strong()).clicked() {
                go = Some(String::new());
            }
            let mut end = 0;
            for part in l.path.split('\\').filter(|p| !p.is_empty()) {
                ui.weak("\\");
                end += part.len();
                if ui.link(part).clicked() {
                    go = Some(l.path[..end].to_string());
                }
                end += 1;
            }
            if self.browse.busy() {
                ui.spinner();
            }
        });
        let files = l.items.iter().filter(|i| !i.is_dir);
        let (n, bytes) = files.fold((0usize, 0i64), |a, i| (a.0 + 1, a.1 + i.size));
        ui.weak(format!(
            "{}, {} ({})",
            plural(l.items.len() - n, "folder"),
            plural(n, "file"),
            human(bytes)
        ));
        let here = self.drive(id).and_then(|d| self.mounted(d)).is_some();
        let mut act = None;
        let mut sel = self.item_sel;
        let mut t = table(ui, "items");
        if let Some(i) = self.scroll_to.take() {
            t = t.scroll_to_row(i, Some(if i == 0 { Align::TOP } else { Align::Center }));
        }
        t.column(Column::initial(460.0).at_least(120.0).clip(true))
            .column(Column::initial(90.0).at_least(60.0))
            .column(Column::remainder().at_least(125.0))
            .header(24.0, |mut h| {
                for t in ["Name", "Size", "Modified"] {
                    h.col(|ui| {
                        ui.strong(t);
                    });
                }
            })
            .body(|body| {
                body.rows(23.0, l.items.len(), |mut row| {
                    let i = row.index();
                    let it = &l.items[i];
                    row.set_selected(sel == Some(i));
                    row.col(|ui| {
                        let t = RichText::new(&it.name);
                        let c = style::folder(ui.visuals());
                        cell(ui, if it.is_dir { t.color(c).strong() } else { t });
                    });
                    row.col(|ui| {
                        let t = if it.is_dir {
                            "Folder".into()
                        } else {
                            human(it.size)
                        };
                        cell(ui, RichText::new(t));
                    });
                    row.col(|ui| cell(ui, RichText::new(when(it.mtime))));
                    let r = row.response();
                    if r.clicked() || r.secondary_clicked() {
                        sel = Some(i);
                    }
                    if r.double_clicked() && it.is_dir {
                        go = Some(db::join(&l.path, &it.name));
                    }
                    r.context_menu(|ui| {
                        if ui
                            .add_enabled(here, egui::Button::new("Open in Explorer"))
                            .on_disabled_hover_text("This drive is not plugged in")
                            .clicked()
                        {
                            act = Some((true, db::join(&l.path, &it.name)));
                            ui.close();
                        }
                        if ui.button("Copy path").clicked() {
                            act = Some((false, db::join(&l.path, &it.name)));
                            ui.close();
                        }
                    });
                });
            });
        self.item_sel = sel;
        if let Some(p) = go {
            self.open_folder(id, &p);
        }
        match act {
            Some((true, p)) => self.explorer(id, &p),
            Some((false, p)) => self.ctx.copy_text(p),
            None => {}
        }
    }

    fn explorer(&mut self, drive_id: i64, rel: &str) {
        use std::os::windows::process::CommandExt;
        let Some(root) = self
            .drive(drive_id)
            .and_then(|d| self.mounted(d))
            .map(|v| v.root.clone())
        else {
            return;
        };
        let full = format!("{root}{rel}");
        if !Path::new(&full).exists() {
            self.notice = Some(Err(format!("{full} is no longer there; rescan the drive")));
            return;
        }
        // Explorer has its own quoting rules; file names cannot contain quotes.
        let r = std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{full}\""))
            .spawn();
        if let Err(e) = r {
            self.notice = Some(Err(format!("Cannot start Explorer: {e}")));
        }
    }

    fn dialogs(&mut self) {
        let ctx = self.ctx.clone();
        if let Some(mut f) = self.scan_form.take() {
            let (mut keep, mut start, mut choose) = (true, false, None);
            let m = egui::Modal::new(egui::Id::unique("scan")).show(&ctx, |ui| {
                ui.set_width(540.0);
                ui.heading("Scan a drive");
                ui.weak(
                    "Records names, folders, sizes and dates. Nothing is written to the drive.",
                );
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .max_height(260.0)
                    .show(ui, |ui| {
                        if self.volumes.is_empty() {
                            ui.weak("Looking for drives\u{2026}");
                        }
                        for v in &self.volumes {
                            let known = self
                                .drives
                                .iter()
                                .find(|d| self.mounted(d).is_some_and(|m| m.root == v.root));
                            let on = f.volume.as_ref().is_some_and(|x| x.root == v.root);
                            let r = card(ui, on, |ui| {
                                ui.horizontal(|ui| {
                                    ui.strong(format!("{}:", v.letter));
                                    ui.label(if v.label.is_empty() {
                                        "(no label)"
                                    } else {
                                        &v.label
                                    });
                                    ui.weak(format!(
                                        "{} used of {}",
                                        human(v.total - v.free),
                                        human(v.total)
                                    ));
                                    if let Some(d) = known {
                                        let c = style::good(ui.visuals());
                                        ui.colored_label(c, format!("cataloged {}", d.scanned_at));
                                    }
                                });
                            });
                            if r.clicked() {
                                choose = Some(v.clone());
                            }
                        }
                    });
                if f.volume.is_some() {
                    ui.separator();
                    if !f.candidates.is_empty() {
                        for d in &f.candidates {
                            let t = format!("Update \"{}\", scanned {}", d.name, d.scanned_at);
                            if ui
                                .radio_value(&mut f.target, Target::Update(d.id), t)
                                .clicked()
                            {
                                (f.name, f.note) = (d.name.clone(), d.note.clone());
                            }
                        }
                        ui.radio_value(
                            &mut f.target,
                            Target::New,
                            "Add as a separate drive (for a cloned disk)",
                        );
                        ui.add_space(4.0);
                    }
                    egui::Grid::new("scan_grid").num_columns(2).show(ui, |ui| {
                        name_note(ui, &mut f.name, &mut f.note);
                    });
                }
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ready = f.volume.is_some() && self.task.is_none();
                    start = ui
                        .add_enabled(ready, egui::Button::new("Start scan"))
                        .clicked();
                    keep = !ui.button("Cancel").clicked();
                });
            });
            if start || (keep && !m.should_close()) {
                self.scan_form = Some(f);
            }
            if let Some(v) = choose {
                self.choose_volume(v);
            }
            if start {
                self.start_scan();
            }
        }
        if let Some(mut f) = self.edit_form.take() {
            let (mut keep, mut save) = (true, false);
            let m = egui::Modal::new(egui::Id::unique("edit")).show(&ctx, |ui| {
                ui.set_width(420.0);
                ui.heading("Name and note");
                ui.add_space(6.0);
                egui::Grid::new("edit_grid").num_columns(2).show(ui, |ui| {
                    name_note(ui, &mut f.name, &mut f.note);
                });
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ok = !f.name.trim().is_empty();
                    save = ui.add_enabled(ok, egui::Button::new("Save")).clicked();
                    keep = !ui.button("Cancel").clicked();
                });
            });
            if save {
                match db::rename(&self.con, f.id, f.name.trim(), f.note.trim()) {
                    Ok(()) => self.reload(),
                    Err(e) => self.notice = Some(Err(e)),
                }
            } else if keep && !m.should_close() {
                self.edit_form = Some(f);
            }
        }
        if let Some(d) = self.confirm_remove.take() {
            let text = format!(
                "Remove \"{}\" and its list of {} files from the catalog?\n\
                 The drive itself is not touched. To get the list back you would have to scan it again.",
                d.name,
                commas(d.files)
            );
            match ask(&ctx, "Remove from catalog", &text, "Remove", "Cancel") {
                Some(true) => self.start_remove(&d),
                Some(false) => {}
                None => self.confirm_remove = Some(d),
            }
        }
        if self.confirm_close {
            let what = self.task.as_ref().map(|t| t.title.clone());
            let text = format!(
                "{} is not finished.\nIf you close now, the catalog stays as it was before.",
                what.as_deref().unwrap_or("The scan")
            );
            if what.is_none() {
                self.confirm_close = false;
            } else if let Some(yes) = ask(&ctx, "Close now?", &text, "Close anyway", "Keep going") {
                self.confirm_close = false;
                if yes {
                    // Dropping the unfinished transaction leaves the old catalog in place.
                    std::process::exit(0);
                }
            }
        }
        if let Some((name, items)) = &self.unreadable {
            let mut open = true;
            let m = egui::Modal::new(egui::Id::unique("unreadable")).show(&ctx, |ui| {
                ui.set_width(640.0);
                ui.heading(format!("Items that could not be read on \"{name}\""));
                ui.add_space(6.0);
                egui::ScrollArea::both().max_height(380.0).show(ui, |ui| {
                    for (p, e) in items {
                        ui.label(p);
                        ui.small(format!("     {e}"));
                    }
                });
                ui.add_space(8.0);
                open = !ui.button("Close").clicked();
            });
            if !open || m.should_close() {
                self.unreadable = None;
            }
        }
    }
}

fn plural(n: usize, what: &str) -> String {
    format!(
        "{} {what}{}",
        commas(n as i64),
        if n == 1 { "" } else { "s" }
    )
}

fn duration(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min {} s", s / 60, s % 60)
    }
}

/// Some(true) = yes, Some(false) = no, None = still open.
fn ask(ctx: &egui::Context, title: &str, text: &str, yes: &str, no: &str) -> Option<bool> {
    let mut answer = None;
    let m = egui::Modal::new(egui::Id::unique(title)).show(ctx, |ui| {
        ui.set_width(430.0);
        ui.heading(title);
        ui.add_space(6.0);
        ui.label(text);
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button(no).clicked() {
                answer = Some(false);
            }
            if ui.button(yes).clicked() {
                answer = Some(true);
            }
        });
    });
    answer.or(m.should_close().then_some(false))
}

fn name_note(ui: &mut egui::Ui, name: &mut String, note: &mut String) {
    for (label, text, hint) in [
        ("Name", name, "What is written on the drive"),
        ("Note", note, "Where it is kept, what it is for"),
    ] {
        let l = ui.label(label);
        ui.add(
            egui::TextEdit::singleline(text)
                .hint_text(hint)
                .desired_width(330.0),
        )
        .labelled_by(l.id);
        ui.end_row();
    }
}

/// A clickable box across the full width.
fn card(ui: &mut egui::Ui, on: bool, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let v = ui.visuals();
    let (fill, line) = if on {
        (
            v.selection.bg_fill.gamma_multiply(0.45),
            v.selection.bg_fill,
        )
    } else {
        (v.faint_bg_color, v.widgets.noninteractive.bg_stroke.color)
    };
    let r = egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, line))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::symmetric(9, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            add(ui);
        })
        .response;
    r.interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn table<'a>(ui: &'a mut egui::Ui, id: &str) -> TableBuilder<'a> {
    TableBuilder::new(ui)
        .id_salt(id)
        .striped(true)
        .resizable(true)
        .sense(egui::Sense::click())
        .cell_layout(Layout::left_to_right(Align::Center))
        .auto_shrink([false, false])
}

fn cell(ui: &mut egui::Ui, t: RichText) {
    ui.add(egui::Label::new(t).truncate());
}

/// Column title that sorts when clicked; the arrow is painted (the font has no symbols).
fn header(ui: &mut egui::Ui, text: &str, up: Option<bool>) -> bool {
    let r = ui
        .add(egui::Button::new(RichText::new(text).strong()).frame(false))
        .on_hover_text("Click to sort");
    if let Some(up) = up {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::hover());
        let (c, s) = (rect.center(), if up { -1.0 } else { 1.0 });
        let color = ui.visuals().strong_text_color();
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                c + egui::vec2(-4.0, -2.5 * s),
                c + egui::vec2(4.0, -2.5 * s),
                c + egui::vec2(0.0, 2.5 * s),
            ],
            color,
            egui::Stroke::NONE,
        ));
    }
    r.clicked()
}
