use crate::{booru, game::Game, guest, library::{self, Preview}, media};
use eframe::egui::Context;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc::{self, Receiver},
};

pub struct Preparation {
    pub game: Option<Game>,
    pub first: Preview,
    ready: Receiver<Result<(), String>>,
    checked: bool,
    completed: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
    pub total: usize,
}

impl Preparation {
    pub fn start(ctx: &Context, game: Game, options: guest::Options) -> Self {
        let mut keys: Vec<_> = game.deck[game.pos..].iter().chain(&game.deck[..game.pos]).cloned().collect();
        if game.opts.mode != crate::game::Mode::Slideshow
            && let Some(end) = &game.end_pic && !keys.contains(end)
        {
            keys.push(end.clone());
        }
        let total = keys.len();
        let (done, ready) = mpsc::channel();
        let completed = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        let (progress, cancel, ctx) = (completed.clone(), cancelled.clone(), ctx.clone());
        std::thread::spawn(move || {
            let cancelled = || cancel.load(Ordering::Relaxed);
            let result = keys.into_iter().enumerate().try_for_each(|(i, key)| {
                if cancelled() {
                    return Err("Preparation canceled.".to_owned());
                }
                let check = || -> Result<(), String> {
                    let (url, path) = booru::preload_file(&key, options, cancelled)?;
                    if let Some(format) = media::format(&url) {
                        media::validate(&ctx, url, format, cancelled)
                    } else if key.starts_with("https://") {
                        library::decode(&path).map(|_| ()).map_err(|error| error.to_string())
                    } else {
                        library::check_header(&path)
                    }
                };
                // The deck is shuffled, so the position alone cannot identify a file.
                let name = key.rsplit('/').next().unwrap_or(&key);
                check().map_err(|error| format!("Could not prepare item {} of {total}, {name}. {error}", i + 1))?;
                progress.store(i + 1, Ordering::Relaxed);
                ctx.request_repaint();
                Ok(())
            });
            let _ = done.send(result);
            ctx.request_repaint();
        });
        let mut first = Preview::default();
        first.guest_options(options);
        Self {
            game: Some(game),
            first,
            ready,
            checked: false,
            completed,
            cancelled,
            total,
        }
    }

    pub fn completed(&self) -> usize {
        self.completed.load(Ordering::Relaxed)
    }

    pub fn poll(&mut self, ctx: &Context) -> Result<bool, String> {
        if !self.checked {
            match self.ready.try_recv() {
                Ok(result) => result?,
                Err(mpsc::TryRecvError::Empty) => return Ok(false),
                Err(mpsc::TryRecvError::Disconnected) => return Err("Media preparation stopped.".into()),
            }
            self.checked = true;
        }
        let key = self.game.as_ref().and_then(Game::image);
        if key.is_none() {
            return Ok(true);
        }
        self.first.update(ctx, key, true);
        if let Some(error) = &self.first.error {
            return Err(error.clone());
        }
        Ok(self.first.texture.is_some())
    }
}

impl Drop for Preparation {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}
