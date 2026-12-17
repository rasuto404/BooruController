// Slideshow motion is ephemeral. Only the media clock advances the pattern.
use rand::{Rng, seq::SliceRandom};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};

#[derive(Debug, PartialEq, Eq, Copy, Clone, Default)]
pub enum Mode {
    #[default]
    Off,
    Random,
    Sync,
    Pawscript,
}

#[derive(Serialize, Debug, Clone, Copy)]
struct Point {
    at: u64,
    pos: u8,
}

struct Track(Vec<Point>);

impl Track {
    fn read(path: &Path) -> Result<Self, String> {
        let error = "Cannot read this .funscript file.";
        let f = File::open(path).map_err(|_| error)?;
        const LIMIT: u64 = 8 * 1024 * 1024;
        if !f.metadata().is_ok_and(|m| m.is_file()) {
            return Err(error.into());
        }
        let mut data = Vec::new();
        f.take(LIMIT + 1)
            .read_to_end(&mut data)
            .map_err(|_| error)?;
        if data.len() as u64 > LIMIT {
            return Err("Script exceeds 8 MB.".into());
        }
        Self::parse(&data)
    }
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let doc: Value =
            serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes))
                .map_err(|_| "Invalid .funscript JSON.")?;
        let list = doc["actions"]
            .as_array()
            .or_else(|| doc["channels"]["stroke"]["actions"].as_array())
            .ok_or("No stroke actions in this script.")?;
        let inverted = doc["inverted"] == true;
        fn number(v: &Value) -> Option<f64> {
            v.as_f64()
                .or_else(|| v.as_str()?.trim().parse().ok())
                .filter(|n| n.is_finite())
        }
        let mut points: Vec<_> = list
            .iter()
            .filter_map(|v| {
                let at = number(&v["at"])?;
                if at < 0. {
                    return None;
                }
                let pos = number(&v["pos"])?.clamp(0., 100.);
                Some(Point {
                    at: at.round() as u64,
                    pos: if inverted { 100. - pos } else { pos }.round() as u8,
                })
            })
            .collect();
        points.sort_by_key(|p| p.at);
        points.dedup_by(|later, earlier| {
            if earlier.at == later.at {
                earlier.pos = later.pos;
                true
            } else {
                false
            }
        });
        if points.len() < 2 {
            return Err("Need at least two distinct timestamps.".into());
        }
        Ok(Self(points))
    }
    fn random(duration: u64) -> Self {
        let mut rng = rand::thread_rng();
        let mut points = vec![Point { at: 0, pos: 0 }];
        let mut at = 0;
        loop {
            at += rng.gen_range(300..=1150);
            if at + 300 >= duration {
                break;
            }
            let pos = if points.len() % 2 == 1 {
                rng.gen_range(35..=95)
            } else {
                rng.gen_range(0..=25)
            };
            points.push(Point { at, pos });
        }
        points.push(Point {
            at: duration,
            pos: 0,
        });
        Self(points)
    }
    fn at(&self, ms: u64, repeat: bool) -> Option<f32> {
        let last = self.0.last()?.at;
        let t = if repeat { ms % last } else { ms };
        let n = self.0.partition_point(|p| p.at < t);
        let b = self.0.get(n)?;
        if t == b.at {
            return Some(b.pos as f32 / 100.);
        }
        let a = self.0.get(n.checked_sub(1)?)?;
        let frac = (t - a.at) as f32 / (b.at - a.at) as f32;
        Some((a.pos as f32 + (b.pos as f32 - a.pos as f32) * frac) / 100.)
    }
    fn save(&self, path: &Path) -> Result<(), String> {
        let doc =
            serde_json::json!({"version":"1.0","range":100,"inverted":false,"actions":self.0});
        std::fs::write(path, doc.to_string()).map_err(|e| e.to_string())
    }
}

#[derive(Default)]
pub struct Player {
    pub mode: Mode,
    pub scripts: Vec<PathBuf>,
    pub match_local: bool,
    pub repeat: bool,
    pub label: String,
    pub level: Option<f32>,
    slide: Option<u64>,
    track: Option<Track>,
    loading: Option<Receiver<Result<(Track, String), String>>>,
}
impl Player {
    pub fn reset(&mut self) {
        self.slide = None;
        self.track = None;
        self.loading = None;
        self.level = None;
        self.label.clear();
    }
    pub fn begin(&mut self, serial: u64, media: &str, duration: u64) {
        if self.slide == Some(serial) {
            return;
        }
        self.reset();
        self.slide = Some(serial);
        match self.mode {
            Mode::Off => {}
            Mode::Random | Mode::Sync => {
                self.track = Some(Track::random(duration));
                self.label = "Random".into();
            }
            Mode::Pawscript => {
                let chosen = self.scripts.choose(&mut rand::thread_rng()).cloned();
                let local = (self.match_local && Path::new(media).is_absolute())
                    .then(|| Path::new(media).with_extension("funscript"));
                self.label = "Loading script…".into();
                let (tx, rx) = mpsc::channel();
                self.loading = Some(rx);
                std::thread::spawn(move || {
                    let result = (|| {
                        let path = match local {
                            Some(p)
                                if p.try_exists()
                                    .map_err(|_| "Cannot check matching script.")? =>
                            {
                                p
                            }
                            _ => chosen.ok_or("No matching script for this slide.")?,
                        };
                        let track = Track::read(&path)?;
                        Ok((
                            track,
                            path.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                        ))
                    })();
                    let _ = tx.send(result);
                });
            }
        }
    }
    pub fn sample(&mut self, ms: u64, energy: Option<f32>) -> Option<f32> {
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(Ok((track, name))) => {
                    self.track = Some(track);
                    self.label = name;
                }
                Ok(Err(err)) => self.label = err,
                Err(TryRecvError::Empty) => return None,
                Err(_) => self.label = "Script load failed.".into(),
            }
            self.loading = None;
        }
        if self.mode == Mode::Sync
            && let Some(value) = energy
        {
            if self.label != "Media sync" {
                self.label = "Media sync".into();
            }
            return Some(value);
        }
        self.track
            .as_ref()?
            // Videos play in full, so a generated pattern can be shorter than its slide.
            .at(ms, self.mode != Mode::Pawscript || self.repeat)
    }
    pub fn save_random(&self, path: &Path) -> Result<(), String> {
        self.track.as_ref().ok_or("No pattern yet.")?.save(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stroke_clock() {
        let track=Track::parse(br#"{"inverted":true,"channels":{"stroke":{"actions":[{"at":500,"pos":200},{"at":-1,"pos":0},{"at":100,"pos":43},{"at":"100","pos":0},{"at":"NaN","pos":1}]}}}"#).unwrap();
        assert_eq!(track.at(0, false), None);
        assert_eq!(track.at(100, false), Some(1.));
        assert_eq!(track.at(300, false), Some(0.5));
        assert_eq!(track.at(500, false), Some(0.));
        assert_eq!(track.at(501, false), None);
        assert_eq!(track.at(800, true), Some(0.5));
        for data in ["", "{}", r#"{"actions":[{"at":4,"pos":1}]}"#] {
            assert!(Track::parse(data.as_bytes()).is_err());
        }
    }
    #[test]
    fn random_pattern_repeats_through_a_long_video() {
        let mut player = Player {
            mode: Mode::Random,
            ..Default::default()
        };
        player.begin(1, "clip.mp4", 5000);
        let level = player.sample(2000, None);
        assert!(level.is_some());
        assert_eq!(player.sample(62_000, None), level);
    }
    #[test]
    fn random_roundtrip() {
        let t = Track::random(35000);
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("example.funscript");
        t.save(&f).unwrap();
        let other = Track::read(&f).unwrap();
        for i in (0..35000).step_by(37) {
            assert_eq!(t.at(i, false), other.at(i, false));
            assert!((0.0..=1.0).contains(&t.at(i, false).unwrap()));
        }
    }
    #[test]
    #[ignore = "optional upstream sample"]
    fn pawscript_sample() {
        let track = Track::read(Path::new(&std::env::var("BOORUCONTROLLER_TEST_PAWSCRIPT").unwrap())).unwrap();
        assert_eq!(track.at(0, false), Some(0.65));
        assert_eq!(track.at(539, false), Some(0.84));
        assert_eq!(track.at(23498, false), Some(0.1));
        assert_eq!(track.at(35967, false), Some(0.52));
    }
}
