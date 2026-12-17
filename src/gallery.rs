use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::mpsc::{self, Receiver},
};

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
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => None,
            };
            if self.order.len() >= 128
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
            let (tx, rx) = mpsc::channel();
            let path = key.to_owned();
            let ctx = ctx.clone();
            self.jobs.insert(key.to_owned(), rx);
            std::thread::spawn(move || {
                let _ = tx.send(crate::library::thumbnail(&path).ok());
                ctx.request_repaint();
            });
        }
        self.textures.get(key).and_then(Option::as_ref)
    }
}
