//! Background threads: queries, one long task at a time, and the list of plugged-in drives.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use drivecat::db::{self, Res};
use drivecat::scan::Progress;
use drivecat::volume::{self, Volume};
use eframe::egui;
use rusqlite::{Connection, InterruptHandle};

type Job<T> = Box<dyn FnOnce(&Connection) -> Res<T> + Send>;

/// Runs queries on its own connection; a new query interrupts the one before it.
pub struct Query<T> {
    tx: Sender<(u64, Job<T>)>,
    rx: Receiver<(u64, Res<T>)>,
    stop: InterruptHandle,
    sent: u64,
    done: u64,
}

impl<T: Send + 'static> Query<T> {
    pub fn new(db: &Path, ctx: egui::Context) -> Res<Self> {
        let con = db::open(db)?;
        let stop = con.get_interrupt_handle();
        let (tx, jobs) = channel::<(u64, Job<T>)>();
        let (out, rx) = channel();
        std::thread::spawn(move || {
            while let Ok(mut job) = jobs.recv() {
                while let Ok(newer) = jobs.try_recv() {
                    job = newer;
                }
                if out.send((job.0, job.1(&con))).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Ok(Self {
            tx,
            rx,
            stop,
            sent: 0,
            done: 0,
        })
    }

    pub fn run(&mut self, job: impl FnOnce(&Connection) -> Res<T> + Send + 'static) {
        self.sent += 1;
        self.stop.interrupt();
        let _ = self.tx.send((self.sent, Box::new(job)));
    }

    /// Forget whatever is running.
    pub fn cancel(&mut self) {
        self.sent += 1;
        self.done = self.sent;
        self.stop.interrupt();
    }

    pub fn busy(&self) -> bool {
        self.done != self.sent
    }

    /// The answer to the latest query, once.
    pub fn poll(&mut self) -> Option<Res<T>> {
        let mut r = None;
        while let Ok((n, v)) = self.rx.try_recv() {
            if n == self.sent {
                self.done = n;
                r = Some(v);
            }
        }
        r
    }
}

/// A scan, removal or export. Only one runs at a time.
pub struct Task {
    pub title: String,
    pub progress: Arc<Mutex<Progress>>,
    pub cancel: Option<Arc<AtomicBool>>,
    /// Bytes in use on the drive being scanned, for the progress bar.
    pub expect: i64,
    rx: Receiver<Res<String>>,
}

impl Task {
    pub fn start(
        title: String,
        ctx: egui::Context,
        cancel: Option<Arc<AtomicBool>>,
        expect: i64,
        f: impl FnOnce(&Mutex<Progress>) -> Res<String> + Send + 'static,
    ) -> Self {
        let progress = Arc::new(Mutex::new(Progress::default()));
        let (tx, rx) = channel();
        let p = progress.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f(&p));
            ctx.request_repaint();
        });
        Self {
            title,
            progress,
            cancel,
            expect,
            rx,
        }
    }

    pub fn stopping(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
    }

    pub fn poll(&self) -> Option<Res<String>> {
        use std::sync::mpsc::TryRecvError::*;
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(Empty) => None,
            Err(Disconnected) => Some(Err(format!("{} ended unexpectedly", self.title))),
        }
    }
}

/// Reports the plugged-in drives at start and whenever a drive letter comes or goes.
/// Watching the letters does not wake sleeping disks.
pub fn watch_volumes(ctx: egui::Context) -> Receiver<Vec<Volume>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut last = 0;
        loop {
            let mask = volume::drive_mask();
            if mask != last {
                last = mask;
                if tx.send(volume::all()).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    rx
}
