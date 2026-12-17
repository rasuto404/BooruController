use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::{ImageReader, Limits};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead, Cursor, Seek},
    path::Path,
    sync::mpsc::{self, Receiver},
};

pub const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "bmp", "webp", "gif", "webm", "mp4", "mov", "m4v",
];
const MAX_IMAGES: usize = 20_000;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub images: BTreeSet<String>,
    pub bookmarks: BTreeSet<String>,
    pub hidden: BTreeSet<String>,
    pub finish: Option<String>,
    pub nested: bool,
    pub bookmarks_only: bool,
}

impl Library {
    pub fn deck(&self) -> Vec<String> {
        let scope = if self.bookmarks_only {
            &self.bookmarks
        } else {
            &self.images
        };
        scope.difference(&self.hidden).cloned().collect()
    }

    pub fn merge(&mut self, files: Vec<String>) -> usize {
        let before = self.images.len();
        for file in files {
            if self.images.len() >= MAX_IMAGES {
                break;
            }
            self.images.insert(file);
        }
        self.images.len() - before
    }
}

pub fn collect_images(root: &Path, nested: bool) -> Vec<String> {
    let mut pending = vec![root.to_owned()];
    let mut results = BTreeSet::new();
    while let Some(path) = pending.pop() {
        if results.len() >= MAX_IMAGES {
            break;
        }
        if path.is_dir() {
            if let Ok(entries) = fs::read_dir(&path) {
                pending.extend(entries.flatten().filter_map(|entry| {
                    let kind = entry.file_type().ok()?;
                    (kind.is_file() || (kind.is_dir() && nested)).then(|| entry.path())
                }));
            }
        } else if path
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|ext| EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
            && let Ok(path) = path.canonicalize()
            && let Some(path) = path.to_str()
        {
            results.insert(path.to_owned());
        }
    }
    results.into_iter().collect()
}

type Decoded = Result<ColorImage, String>;

#[derive(Default)]
pub struct Preview {
    key: Option<String>,
    guest: crate::guest::Options,
    addresses: std::collections::BTreeMap<String, String>,
    lookup: Option<Receiver<Result<String, String>>>,
    target: Option<String>,
    pub movie: Option<crate::media::Movie>,
    pub paused: bool,
    /// Video volume, 0 to 1. Copied from settings every frame.
    pub volume: f32,
    pub visible: bool,
    job: Option<(String, Receiver<Decoded>)>,
    loaded: bool,
    pub texture: Option<TextureHandle>,
    pub error: Option<String>,
}

impl Preview {
    pub fn shows(&self, path: Option<&str>) -> bool {
        self.key.as_deref() == path
    }

    pub fn clear_media(&mut self) {
        self.key = None;
        self.texture = None;
        self.error = None;
        self.loaded = false;
        self.job = None;
        self.movie = None;
        self.paused = false;
        self.lookup = None;
        self.target = None;
    }
    pub fn timing(&self, key: &str, still_seconds: f32) -> Option<(u64, Option<f32>)> {
        if !self.visible
            || self.paused
            || self.texture.is_none()
            || self.error.is_some()
            || self.key.as_deref() != Some(key)
        {
            return None;
        }
        if let Some(movie) = &self.movie {
            let (ms, energy) = movie.clock()?;
            Some((ms, Some(energy)))
        } else {
            Some(((still_seconds * 1000.) as u64, None))
        }
    }

    /// For the clip showing `key`: Some(true) until it has finished its plays,
    /// then Some(false). None for pictures, one-frame clips, errors and media not on screen.
    /// A Gelbooru post still being looked up counts as playing, so a session
    /// never skips a video that is about to start.
    pub fn clip_playing(&self, key: Option<&str>) -> Option<bool> {
        if key.is_none() || self.key.as_deref() != key || self.error.is_some() {
            return None;
        }
        if self.lookup.is_some() {
            return Some(true);
        }
        self.movie.as_ref().filter(|m| !m.still).map(|m| !m.finished())
    }

    pub fn guest_options(&mut self, options: crate::guest::Options) {
        if self.guest != options {
            self.guest = options;
            self.addresses.clear();
            if self.key.as_deref().is_some_and(crate::guest::is_post) {
                self.clear_media();
            }
        }
    }

    pub fn update(&mut self, ctx: &Context, path: Option<&str>, session_paused: bool) {
        self.visible = true;
        if self.key.as_deref() != path {
            self.clear_media();
            self.key = path.map(str::to_owned);
            if let Some(post) = path.filter(|p| crate::guest::is_post(p)) {
                if let Some(address) = self
                    .addresses
                    .get(post)
                    .cloned()
                    .or_else(|| crate::booru::resolved(post))
                {
                    self.target = Some(address);
                } else {
                    let (tx, rx) = mpsc::channel();
                    self.lookup = Some(rx);
                    let ctx = ctx.clone();
                    let opts = self.guest;
                    let post = post.to_owned();
                    std::thread::spawn(move || {
                        let _ = tx.send(crate::guest::resolve(&post, opts));
                        ctx.request_repaint();
                    });
                }
            } else {
                self.target = path.map(str::to_owned);
            }
        }
        if let Some(rx) = &self.lookup {
            match rx.try_recv() {
                Ok(Ok(url)) => {
                    if self.addresses.len() >= 42 {
                        self.addresses.clear();
                    }
                    self.addresses
                        .insert(self.key.clone().unwrap(), url.clone());
                    self.target = Some(url);
                }
                Ok(Err(error)) => self.error = Some(error),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => self.error = Some("The post request stopped.".into()),
            }
            self.lookup = None;
        }
        if !self.loaded
            && let Some(target) = self.target.as_deref()
            && let Some(fmt) = crate::media::format(target)
        {
            self.movie = Some(crate::media::Movie::new(
                ctx.clone(),
                target.into(),
                fmt,
                self.key.clone().filter(|p| crate::guest::is_post(p)),
            ));
            self.loaded = true;
        }
        if let Some(movie) = &mut self.movie {
            if let Err(error) = movie.update(
                ctx,
                &mut self.texture,
                self.paused || session_paused,
                self.volume,
            ) {
                self.error = Some(error);
                self.movie = None;
                self.texture = None;
            }
            return;
        }
        if let Some((request, receiver)) = &self.job {
            match receiver.try_recv() {
                Ok(result) => {
                    if Some(request) == self.target.as_ref() {
                        match result {
                            Ok(image) => {
                                self.texture =
                                    Some(ctx.load_texture("photo", image, TextureOptions::LINEAR))
                            }
                            Err(error) => self.error = Some(error),
                        }
                        self.loaded = true;
                    }
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.job = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.loaded
            && self.job.is_none()
            && let Some(key) = &self.target
        {
            let (tx, rx) = mpsc::channel();
            let path = key.clone();
            let post = self.key.clone().filter(|p| crate::guest::is_post(p));
            let ctx = ctx.clone();
            self.job = Some((key.clone(), rx));
            std::thread::spawn(move || {
                let result = if let Some(file) = crate::booru::cached(&path) {
                    decode(&file).map_err(|_| "The downloaded file is not a supported picture.".to_owned())
                } else if path.starts_with("https://") {
                    crate::booru::picture_bytes(&path, post.as_deref()).and_then(|bytes| {
                        decode_reader(ImageReader::new(Cursor::new(bytes))).map_err(|_| {
                            "The downloaded file is not a supported picture.".to_owned()
                        })
                    })
                } else {
                    decode(Path::new(&path))
                        .map_err(|_| "The local picture could not be opened.".to_owned())
                };
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        }
    }
}

pub fn decode(path: &Path) -> image::ImageResult<ColorImage> {
    decode_reader(ImageReader::open(path)?)
}

fn decode_reader(reader: ImageReader<impl BufRead + Seek>) -> image::ImageResult<ColorImage> {
    decode_sized(reader, [1800, 1600])
}

pub fn thumbnail(path: &str) -> Result<ColorImage, String> {
    let size = [192, 144];
    let result = if path.starts_with("https://") {
        let bytes = crate::booru::picture_bytes(path, None)?;
        decode_sized(ImageReader::new(Cursor::new(bytes)), size)
    } else {
        let reader = ImageReader::open(path).map_err(|err| err.to_string())?;
        decode_sized(reader, size)
    };
    result.map_err(|err| err.to_string())
}

fn decode_sized(
    reader: ImageReader<impl BufRead + Seek>,
    [width, height]: [u32; 2],
) -> image::ImageResult<ColorImage> {
    let mut reader = reader.with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(10_000);
    limits.max_image_height = Some(10_000);
    limits.max_alloc = Some(180_000_000);
    reader.limits(limits);
    let image = reader.decode()?;
    let pixels = if image.width() > width || image.height() > height {
        image.thumbnail(width, height).into_rgba8()
    } else {
        image.into_rgba8()
    };
    Ok(ColorImage::from_rgba_unmultiplied(
        [pixels.width() as usize, pixels.height() as usize],
        pixels.as_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_decodes_local_png_and_keeps_hidden_bookmarks_out_of_deck() {
        let path = std::env::temp_dir().join(format!(
            "booru-controller-{}-library.png",
            std::process::id()
        ));
        image::RgbaImage::from_pixel(16, 9, image::Rgba([32, 150, 120, 255]))
            .save(&path)
            .unwrap();
        let files = collect_images(&path, false);
        assert_eq!(files.len(), 1);
        assert_eq!(decode(&path).unwrap().size, [16, 9]);
        let mut library = Library::default();
        assert_eq!(library.merge(files.clone()), 1);
        assert_eq!(library.merge(files.clone()), 0);
        library.bookmarks.insert(files[0].clone());
        library.hidden.insert(files[0].clone());
        library.bookmarks_only = true;
        assert!(library.deck().is_empty());
        fs::remove_file(path).unwrap();
    }
}
