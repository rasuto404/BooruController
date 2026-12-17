// Only inspect local photos. Neither URLs nor the review list are saved.
use crate::{booru::host_is, downloads::numbered};
use eframe::egui::{self, Context};
use std::{
    collections::BTreeSet,
    ffi::CString,
    fs,
    io::Cursor,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
};

fn booru_origin(path: &Path) -> bool {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut data = [0u8; 32768];
    // SAFETY: both names are NUL-terminated and the write is bounded by data.len().
    let n = unsafe {
        libc::getxattr(
            path.as_ptr(),
            c"com.apple.metadata:kMDItemWhereFroms".as_ptr(),
            data.as_mut_ptr().cast(),
            data.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    if n <= 0 {
        return false;
    }
    let Ok(plist::Value::Array(urls)) = plist::Value::from_reader(Cursor::new(&data[..n as usize]))
    else {
        return false;
    };
    // Only the original download URL counts. A referring page may link elsewhere.
    urls.first()
        .and_then(|v| v.as_string())
        .and_then(|s| reqwest::Url::parse(s).ok())
        .is_some_and(|url| {
            matches!(url.scheme(), "https" | "http")
                && url
                    .host_str()
                    .is_some_and(|host| host_is(host, "gelbooru.com") || host_is(host, "e621.net"))
        })
}

#[derive(PartialEq, Eq)]
struct Stamp {
    dev: u64,
    inode: u64,
    size: u64,
    changed: (i64, i64),
}

fn identify(path: &Path) -> Option<Stamp> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "avif" | "apng" | "jxl"
    ) {
        return None;
    }
    let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
    let m = path.symlink_metadata().ok()?;
    if !m.is_file() || stem.starts_with('.') || m.len() == 0 {
        return None;
    }

    Some(Stamp {
        dev: m.dev(),
        inode: m.ino(),
        size: m.len(),
        changed: (m.ctime(), m.ctime_nsec()),
    })
}
struct Photo {
    path: PathBuf,
    stamp: Stamp,
    selected: bool,
}
#[derive(Default)]
pub struct List {
    photos: Vec<Photo>,
    folders: BTreeSet<PathBuf>,
    failures: usize,
}
fn scan(folders: BTreeSet<PathBuf>, tracked: &BTreeSet<PathBuf>) -> List {
    let mut list = List {
        folders,
        ..Default::default()
    };
    for folder in &list.folders {
        let Ok(entries) = fs::read_dir(folder) else {
            list.failures += 1;
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                list.failures += 1;
                continue;
            };
            let path = entry.path();
            if let Some(stamp) = identify(&path) {
                let stem = path
                    .file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                let selected =
                    numbered(&stem, "gelbooru_") || numbered(&stem, "e621_") || booru_origin(&path);
                if selected || tracked.contains(&path) {
                    list.photos.push(Photo {
                        path,
                        stamp,
                        selected,
                    });
                }
            }
        }
    }
    list.photos.sort_by(|a, b| a.path.cmp(&b.path));
    list
}
#[derive(Default)]
pub struct Report {
    pub moved: usize,
    pub skipped: usize,
}
fn move_selected(list: List, trash: impl Fn(&Path) -> bool) -> Report {
    let mut report = Report::default();
    for photo in list.photos.into_iter().filter(|p| p.selected) {
        let path = &photo.path;
        if path.is_absolute()
            && path.parent().is_some_and(|dir| list.folders.contains(dir))
            && identify(path).as_ref() == Some(&photo.stamp)
            && trash(path)
            && matches!(path.try_exists(), Ok(false))
        {
            report.moved += 1;
        } else {
            report.skipped += 1;
        }
    }
    report
}
fn background<T: Send + 'static>(
    ctx: &Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let ctx = ctx.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
        ctx.request_repaint();
    });
    rx
}

impl List {
    fn selected(&self) -> usize {
        self.photos.iter().filter(|p| p.selected).count()
    }
    pub fn trash(self, ctx: &Context) -> Option<Receiver<Report>> {
        (self.selected() > 0).then(|| {
            background(ctx, move || {
                move_selected(self, |path| {
                    Command::new("/usr/bin/trash")
                        .arg(path)
                        .output()
                        .is_ok_and(|out| out.status.success())
                })
            })
        })
    }
    fn files(&mut self, ui: &mut egui::Ui) {
        if self.failures > 0 {
            ui.colored_label(crate::ORANGE, "Some folders or entries could not be read.");
        }
        for folder in &self.folders {
            ui.small(folder.display().to_string());
        }
        if self.photos.is_empty() {
            ui.label("No matching photos in these folders.");
            return;
        }
        ui.small("Matches use numbered filenames or download sources. Other imported photos start unchecked. GIFs are included. Videos and subfolders are skipped.");
        let mut all = self.photos.iter().all(|p| p.selected);
        if ui.checkbox(&mut all, "Select all").changed() {
            for photo in &mut self.photos {
                photo.selected = all;
            }
        }
        egui::ScrollArea::vertical()
            .id_salt("photos")
            .max_height(118.)
            .show(ui, |ui| {
                for photo in &mut self.photos {
                    ui.checkbox(&mut photo.selected, photo.path.display().to_string());
                }
            });
    }
}

#[derive(Default)]
pub struct Review {
    pub open: bool,
    include: bool,
    scanning: Option<Receiver<List>>,
    list: List,
}
impl Review {
    fn find_downloads(&mut self, ctx: &Context, booru: &crate::BooruView) {
        let tracked: BTreeSet<_> = booru
            .results
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .filter(|p| {
                booru
                    .browser_downloads
                    .as_ref()
                    .is_none_or(|dir| !p.starts_with(dir.path()))
            })
            .collect();
        let watched = booru.watch.as_ref().map(|w| w.folder.clone()).filter(|p| {
            booru
                .browser_downloads
                .as_ref()
                .is_none_or(|dir| !p.starts_with(dir.path()))
        });
        let downloads = std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Downloads"));
        let folders = downloads
            .into_iter()
            .chain(watched)
            .chain(
                tracked
                    .iter()
                    .filter_map(|p| p.parent().map(Path::to_owned)),
            )
            .collect();
        self.scanning = Some(background(ctx, move || scan(folders, &tracked)));
    }
    fn options(&mut self, ui: &mut egui::Ui, booru: &crate::BooruView) {
        ui.label("Temporary Booru media is always deleted when you quit. Your settings and library are kept.");
        if ui
            .checkbox(&mut self.include, "Move downloaded Booru photos to Trash")
            .changed()
        {
            self.list = List::default();
            self.scanning = None;
            if self.include {
                self.find_downloads(ui.ctx(), booru);
            }
        }
        if !self.include {
            return;
        }
        if let Some(rx) = &self.scanning {
            match rx.try_recv() {
                Ok(list) => self.list = list,
                Err(TryRecvError::Disconnected) => self.list.failures += 1,
                Err(TryRecvError::Empty) => {
                    ui.spinner();
                    return;
                }
            }
            self.scanning = None;
        }
        if ui.button("Check a different folder…").clicked()
            && let Some(dir) = rfd::FileDialog::new().pick_folder()
        {
            self.list = List::default();
            self.scanning = Some(background(ui.ctx(), move || {
                scan(BTreeSet::from([dir]), &BTreeSet::new())
            }));
            return;
        }
        self.list.files(ui);
    }

    pub fn show(&mut self, ctx: &Context, booru: &crate::BooruView) -> Option<List> {
        if !self.open {
            return None;
        }
        let mut cancel = false;
        let mut confirm = false;
        let dialog = egui::Modal::new("quit".into()).show(ctx, |ui| {
            ui.set_width(465.);
            ui.heading("Quit BooruController?");
            egui::ScrollArea::vertical()
                .max_height((ctx.screen_rect().height() - 165.).clamp(125., 430.))
                .show(ui, |ui| {
                    self.options(ui, booru);
                });
            let count = self.list.selected();
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                cancel = ui.button("Cancel").clicked();
                let label = if count == 0 {
                    "Quit".into()
                } else {
                    format!("Quit and move {count} to Trash")
                };
                confirm = ui
                    .add_enabled(self.scanning.is_none(), egui::Button::new(label))
                    .clicked();
            });
        });
        if cancel || dialog.should_close() {
            *self = Self::default();
        } else if confirm {
            return Some(std::mem::take(self).list);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reviewed_photos_only() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        for name in [
            "gelbooru_42 (1).gif",
            "gelbooru_45.png",
            "e621_23.webp",
            "other.jpg",
            "personal.jpg",
            "renamed.jpg",
            "wrong.jpg",
            "gelbooru_11.mp4",
            "gelbooru_13.html",
            "gelbooru_1.png.crdownload",
            "gelbooru_3.funscript",
        ] {
            fs::write(folder.join(name), b"fixture").unwrap();
        }
        std::os::unix::fs::symlink(folder.join("personal.jpg"), folder.join("gelbooru_87.jpg"))
            .unwrap();
        for (name, url) in [
            ("renamed.jpg", "https://static1.e621.net/file.jpg"),
            ("wrong.jpg", "https://gelbooru.com.example.org/file.jpg"),
        ] {
            let mut bytes = vec![];
            plist::Value::Array(vec![plist::Value::String(url.into())])
                .to_writer_binary(&mut bytes)
                .unwrap();
            let path = CString::new(folder.join(name).as_os_str().as_bytes()).unwrap();
            // SAFETY: the test path and attribute name are terminated, and bytes stays live.
            let status = unsafe {
                libc::setxattr(
                    path.as_ptr(),
                    c"com.apple.metadata:kMDItemWhereFroms".as_ptr(),
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    0,
                    0,
                )
            };
            assert_eq!(status, 0);
        }
        let mut list = scan(
            BTreeSet::from([folder.to_owned()]),
            &BTreeSet::from([folder.join("other.jpg")]),
        );
        assert_eq!(list.photos.len(), 5);
        assert_eq!(list.selected(), 4);
        for p in &mut list.photos {
            if p.path.ends_with("e621_23.webp") {
                p.selected = false;
            }
        }
        fs::write(folder.join("gelbooru_45.png"), b"edited after review").unwrap();
        let bin = tempfile::tempdir().unwrap();
        let result = move_selected(list, |path| {
            fs::rename(path, bin.path().join(path.file_name().unwrap())).is_ok()
        });
        assert_eq!((result.moved, result.skipped), (2, 1));
        for name in ["gelbooru_42 (1).gif", "renamed.jpg"] {
            assert!(bin.path().join(name).exists());
        }
        for name in [
            "personal.jpg",
            "gelbooru_45.png",
            "e621_23.webp",
            "other.jpg",
            "wrong.jpg",
            "gelbooru_11.mp4",
            "gelbooru_3.funscript",
        ] {
            assert!(folder.join(name).exists());
        }
    }

    #[test]
    fn cancel_and_confirm_quit() {
        use egui::{Event, Modifiers, PointerButton, RawInput, Shape};
        for (button, confirmed) in [("Cancel", false), ("Quit", true)] {
            let ctx = Context::default();
            let mut review = Review {
                open: true,
                ..Default::default()
            };
            let booru = crate::BooruView::default();
            let mut result = None;
            let mut render = |events| {
                ctx.run(
                    RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(590., 475.),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        if let Some(list) = review.show(ctx, &booru) {
                            result = Some(list);
                        }
                    },
                )
            };
            for _ in 0..3 {
                render(vec![]);
            }
            let output = render(vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == button => {
                        Some(t.pos + t.galley.size() / 2.)
                    }
                    _ => None,
                })
                .expect("visible quit action");
            for pressed in [true, false] {
                render(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::default(),
                    },
                ]);
            }
            assert!(!review.open);
            assert_eq!(result.is_some(), confirmed);
            if let Some(list) = result {
                assert_eq!(list.selected(), 0);
            }
        }
    }
}
