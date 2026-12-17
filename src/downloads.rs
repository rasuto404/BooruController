// Receive completed local files. No browser profile, cookies or credentials involved.
use crate::library::EXTENSIONS;
use eframe::egui::Context;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, SystemTime},
};

type Snapshot = BTreeMap<PathBuf, (u64, SystemTime)>;

fn matches_file(path: &Path, named_only: bool) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    if stem.starts_with('.') || !EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) {
        return false;
    }
    if !named_only {
        return true;
    }
    numbered(stem, "gelbooru_")
}

pub fn numbered(stem: &str, prefix: &str) -> bool {
    let Some(id) = stem.strip_prefix(prefix) else {
        return false;
    };
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    if let Some((n, suffix)) = id.split_once(" (") {
        numeric(n) && suffix.strip_suffix(')').is_some_and(numeric)
    } else {
        numeric(id)
    }
}

fn scan(folder: &Path, named_only: bool) -> io::Result<Snapshot> {
    let mut files = Snapshot::new();
    for item in fs::read_dir(folder)?.flatten() {
        let path = item.path();
        if !matches_file(&path, named_only) {
            continue;
        }
        let Ok(meta) = item.metadata() else { continue };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        files.insert(path, (meta.len(), modified));
    }
    Ok(files)
}

#[derive(Default)]
struct Tracker {
    seen: BTreeSet<PathBuf>,
    previous: Snapshot,
}
impl Tracker {
    // Require two equal snapshots so an incomplete download never starts playing.
    fn ready(&mut self, current: Snapshot) -> Vec<String> {
        let mut ready = Vec::new();
        for (path, stamp) in &current {
            if self.previous.get(path) == Some(stamp)
                && self.seen.insert(path.clone())
                && let Some(name) = path.to_str()
            {
                ready.push(name.to_owned());
            }
        }
        self.previous = current;
        ready
    }
}

pub struct Watch {
    pub folder: PathBuf,
    pub named_only: bool,
    pub events: Receiver<io::Result<Vec<String>>>,
    // Dropping the sender wakes the worker immediately when the watch is stopped.
    _stop: Sender<()>,
}
impl Watch {
    pub fn start(folder: PathBuf, named_only: bool, ctx: Context) -> io::Result<Self> {
        let mut tracker = Tracker {
            seen: scan(&folder, named_only)?.into_keys().collect(),
            ..Default::default()
        };
        let (tx, events) = mpsc::channel();
        let (stop, rx) = mpsc::channel();
        let path = folder.clone();
        std::thread::Builder::new()
            .name("media-import".into())
            .spawn(move || {
                while matches!(
                    rx.recv_timeout(Duration::from_secs(1)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    let files = scan(&path, named_only).map(|current| tracker.ready(current));
                    let failed = files.is_err();
                    if files.as_ref().is_ok_and(Vec::is_empty) {
                        continue;
                    }
                    if tx.send(files).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                    if failed {
                        break;
                    }
                }
            })?;
        Ok(Self {
            folder,
            named_only,
            events,
            _stop: stop,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_new_finished_downloads_are_imported() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let write = |name: &str| fs::write(root.join(name), b"test").unwrap();
        write("gelbooru_1.png");
        let watch = Watch::start(root.into(), true, Context::default()).unwrap();
        for name in [
            "gelbooru_2.webm.crdownload",
            "unrelated.jpg",
            "gelbooru_three.jpg",
            "gelbooru_3 (1).gif",
            "gelbooru_4.mp4",
        ] {
            write(name);
        }
        std::os::unix::fs::symlink(root.join("unrelated.jpg"), root.join("gelbooru_8.jpg"))
            .unwrap();
        let result = watch
            .events
            .recv_timeout(Duration::from_secs(6))
            .unwrap()
            .unwrap();
        assert_eq!(result.len(), 2);
        assert!(result[0].ends_with("gelbooru_3 (1).gif"));
        assert!(result[1].ends_with("gelbooru_4.mp4"));
        drop(watch);
        assert!(root.join("gelbooru_4.mp4").exists());
    }
    #[test]
    fn folder_waits_for_stable_sizes_and_does_not_repeat() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let file = root.join("original.webm");
        let mut tracker = Tracker::default();
        let mut poll = || tracker.ready(scan(root, false).unwrap());
        fs::write(&file, b"a").unwrap();
        assert!(poll().is_empty());
        fs::write(&file, b"abc").unwrap();
        assert!(poll().is_empty());
        assert_eq!(poll(), [file.to_str().unwrap()]);
        assert!(poll().is_empty());
    }
}
