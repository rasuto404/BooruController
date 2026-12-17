use crate::background;
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::mpsc::{Receiver, TryRecvError},
};

// More than the largest window shows at once, or visible tiles would evict each other.
const CAPACITY: usize = 512;

#[derive(Default)]
pub struct Thumbnails {
    textures: BTreeMap<String, Option<TextureHandle>>,
    order: VecDeque<String>,
    jobs: BTreeMap<String, Receiver<Option<ColorImage>>>,
}

impl Thumbnails {
    pub fn poll(&mut self, ctx: &Context) {
        self.jobs.retain(|key, job| {
            let image = match job.try_recv() {
                Ok(image) => image,
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => None,
            };
            if self.order.len() >= CAPACITY
                && let Some(old) = self.order.pop_front()
            {
                self.textures.remove(&old);
            }
            self.order.push_back(key.clone());
            self.textures.insert(
                key.clone(),
                image.map(|image| {
                    ctx.load_texture("booru thumbnail", image, TextureOptions::LINEAR)
                }),
            );
            false
        });
    }

    pub fn get(&mut self, ctx: &Context, key: &str) -> Option<&TextureHandle> {
        if !self.textures.contains_key(key) && self.jobs.len() < 4 && !self.jobs.contains_key(key) {
            let path = key.to_owned();
            let job = background(ctx, move || crate::library::thumbnail(&path).ok());
            self.jobs.insert(key.to_owned(), job);
        }
        self.textures.get(key).and_then(Option::as_ref)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_large_window_keeps_every_visible_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let keys: Vec<_> = (0..200)
            .map(|i| {
                let path = dir.path().join(format!("{i}.png"));
                image::RgbImage::new(2, 2).save(&path).unwrap();
                path.to_str().unwrap().to_owned()
            })
            .collect();
        let ctx = Context::default();
        let mut thumbnails = Thumbnails::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            thumbnails.poll(&ctx);
            let shown = keys.iter().filter(|key| thumbnails.get(&ctx, key).is_some());
            if shown.count() == keys.len() {
                break;
            }
            assert!(Instant::now() < deadline, "visible thumbnails kept reloading");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
