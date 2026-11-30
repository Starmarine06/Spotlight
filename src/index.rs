//! Compact in-memory index of files and folders on every drive.
//!
//! Each entry is 16 bytes plus its name; paths are rebuilt from the parent chain only for results. The index is
//! cached on disk so a restart does not need a crawl, and kept current by one change watcher per drive.

use std::collections::{BinaryHeap, HashMap, HashSet};
use std::cmp::Reverse;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Storage::FileSystem::*;

pub const MAX_ENTRIES: usize = 3_000_000;
const NONE: u32 = u32::MAX;
const F_DIR: u8 = 1;
const F_PREFERRED: u8 = 2;
const CACHE_MAGIC: &[u8; 8] = b"BSIDX001";

#[repr(C)]
#[derive(Clone, Copy)]
struct Entry {
    off: u32,
    parent: u32,
    mtime: u32,
    len: u16,
    flags: u8,
    depth: u8,
}

#[derive(Default)]
pub struct Snapshot {
    entries: Vec<Entry>,
    names: String,
}

#[derive(Debug, Clone)]
pub struct FileHit {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub mtime: u32,
    pub score: i32,
}

#[derive(Clone, Default)]
pub struct Rules {
    /// Folder names (lowercase) never descended into.
    pub excluded: HashSet<String>,
    /// Folders skipped only directly under the Windows drive root.
    pub system_root_excluded: HashSet<String>,
    /// Lowercased "c:\" of the Windows drive.
    pub system_root: String,
    pub index_dot_folders: bool,
    /// Lowercased folders whose contents rank higher.
    pub preferred: Vec<String>,
}

impl Rules {
    fn skip_dir(&self, name: &str, parent_path: &str) -> bool {
        if !self.index_dot_folders && name.len() > 1 && name.starts_with('.') {
            return true;
        }
        let lower = name.to_lowercase();
        self.excluded.contains(&lower)
            || (parent_path.len() <= 3
                && parent_path.to_lowercase() == self.system_root
                && self.system_root_excluded.contains(&lower))
    }

    /// True when any folder on the way to `path` is excluded (used for change notifications).
    pub fn excluded_path(&self, path: &str) -> bool {
        let lower = path.to_lowercase();
        let parts: Vec<&str> = lower.split('\\').collect();
        let on_system = lower.starts_with(&self.system_root);
        parts.iter().enumerate().skip(1).take(parts.len().saturating_sub(2)).any(|(i, p)| {
            self.excluded.contains(*p)
                || (!self.index_dot_folders && p.len() > 1 && p.starts_with('.'))
                || (i == 1 && on_system && self.system_root_excluded.contains(*p))
        })
    }
}

#[derive(Default)]
struct Delta {
    added: HashMap<String, (String, bool, u32)>, // lowercase path -> (path, is_dir, mtime)
    removed: HashSet<String>,                    // lowercase path
}

pub struct FileIndex {
    snapshot: RwLock<Arc<Snapshot>>,
    delta: Mutex<Delta>,
    pub dirty: AtomicBool,
    pub ready: AtomicBool,
    pub building: AtomicBool,
    pub generation: AtomicU64,
}

impl Default for FileIndex {
    fn default() -> Self {
        Self {
            snapshot: RwLock::new(Arc::new(Snapshot::default())),
            delta: Mutex::new(Delta::default()),
            dirty: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            building: AtomicBool::new(false),
            generation: AtomicU64::new(0),
        }
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn filetime_to_unix(ft: FILETIME) -> u32 {
    let t = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    (t / 10_000_000).saturating_sub(11_644_473_600).min(u32::MAX as u64) as u32
}

pub fn now_unix() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as u32)
}

/// Drive roots such as "C:\" for fixed drives, plus removable / network drives when asked for.
pub fn drive_roots(removable: bool, network: bool) -> Vec<String> {
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    const DRIVE_RAMDISK: u32 = 6;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", (b'A' + i) as char))
        .filter(|root| {
            let w = wide(root);
            match unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) } {
                DRIVE_FIXED | DRIVE_RAMDISK => true,
                DRIVE_REMOVABLE => removable,
                DRIVE_REMOTE => network,
                _ => false,
            }
        })
        .collect()
}

struct Builder<'a> {
    snap: Snapshot,
    rules: &'a Rules,
}

impl Builder<'_> {
    fn push(&mut self, name: &str, parent: u32, flags: u8, depth: u8, mtime: u32) -> u32 {
        let off = self.snap.names.len() as u32;
        self.snap.names.push_str(name);
        let len = name.len().min(u16::MAX as usize) as u16;
        self.snap.entries.push(Entry { off, parent, mtime, len, flags, depth });
        (self.snap.entries.len() - 1) as u32
    }

    fn crawl(&mut self, root: &str) {
        let trimmed = root.trim_end_matches('\\');
        let root_index = self.push(trimmed, NONE, F_DIR, 0, 0);
        let mut stack: Vec<(u32, String, u8, bool)> = vec![(root_index, format!("{trimmed}\\"), 0, false)];

        while let Some((parent, dir, depth, preferred)) = stack.pop() {
            if self.snap.entries.len() >= MAX_ENTRIES {
                return;
            }
            // \\?\ lets deep trees past MAX_PATH be enumerated.
            let pattern = wide(&format!("{}{}*", if dir.starts_with("\\\\") { "" } else { "\\\\?\\" }, dir));
            let mut data = WIN32_FIND_DATAW::default();
            let handle = unsafe {
                FindFirstFileExW(
                    PCWSTR(pattern.as_ptr()),
                    FindExInfoBasic,
                    &mut data as *mut _ as *mut _,
                    FindExSearchNameMatch,
                    None,
                    FIND_FIRST_EX_LARGE_FETCH,
                )
            };
            let Ok(handle) = handle else { continue };
            loop {
                self.visit(&data, parent, &dir, depth, preferred, &mut stack);
                if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
                    break;
                }
            }
            unsafe {
                let _ = FindClose(handle);
            }
        }
    }

    fn visit(
        &mut self,
        data: &WIN32_FIND_DATAW,
        parent: u32,
        dir: &str,
        depth: u8,
        preferred: bool,
        stack: &mut Vec<(u32, String, u8, bool)>,
    ) {
        let n = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
        let name = String::from_utf16_lossy(&data.cFileName[..n]);
        if name == "." || name == ".." || name.is_empty() {
            return;
        }
        let attrs = data.dwFileAttributes;
        if attrs & FILE_ATTRIBUTE_SYSTEM.0 != 0 && attrs & FILE_ATTRIBUTE_HIDDEN.0 != 0 {
            return;
        }
        let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        // Junctions and symlinks lead to loops and duplicates. Cloud placeholders (OneDrive) are kept.
        const MOUNT_POINT: u32 = 0xA000_0003;
        const SYMLINK: u32 = 0xA000_000C;
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && matches!(data.dwReserved0, MOUNT_POINT | SYMLINK) {
            return;
        }
        if is_dir && self.rules.skip_dir(&name, dir) {
            return;
        }
        let child_path = is_dir.then(|| format!("{dir}{name}\\"));
        let child_preferred = preferred
            || child_path
                .as_ref()
                .is_some_and(|p| self.rules.preferred.iter().any(|x| p.to_lowercase() == *x));
        let flags = if is_dir { F_DIR } else { 0 } | if preferred { F_PREFERRED } else { 0 };
        let depth = depth.saturating_add(1);
        let index = self.push(&name, parent, flags, depth, filetime_to_unix(data.ftLastWriteTime));
        if let Some(path) = child_path {
            stack.push((index, path, depth, child_preferred));
        }
    }
}

pub fn crawl(roots: &[String], rules: &Rules) -> Snapshot {
    let mut b = Builder { snap: Snapshot::default(), rules };
    for root in roots {
        b.crawl(root);
    }
    b.snap.entries.shrink_to_fit();
    b.snap.names.shrink_to_fit();
    b.snap
}

impl Snapshot {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    fn name(&self, e: &Entry) -> &str {
        &self.names[e.off as usize..e.off as usize + e.len as usize]
    }

    fn path(&self, index: usize) -> String {
        let mut parts = Vec::new();
        let mut i = index as u32;
        while i != NONE {
            let e = &self.entries[i as usize];
            parts.push(self.name(e));
            i = e.parent;
        }
        parts.reverse();
        if parts.len() == 1 {
            return format!("{}\\", parts[0]);
        }
        parts.join("\\")
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("tmp");
        let mut w = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        w.write_all(CACHE_MAGIC)?;
        w.write_all(&(self.entries.len() as u64).to_le_bytes())?;
        w.write_all(&(self.names.len() as u64).to_le_bytes())?;
        for e in &self.entries {
            w.write_all(&e.off.to_le_bytes())?;
            w.write_all(&e.parent.to_le_bytes())?;
            w.write_all(&e.mtime.to_le_bytes())?;
            w.write_all(&e.len.to_le_bytes())?;
            w.write_all(&[e.flags, e.depth])?;
        }
        w.write_all(self.names.as_bytes())?;
        w.flush()?;
        drop(w);
        std::fs::rename(tmp, path)
    }

    /// Returns None for a missing, truncated or inconsistent cache.
    pub fn load(path: &Path) -> Option<Snapshot> {
        let mut r = std::io::BufReader::new(std::fs::File::open(path).ok()?);
        let mut head = [0u8; 24];
        r.read_exact(&mut head).ok()?;
        if &head[..8] != CACHE_MAGIC {
            return None;
        }
        let count = u64::from_le_bytes(head[8..16].try_into().ok()?) as usize;
        let names_len = u64::from_le_bytes(head[16..24].try_into().ok()?) as usize;
        if count > MAX_ENTRIES + 64 || names_len > 400_000_000 {
            return None;
        }
        let mut entries = Vec::with_capacity(count);
        let mut rec = [0u8; 16];
        for i in 0..count {
            r.read_exact(&mut rec).ok()?;
            let u = |a: usize| u32::from_le_bytes([rec[a], rec[a + 1], rec[a + 2], rec[a + 3]]);
            let e = Entry {
                off: u(0),
                parent: u(4),
                mtime: u(8),
                len: u16::from_le_bytes([rec[12], rec[13]]),
                flags: rec[14],
                depth: rec[15],
            };
            // A parent always precedes its children, which also rules out cycles.
            if e.off as usize + e.len as usize > names_len || (e.parent != NONE && e.parent as usize >= i) {
                return None;
            }
            entries.push(e);
        }
        let mut names = vec![0u8; names_len];
        r.read_exact(&mut names).ok()?;
        let names = String::from_utf8(names).ok()?;
        if entries.iter().any(|e| names.get(e.off as usize..e.off as usize + e.len as usize).is_none()) {
            return None;
        }
        Some(Snapshot { entries, names })
    }
}

// ------------------------------------------------------------------ query

#[derive(Default)]
struct Query {
    tokens: Vec<String>,
    ext: Option<String>,
    folders: Option<bool>,
}

fn parse(query: &str) -> Query {
    let mut q = Query::default();
    for raw in query.split_whitespace() {
        let lower = raw.to_lowercase();
        if let Some(ext) = lower.strip_prefix("ext:").filter(|e| !e.is_empty()) {
            q.ext = Some(format!(".{}", ext.trim_start_matches('.')));
        } else if lower == "type:folder" || lower == "folder:" {
            q.folders = Some(true);
        } else if lower == "type:file" {
            q.folders = Some(false);
        } else {
            q.tokens.push(lower);
        }
    }
    // The longest token is the most selective, so check it first.
    q.tokens.sort_by_key(|t| Reverse(t.len()));
    q
}

/// Case-insensitive find of an already lowercased needle. ASCII needles never allocate.
fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    if !needle.is_ascii() {
        return hay.to_lowercase().find(needle);
    }
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    let first = n[0];
    let upper = first.to_ascii_uppercase();
    (0..=h.len() - n.len())
        .find(|&i| (h[i] == first || h[i] == upper) && h[i..i + n.len()].eq_ignore_ascii_case(n))
}

fn ends_with_ci(name: &str, suffix: &str) -> bool {
    let (h, s) = (name.as_bytes(), suffix.as_bytes());
    h.len() >= s.len() && h[h.len() - s.len()..].eq_ignore_ascii_case(s)
}

fn is_subsequence(query: &str, text: &str) -> bool {
    let mut q = query.chars();
    let mut want = q.next();
    for c in text.chars() {
        match want {
            Some(w) if c.to_lowercase().next() == Some(w) => want = q.next(),
            Some(_) => {}
            None => break,
        }
    }
    want.is_none()
}

fn recency(mtime: u32, now: u32) -> i32 {
    match now.saturating_sub(mtime) / 86_400 {
        0 => 220,
        1..=6 => 160,
        7..=29 => 90,
        30..=179 => 30,
        _ => 0,
    }
}

const NOISY: [&str; 18] = [
    "dll", "sys", "tmp", "log", "map", "pdb", "obj", "lock", "cache", "dat", "bin", "mui", "manifest", "etl", "pyc",
    "class", "lib", "pack",
];
const DOCUMENTS: [&str; 22] = [
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv", "rtf", "odt", "png", "jpg", "jpeg",
    "gif", "webp", "mp3", "mp4", "mkv", "zip", "psd",
];

fn ext_in(ext: &str, list: &[&str]) -> bool {
    list.iter().any(|x| x.eq_ignore_ascii_case(ext))
}

/// `ancestor_has` answers "does some parent folder name contain this token" for multi-word queries.
#[allow(clippy::too_many_arguments)]
fn score(
    name: &str,
    is_dir: bool,
    mtime: u32,
    depth: u8,
    preferred: bool,
    q: &Query,
    now: u32,
    ancestor_has: impl Fn(&str) -> bool,
) -> i32 {
    if let Some(ext) = &q.ext {
        if !ends_with_ci(name, ext) {
            return 0;
        }
    }
    if q.folders.is_some_and(|f| f != is_dir) {
        return 0;
    }
    if q.tokens.is_empty() {
        return 1000 + recency(mtime, now);
    }
    let mut total = 0.0;
    let mut in_name = false;
    for token in &q.tokens {
        total += match find_ci(name, token) {
            Some(0) => 1.0,
            Some(i) if matches!(name.as_bytes().get(i - 1), Some(b' ' | b'-' | b'_' | b'.' | b'(' | b'[' | b')' | b']')) => 0.8,
            Some(_) => 0.5,
            None if q.tokens.len() > 1 && ancestor_has(token) => 0.25,
            None => return 0,
        };
        in_name |= find_ci(name, token).is_some();
    }
    if !in_name {
        return 0; // otherwise everything inside a matching folder would match
    }
    let dot = if is_dir { None } else { name.rfind('.').filter(|&d| d > 0) };
    let base = dot.unwrap_or(name.len());
    let mut s = (total / q.tokens.len() as f64 * 5000.0) as i32;
    if q.tokens.len() == 1 && base == q.tokens[0].len() && find_ci(name, &q.tokens[0]) == Some(0) {
        s += 4000;
    }
    s += (300 - base as i32 * 3).max(0);
    s += recency(mtime, now);
    if is_dir {
        s += 60;
    } else if let Some(d) = dot {
        let ext = &name[d + 1..];
        if ext_in(ext, &NOISY) {
            s -= 1500;
        } else if ext_in(ext, &DOCUMENTS) {
            s += 120;
        }
    }
    if preferred {
        s += 150;
    }
    s -= i32::from(depth.min(12)) * 12;
    s.max(1)
}

impl FileIndex {
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.snapshot.read().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn count(&self) -> usize {
        self.snapshot().len()
    }

    pub fn replace(&self, snap: Snapshot) {
        if let Ok(mut d) = self.delta.lock() {
            *d = Delta::default();
        }
        if let Ok(mut s) = self.snapshot.write() {
            *s = Arc::new(snap);
        }
        self.ready.store(true, Ordering::SeqCst);
    }

    pub fn on_removed(&self, path: &str) {
        let lower = path.to_lowercase();
        if let Ok(mut d) = self.delta.lock() {
            d.added.remove(&lower);
            if d.removed.len() < 20_000 {
                d.removed.insert(lower);
            } else {
                self.dirty.store(true, Ordering::SeqCst);
            }
        }
    }

    pub fn on_added(&self, path: &str, is_dir: bool, mtime: u32) {
        let lower = path.to_lowercase();
        if let Ok(mut d) = self.delta.lock() {
            d.removed.remove(&lower);
            if d.added.len() < 20_000 {
                d.added.insert(lower, (path.to_string(), is_dir, mtime));
                // The contents of a folder moved into place are not reported one by one.
                if is_dir {
                    self.dirty.store(true, Ordering::SeqCst);
                }
            } else {
                self.dirty.store(true, Ordering::SeqCst);
            }
        }
    }

    /// Best `limit` matches. Returns None when a newer search superseded this one (`generation` moved on).
    pub fn search(&self, query: &str, limit: usize, generation: u64) -> Option<Vec<FileHit>> {
        let q = parse(query);
        if q.tokens.is_empty() && q.ext.is_none() && q.folders.is_none() {
            return Some(Vec::new());
        }
        let snap = self.snapshot();
        let now = now_unix();
        // Keep a few spares in case some turn out to be deleted.
        let keep = limit + 32;
        let mut heap: BinaryHeap<Reverse<(i32, Reverse<u32>)>> = BinaryHeap::with_capacity(keep + 1);
        let mut matched = 0usize;
        let offer = |heap: &mut BinaryHeap<Reverse<(i32, Reverse<u32>)>>, s: i32, i: usize| {
            let item = Reverse((s, Reverse(i as u32)));
            if heap.len() < keep {
                heap.push(item);
            } else if heap.peek().is_some_and(|worst| item < *worst) {
                heap.pop();
                heap.push(item);
            }
        };

        for (i, e) in snap.entries.iter().enumerate() {
            if i & 0xFFFF == 0 && self.generation.load(Ordering::Relaxed) != generation {
                return None;
            }
            if e.parent == NONE {
                continue;
            }
            let s = score(snap.name(e), e.flags & F_DIR != 0, e.mtime, e.depth, e.flags & F_PREFERRED != 0, &q, now, |t| {
                let mut p = e.parent;
                while p != NONE {
                    let pe = &snap.entries[p as usize];
                    if find_ci(snap.name(pe), t).is_some() {
                        return true;
                    }
                    p = pe.parent;
                }
                false
            });
            if s > 0 {
                matched += 1;
                offer(&mut heap, s, i);
            }
        }

        // Typo / abbreviation fallback when substring matching found almost nothing.
        if matched < 5 && q.tokens.len() == 1 && q.tokens[0].chars().count() >= 3 {
            for (i, e) in snap.entries.iter().enumerate() {
                if i & 0xFFFF == 0 && self.generation.load(Ordering::Relaxed) != generation {
                    return None;
                }
                let name = snap.name(e);
                if e.parent == NONE
                    || q.folders.is_some_and(|f| f != (e.flags & F_DIR != 0))
                    || q.ext.as_ref().is_some_and(|x| !ends_with_ci(name, x))
                    || find_ci(name, &q.tokens[0]).is_some()
                {
                    continue;
                }
                if is_subsequence(&q.tokens[0], name) {
                    offer(&mut heap, (300 + recency(e.mtime, now) - name.len().min(100) as i32).max(1), i);
                }
            }
        }

        let mut hits = Vec::new();
        let (added, removed) = match self.delta.lock() {
            Ok(d) => (d.added.values().cloned().collect::<Vec<_>>(), d.removed.clone()),
            Err(_) => Default::default(),
        };
        let gone = |path: &str| {
            if removed.is_empty() {
                return false;
            }
            let lower = path.to_lowercase();
            removed.contains(&lower) || lower.match_indices('\\').any(|(i, _)| removed.contains(&lower[..i]))
        };
        let added_paths: HashSet<String> = added.iter().map(|a| a.0.to_lowercase()).collect();

        for (path, is_dir, mtime) in &added {
            let name = path.rsplit('\\').next().unwrap_or(path);
            let depth = path.matches('\\').count().min(255) as u8;
            let s = score(name, *is_dir, *mtime, depth, false, &q, now, |t| find_ci(path, t).is_some());
            if s > 0 {
                hits.push(FileHit { name: name.into(), path: path.clone(), is_dir: *is_dir, mtime: *mtime, score: s });
            }
        }
        for Reverse((s, Reverse(i))) in heap.into_sorted_vec() {
            let e = &snap.entries[i as usize];
            let path = snap.path(i as usize);
            if gone(&path) || added_paths.contains(&path.to_lowercase()) {
                continue;
            }
            hits.push(FileHit {
                name: snap.name(e).into(),
                path,
                is_dir: e.flags & F_DIR != 0,
                mtime: e.mtime,
                score: s,
            });
        }
        hits.sort_by(|a, b| b.score.cmp(&a.score));
        hits.truncate(limit);
        Some(hits)
    }

    /// Most recently modified user documents, shown when the file filter is opened with no query.
    pub fn recent(&self, limit: usize) -> Vec<FileHit> {
        let snap = self.snapshot();
        let now = now_unix();
        let mut heap: BinaryHeap<Reverse<(u32, u32)>> = BinaryHeap::with_capacity(limit + 1);
        for (i, e) in snap.entries.iter().enumerate() {
            // Future timestamps are junk and would pin themselves to the top forever.
            if e.flags & F_DIR != 0 || e.flags & F_PREFERRED == 0 || e.mtime > now + 86_400 {
                continue;
            }
            let name = snap.name(e);
            if !name.rfind('.').is_some_and(|d| ext_in(&name[d + 1..], &DOCUMENTS)) {
                continue;
            }
            heap.push(Reverse((e.mtime, i as u32)));
            if heap.len() > limit {
                heap.pop();
            }
        }
        heap.into_sorted_vec()
            .into_iter()
            .map(|Reverse((mtime, i))| FileHit {
                name: snap.name(&snap.entries[i as usize]).into(),
                path: snap.path(i as usize),
                is_dir: false,
                mtime,
                score: 0,
            })
            .collect()
    }
}

// ------------------------------------------------------------------ live updates

/// Blocks, forwarding create / delete / rename notifications for one drive until `stop` is set or the drive goes away.
pub fn watch(root: &str, rules: &Rules, index: &FileIndex, stop: &AtomicBool) {
    let w = wide(root);
    let handle: HANDLE = match unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    } {
        Ok(h) => h,
        Err(_) => return,
    };
    let mut buffer = vec![0u32; 16 * 1024]; // u32 keeps the records aligned
    while !stop.load(Ordering::Relaxed) {
        let mut returned = 0u32;
        let ok = unsafe {
            ReadDirectoryChangesW(
                handle,
                buffer.as_mut_ptr() as *mut _,
                (buffer.len() * 4) as u32,
                true,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME,
                Some(&mut returned),
                None,
                None,
            )
        };
        if ok.is_err() {
            break;
        }
        if returned == 0 {
            index.dirty.store(true, Ordering::SeqCst); // buffer overflow
            continue;
        }
        let base = buffer.as_ptr() as *const u8;
        let mut offset = 0usize;
        loop {
            // SAFETY: Windows wrote a chain of FILE_NOTIFY_INFORMATION records into the aligned buffer.
            let (action, next, name) = unsafe {
                let info = base.add(offset) as *const FILE_NOTIFY_INFORMATION;
                let len = (*info).FileNameLength as usize / 2;
                let ptr = std::ptr::addr_of!((*info).FileName) as *const u16;
                (
                    (*info).Action,
                    (*info).NextEntryOffset as usize,
                    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len)),
                )
            };
            let path = format!("{root}{name}");
            if !rules.excluded_path(&path) {
                match action {
                    FILE_ACTION_REMOVED | FILE_ACTION_RENAMED_OLD_NAME => index.on_removed(&path),
                    FILE_ACTION_ADDED | FILE_ACTION_RENAMED_NEW_NAME => {
                        if let Ok(meta) = std::fs::metadata(&path) {
                            let mtime = meta
                                .modified()
                                .ok()
                                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                .map_or(0, |d| d.as_secs() as u32);
                            let leaf = path.rsplit('\\').next().unwrap_or("");
                            let skip = meta.is_dir()
                                && (rules.excluded.contains(&leaf.to_lowercase())
                                    || (!rules.index_dot_folders && leaf.starts_with('.')));
                            if !skip {
                                index.on_added(&path, meta.is_dir(), mtime);
                            }
                        }
                    }
                    _ => {}
                }
            }
            if next == 0 {
                break;
            }
            offset += next;
        }
    }
    unsafe {
        let _ = CloseHandle(handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (std::path::PathBuf, FileIndex) {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("blinkseek-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        for sub in ["Documents", "node_modules", ".hidden", "Projects\\alpha"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        for file in [
            "Documents\\budget 2026.xlsx",
            "Documents\\Résumé.pdf",
            "Projects\\alpha\\budget-notes.md",
            "node_modules\\budget.js",
            ".hidden\\budget.txt",
        ] {
            std::fs::write(dir.join(file), "x").unwrap();
        }
        let rules = Rules {
            excluded: ["node_modules".to_string()].into(),
            preferred: vec![format!("{}\\documents\\", dir.to_string_lossy().to_lowercase())],
            ..Default::default()
        };
        let index = FileIndex::default();
        index.replace(crawl(&[dir.to_string_lossy().into_owned()], &rules));
        (dir, index)
    }

    fn names(index: &FileIndex, q: &str) -> Vec<String> {
        index.search(q, 10, 0).unwrap().into_iter().map(|h| h.name).collect()
    }

    #[test]
    fn finds_ranks_and_filters() {
        let (dir, index) = fixture();
        let found = names(&index, "budget");
        assert_eq!(found.len(), 2, "excluded and dot folders stay out: {found:?}");
        assert_eq!(found[0], "budget 2026.xlsx", "preferred folder ranks first");
        assert_eq!(names(&index, "budget ext:md"), ["budget-notes.md"]);
        assert_eq!(names(&index, "alpha type:folder"), ["alpha"]);
        assert_eq!(names(&index, "alpha budget"), ["budget-notes.md"]);
        assert_eq!(names(&index, "résumé"), ["Résumé.pdf"]);
        assert_eq!(names(&index, "bdgnt"), ["budget-notes.md"]);
        let hit = &index.search("budget-notes", 1, 0).unwrap()[0];
        assert!(Path::new(&hit.path).exists(), "path rebuilt correctly: {}", hit.path);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cache_round_trip_and_corruption() {
        let (dir, index) = fixture();
        let file = dir.join("index.bin");
        index.snapshot().save(&file).unwrap();
        let loaded = Snapshot::load(&file).unwrap();
        assert_eq!(loaded.len(), index.count());
        std::fs::write(&file, b"BSIDX001garbage").unwrap();
        assert!(Snapshot::load(&file).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn live_changes_apply() {
        let (dir, index) = fixture();
        let new = format!("{}\\Documents\\budget-new.txt", dir.to_string_lossy());
        index.on_added(&new, false, now_unix());
        assert!(names(&index, "budget").contains(&"budget-new.txt".to_string()));
        index.on_removed(&format!("{}\\Documents", dir.to_string_lossy()));
        assert_eq!(names(&index, "résumé"), Vec::<String>::new(), "removing a folder hides its contents");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn system_folders_only_excluded_on_system_drive() {
        let rules = Rules {
            system_root: "c:\\".into(),
            system_root_excluded: ["windows".to_string()].into(),
            ..Default::default()
        };
        assert!(rules.excluded_path("C:\\Windows\\System32\\a.dll"));
        assert!(!rules.excluded_path("D:\\Windows\\a.txt"));
        assert!(!rules.excluded_path("C:\\Users\\me\\windows\\a.txt"));
    }

    #[test]
    fn newer_search_cancels_older() {
        let (dir, index) = fixture();
        index.generation.store(5, Ordering::SeqCst);
        assert!(index.search("budget", 10, 4).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
