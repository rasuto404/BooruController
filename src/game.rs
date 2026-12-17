use rand::{Rng, seq::SliceRandom};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Edge,
    Endurance,
    Slideshow,
}
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Mood {
    Gentle,
    Average,
    Evil,
}
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Pulse {
    Circle,
    Background,
    Off,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Options {
    pub mode: Mode,
    pub mood: Mood,
    pub minutes: u32,
    pub chance: u8,
    pub stops: bool,
    pub go: f32,
    pub rest: f32,
    pub slides: [u32; 2],
    pub cycle: bool,
    pub cycle_secs: [u32; 2],
    pub show_rest: bool,
    pub timer: bool,
    pub tick: bool,
    pub pulse: Pulse,
    pub quiet_end: bool,
    pub full_end: bool,
    pub colors: [[u8; 3]; 2],
    pub shuffle: bool,
    pub music: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::Edge,
            mood: Mood::Average,
            minutes: 30,
            chance: 50,
            stops: true,
            go: 1.,
            rest: 1.,
            slides: [20, 40],
            cycle: false,
            cycle_secs: [10, 10],
            show_rest: false,
            timer: true,
            tick: false,
            pulse: Pulse::Circle,
            quiet_end: false,
            full_end: false,
            colors: [[16, 21, 32], [36, 20, 30]],
            shuffle: true,
            music: true,
        }
    }
}
#[derive(Deserialize, Clone, Debug)]
pub struct Cue {
    pub msg: String,
    pub min: f32,
    pub max: f32,
    pub rate: f32,
}
pub type Cues = BTreeMap<String, Vec<Cue>>;
pub fn cues() -> Cues {
    serde_json::from_str(include_str!("../assets/original-cues.json")).expect("embedded cues")
}
#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Phase {
    First,
    Go,
    Rest,
    Round,
    Finish,
    Done,
    Denied,
    Slide,
}
use Phase::*;
pub struct Game {
    pub opts: Options,
    pub phase: Phase,
    pub message: String,
    pub rate: f32,
    pub paused: bool,
    pub elapsed: f32,
    pub phase_time: f32,
    pub slide_serial: u64,
    pub length: f32,
    pub warn: bool,
    pub round: u32,
    pub picture_time: f32,
    pub deck: Vec<String>,
    pub pos: usize,
    pub end_pic: Option<String>,
    target: f32,
    round_start: f32,
    rounds: u32,
    final_go: bool,
    bank: Cues,
}
impl Game {
    pub fn new(o: Options, mut pics: Vec<String>, end_pic: Option<String>, bank: Cues) -> Self {
        let mut rng = rand::thread_rng();
        let (target, rounds) = match o.mode {
            Mode::Edge => (o.minutes as f32 * 60. * rng.gen_range(0.8..1.2), 0),
            Mode::Slideshow => (f32::INFINITY, 0),
            Mode::Endurance => match o.mood {
                Mood::Gentle => (rng.gen_range(1440.0..2160.), rng.gen_range(0..=3)),
                Mood::Average => (rng.gen_range(1440.0..2160.), rng.gen_range(0..=8)),
                Mood::Evil => (rng.gen_range(720.0..4320.), rng.gen_range(0..=15)),
            },
        };
        if o.shuffle {
            pics.shuffle(&mut rng)
        }
        let phase = if o.mode == Mode::Slideshow {
            Slide
        } else {
            First
        };
        let mut me = Self {
            opts: o,
            phase,
            message: String::new(),
            rate: 0.,
            paused: false,
            elapsed: 0.,
            phase_time: 0.,
            slide_serial: 0,
            length: 0.,
            warn: false,
            round: 0,
            picture_time: 0.,
            deck: pics,
            pos: 0,
            end_pic,
            target,
            round_start: 0.,
            rounds,
            final_go: false,
            bank,
        };
        me.enter(phase);
        me
    }
    pub fn done(&self) -> bool {
        matches!(self.phase, Done | Denied)
    }
    pub fn rest(&self) -> bool {
        matches!(self.phase, Rest | Round)
    }
    pub fn image(&self) -> Option<&str> {
        if self.done() || (self.rest() && !self.opts.show_rest) {
            return None;
        }
        if self.phase == Finish && self.end_pic.is_some() {
            return self.end_pic.as_deref();
        }
        self.deck.get(self.pos).map(String::as_str)
    }
    pub fn skip(&mut self, back: bool) {
        if self.deck.is_empty() {
            return;
        }
        let n = self.deck.len();
        self.pos = (self.pos + if back { n - 1 } else { 1 }) % n;
        self.picture_time = 0.;
        if self.phase == Slide {
            self.enter(Slide)
        }
    }
    pub fn block(&mut self, key: &str) {
        if self.end_pic.as_deref() == Some(key) {
            self.end_pic = None
        }
        self.deck.retain(|x| x != key);
        if self.phase == Slide {
            self.enter(Slide);
        }
        if self.pos >= self.deck.len() {
            self.pos = 0
        }
    }
    pub fn power(&self) -> f32 {
        if self.paused || self.done() || self.rest() || self.phase == Slide {
            0.
        } else if self.phase == Finish && self.opts.full_end {
            1.
        } else {
            (self.rate / 5.).clamp(0., 1.)
        }
    }
    /// Whether the pace indicator is lit, or None while there is no pace to show.
    pub fn beat(&self) -> Option<bool> {
        let quiet = self.paused || (self.phase == Finish && self.opts.quiet_end);
        (self.rate > 0. && !quiet).then(|| (self.phase_time * self.rate).fract() < 0.23)
    }
    fn enter(&mut self, p: Phase) {
        let mut rng = rand::thread_rng();
        self.phase = p;
        self.phase_time = 0.;
        self.picture_time = 0.;
        self.rate = 0.;
        self.warn = false;
        let o = &self.opts;
        let key = match p {
            First => "first",
            Go => "go",
            Rest => "stop",
            Finish => "finish",
            Round => match o.mood {
                Mood::Gentle => "gentle",
                Mood::Average => "average",
                Mood::Evil if self.rounds - self.round >= 6 && rng.gen_ratio(1, 3) => "long",
                Mood::Evil => "evil",
            },
            Done | Denied => {
                self.message = if p == Denied {
                    self.bank["noCum"][0].msg.clone()
                } else {
                    "Session complete. Take a break.".into()
                };
                return;
            }
            Slide => {
                self.slide_serial += 1;
                self.length = rng.gen_range(o.slides[0]..=o.slides[1].max(o.slides[0])) as f32;
                return;
            }
        };
        let c = self.bank[key].choose(&mut rng).unwrap();
        self.message = c.msg.clone();
        let fraction = (self.elapsed - self.round_start) / self.target;
        let speed = if fraction > 0.75 {
            1.5
        } else if fraction > 0.5 {
            1.25
        } else {
            1.
        };
        let mult = match p {
            First => o.go,
            Rest => speed * o.rest,
            Round => o.rest,
            Go => speed * o.go,
            _ => 1.,
        };
        self.length = rng.gen_range(c.min..=c.max) / mult.clamp(0.25, 4.5);
        self.rate = c.rate * rng.gen_range(0.8..1.2);
        if o.mode == Mode::Endurance && p == Finish {
            self.length += 20.;
        }
        self.final_go = p == Go && fraction >= 1.;
        let possible = o.mode == Mode::Endurance || o.chance > 0;
        self.warn = p == Go
            && possible
            && ((self.final_go && self.round >= self.rounds)
                || (fraction > 0.5
                    && (o.mode == Mode::Edge || o.mood != Mood::Gentle)
                    && rng.gen_bool(0.1)));
    }
    pub fn advance(&mut self) {
        if self.done() {
            return;
        }
        let mut rng = rand::thread_rng();
        let p = match self.phase {
            Slide => Slide,
            Finish => Done,
            Go if self.final_go => {
                if self.round < self.rounds {
                    self.round += 1;
                    self.target = rng.gen_range(300.0..900.);
                    self.round_start = self.elapsed;
                    Round
                } else if self.opts.mode == Mode::Endurance
                    || rng.gen_range(0..100) < self.opts.chance
                {
                    Finish
                } else if self.opts.chance == 0 {
                    Done
                } else {
                    Denied
                }
            }
            First | Go if self.opts.stops => Rest,
            _ => Go,
        };
        self.enter(p);
        if self.image().is_some()
            && !(p == Finish && self.end_pic.is_some())
            && !self.deck.is_empty()
        {
            self.pos = (self.pos + 1) % self.deck.len()
        }
    }
    /// `clip` is Some(true) while a clip on screen has not finished playing and
    /// Some(false) once it has. A playing clip keeps the phase from ending, and a
    /// finished clip ends its slide, so videos are watched in full.
    pub fn update(&mut self, delta: f32, clip: Option<bool>) -> bool {
        if self.paused || self.done() {
            return false;
        }
        if delta > 2.0 {
            self.paused = true;
            return false;
        }
        let before = (self.phase_time * self.rate) as u32;
        self.phase_time += delta;
        self.elapsed += delta;
        self.picture_time += delta;
        let time_up = self.phase_time >= self.length && clip != Some(true);
        if time_up || (self.phase == Slide && clip == Some(false)) {
            self.advance();
            return false;
        }
        if self.opts.cycle
            && clip != Some(true)
            && self.phase != Slide
            && self.image().is_some()
            && !(self.phase == Finish && self.end_pic.is_some())
            && self.picture_time >= self.opts.cycle_secs[usize::from(self.phase == Finish)] as f32
        {
            self.skip(false)
        }
        before != (self.phase_time * self.rate) as u32
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn game(mode: Mode) -> Game {
        Game::new(
            Options {
                mode,
                shuffle: false,
                ..Default::default()
            },
            vec!["a".into(), "b".into()],
            None,
            cues(),
        )
    }
    #[test]
    fn normal() {
        let mut g = game(Mode::Edge);
        assert!(g.power() > 0. && g.beat() == Some(true));
        g.advance();
        assert_eq!(g.phase, Rest);
        assert_eq!(g.power(), 0.);
        g.paused = true;
        g.update(1., None);
        assert_eq!(g.elapsed, 0.);
        g.paused = false;
        g.advance();
        assert_eq!(g.phase, Go);
        assert_eq!(g.image(), Some("b"));
    }
    #[test]
    fn outcome() {
        for chance in [0, 100] {
            let mut g = game(Mode::Edge);
            g.opts.chance = chance;
            g.opts.stops = false;
            g.elapsed = g.target + 1.;
            g.advance();
            assert_eq!(g.warn, chance > 0);
            g.advance();
            if chance > 0 {
                assert_eq!(g.phase, Finish);
                g.advance()
            }
            assert!(g.done());
            assert_eq!(g.power(), 0.)
        }
    }
    #[test]
    fn endurance() {
        let mut g = game(Mode::Endurance);
        g.rounds = 1;
        g.opts.stops = false;
        g.elapsed = g.target + 1.;
        g.advance();
        g.advance();
        assert_eq!(g.phase, Round);
        assert_eq!(g.round, 1);
        g.elapsed += 901.;
        g.advance();
        g.advance();
        assert_eq!(g.phase, Finish)
    }
    #[test]
    fn slides() {
        let mut g = game(Mode::Slideshow);
        g.skip(true);
        assert_eq!(g.image(), Some("b"));
        g.advance();
        assert_eq!(g.image(), Some("a"));
        g.block("a");
        assert_eq!(g.image(), Some("b"));
        g.block("b");
        g.skip(true);
        assert_eq!(g.image(), None);
        assert_eq!(g.power(), 0.)
    }
    #[test]
    fn clips_play_in_full() {
        let mut g = game(Mode::Slideshow);
        g.phase_time = g.length + 5.;
        g.update(0.1, Some(true));
        assert_eq!((g.slide_serial, g.image()), (1, Some("a")));
        g.update(0.1, Some(false));
        assert_eq!((g.slide_serial, g.image()), (2, Some("b")));
        let mut g = game(Mode::Edge);
        g.phase_time = g.length + 1.;
        g.update(0.1, Some(true));
        assert_eq!(g.phase, First);
        g.update(0.1, None);
        assert_eq!(g.phase, Rest);
    }
    #[test]
    fn sleep() {
        let mut g = game(Mode::Edge);
        g.update(10., None);
        assert!(g.paused && g.beat().is_none());
        assert_eq!(g.power(), 0.)
    }
}
