//! Background threads. Each blocks on a channel, so an idle app uses no CPU.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::apps::{self, App};
use crate::icons::{self, Pixels};
use crate::index::{self, FileHit, FileIndex, Rules, Snapshot};
use crate::settings::{self, Settings};
use crate::sources::{self, Bookmark};

pub enum Event {
    Files { id: u64, hits: Vec<FileHit> },
    Apps(Vec<App>),
    Icon { key: String, pixels: Option<Pixels> },
    IndexStatus,
    Services(Vec<(String, String, bool)>),
    Bookmarks(Vec<Bookmark>),
    Contents { id: u64, hits: Vec<FileHit> },
}

/// Sends an event and wakes the UI thread.
#[derive(Clone)]
pub struct Ui {
    tx: Sender<Event>,
    hwnd: isize,
    message: u32,
}

impl Ui {
    pub fn new(hwnd: HWND, message: u32) -> (Ui, Receiver<Event>) {
        let (tx, rx) = channel();
        (Ui { tx, hwnd: hwnd.0 as isize, message }, rx)
    }

    pub fn send(&self, event: Event) {
        if self.tx.send(event).is_ok() {
            unsafe {
                let _ = PostMessageW(HWND(self.hwnd as *mut _), self.message, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn init_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        settings::log(&format!("Could not start {name}: {e}"));
    }
}

pub struct SearchRequest {
    pub id: u64,
    pub query: String,
    pub limit: usize,
    pub recent: bool,
    pub folders_only: bool,
}

pub fn search(ui: Ui, index: Arc<FileIndex>) -> Sender<SearchRequest> {
    let (tx, rx) = channel::<SearchRequest>();
    spawn("search", move || {
        while let Ok(mut request) = rx.recv() {
            // Only the newest keystroke matters.
            while let Ok(newer) = rx.try_recv() {
                request = newer;
            }
            let hits = if request.recent {
                Some(index.recent(40))
            } else {
                index.search(&request.query, request.limit, request.id)
            };
            if let Some(mut hits) = hits {
                if request.folders_only {
                    hits.retain(|h| h.is_dir);
                }
                ui.send(Event::Files { id: request.id, hits });
            }
        }
    });
    tx
}

/// Each request re-reads bookmarks only if a browser changed them.
pub fn bookmarks(ui: Ui) -> Sender<()> {
    let (tx, rx) = channel::<()>();
    spawn("bookmarks", move || {
        let mut seen = Vec::new();
        while rx.recv().is_ok() {
            while rx.try_recv().is_ok() {}
            let stamp = sources::bookmarks_stamp();
            if stamp != seen {
                seen = stamp;
                ui.send(Event::Bookmarks(sources::bookmarks()));
            }
        }
    });
    tx
}

/// Searches inside files once typing pauses.
pub fn contents(ui: Ui) -> Sender<(u64, String)> {
    let (tx, rx) = channel::<(u64, String)>();
    spawn("contents", move || {
        while let Ok(mut request) = rx.recv() {
            while let Ok(newer) = rx.recv_timeout(Duration::from_millis(250)) {
                request = newer;
            }
            let (id, text) = request;
            let hits = sources::search_contents(&text, 40).unwrap_or_else(|e| {
                settings::log(&format!("Content search failed: {e}"));
                Vec::new()
            });
            ui.send(Event::Contents { id, hits });
        }
    });
    tx
}

pub fn apps(ui: Ui) -> Sender<()> {
    let (tx, rx) = channel::<()>();
    spawn("apps", move || {
        init_com();
        while rx.recv().is_ok() {
            while rx.try_recv().is_ok() {}
            let found = apps::scan();
            if !found.is_empty() {
                settings::write_json("apps.json", &found);
                ui.send(Event::Apps(found));
            }
        }
    });
    tx
}

pub fn icons(ui: Ui) -> Sender<(String, String)> {
    let (tx, rx) = channel::<(String, String)>();
    spawn("icons", move || {
        init_com();
        while let Ok((key, source)) = rx.recv() {
            ui.send(Event::Icon { pixels: icons::extract(&source), key });
        }
    });
    tx
}

fn rules(s: &Settings) -> Rules {
    let system_root = format!("{}\\", std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into())).to_lowercase();
    let profile = std::env::var("USERPROFILE").unwrap_or_default().to_lowercase();
    let mut preferred: Vec<String> = ["desktop", "documents", "downloads", "pictures"]
        .iter()
        .map(|f| format!("{profile}\\{f}\\"))
        .collect();
    if let Ok(one) = std::env::var("OneDrive") {
        preferred.push(format!("{}\\", one.to_lowercase()));
    }
    preferred.extend(s.index_roots.iter().map(|r| format!("{}\\", r.trim_end_matches('\\').to_lowercase())));
    Rules {
        excluded: s.excluded_folders.iter().map(|f| f.to_lowercase()).collect(),
        system_root_excluded: ["windows", "program files", "program files (x86)", "programdata", "recovery", "perflogs"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        system_root,
        index_dot_folders: s.index_dot_folders,
        preferred,
    }
}

fn roots(s: &Settings) -> Vec<String> {
    if s.index_roots.is_empty() {
        index::drive_roots(s.index_removable_drives, s.index_network_drives)
    } else {
        s.index_roots.iter().filter(|r| std::path::Path::new(r).is_dir()).cloned().collect()
    }
}

pub enum IndexCommand {
    /// Settings or drives changed, or the user asked.
    Rebuild(Box<Settings>),
}

fn start_watchers(roots: &[String], rules: &Arc<Rules>, index: &Arc<FileIndex>) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    for root in roots {
        let (root, rules, index, stop) = (format!("{}\\", root.trim_end_matches('\\')), rules.clone(), index.clone(), stop.clone());
        spawn("watch", move || index::watch(&root, &rules, &index, &stop));
    }
    stop
}

/// Loads the cached index, refreshes it quietly and keeps it fresh.
pub fn indexer(ui: Ui, index: Arc<FileIndex>, initial: Settings) -> Sender<IndexCommand> {
    let (tx, rx) = channel::<IndexCommand>();
    spawn("index", move || {
        let cache = settings::data_dir().join("index.bin");
        let mut current = initial;
        let cached = Snapshot::load(&cache);
        let had_cache = cached.is_some();
        if let Some(snapshot) = cached {
            index.replace(snapshot);
            ui.send(Event::IndexStatus);
        }
        let mut stop: Option<Arc<AtomicBool>> = None;
        let mut watched: Vec<String> = Vec::new();
        // With a cache we can wait for sign-in to settle before crawling.
        let mut wait = Duration::from_secs(if had_cache { 90 } else { 0 });
        let mut forced = !had_cache;
        let mut built = Instant::now();
        let mut first = true;
        // Watch right away: changes made before the first refresh must not be missed.
        if had_cache {
            watched = roots(&current);
            stop = Some(start_watchers(&watched, &Arc::new(rules(&current)), &index));
        }

        loop {
            match rx.recv_timeout(wait) {
                Ok(IndexCommand::Rebuild(s)) => {
                    current = *s;
                    forced = true;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            wait = Duration::from_secs(300);
            let stale = built.elapsed() > Duration::from_secs(24 * 3600);
            let dirty = index.dirty.load(Ordering::SeqCst) && built.elapsed() > Duration::from_secs(15 * 60);
            if !(first || forced || stale || dirty) {
                continue;
            }
            let rules = Arc::new(rules(&current));
            let found = roots(&current);
            if found != watched || forced {
                if let Some(old) = stop.take() {
                    old.store(true, Ordering::SeqCst);
                }
                stop = Some(start_watchers(&found, &rules, &index));
                watched = found.clone();
            }
            index.building.store(true, Ordering::SeqCst);
            index.dirty.store(false, Ordering::SeqCst);
            ui.send(Event::IndexStatus);
            // Background mode lowers CPU and disk priority so refreshes are not felt.
            let quiet = had_cache || !first;
            unsafe {
                let thread = GetCurrentThread();
                let _ = SetThreadPriority(thread, if quiet { THREAD_MODE_BACKGROUND_BEGIN } else { THREAD_PRIORITY_BELOW_NORMAL });
                let started = Instant::now();
                let snapshot = index::crawl(&found, &rules);
                settings::log(&format!("Indexed {} items on {} in {} ms", snapshot.len(), found.join(" "), started.elapsed().as_millis()));
                if let Err(e) = snapshot.save(&cache) {
                    settings::log(&format!("Could not cache the index: {e}"));
                }
                index.replace(snapshot);
                let _ = SetThreadPriority(thread, if quiet { THREAD_MODE_BACKGROUND_END } else { THREAD_PRIORITY_NORMAL });
            }
            index.building.store(false, Ordering::SeqCst);
            built = Instant::now();
            first = false;
            forced = false;
            ui.send(Event::IndexStatus);
        }
    });
    tx
}

pub fn services(ui: Ui) {
    spawn("services", move || ui.send(Event::Services(crate::actions::services())));
}
