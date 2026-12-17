// The decoder only reads local, seekable file descriptors. HTTPS and access
// credentials stay in the Rust process. Two queued frames bound playback memory.
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use rodio::{OutputStream, Sink, buffer::SamplesBuffer};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 30);
const RATE: u32 = 48000;
const SAMPLES: usize = 2 * RATE as usize / 30;
// Compare a fixed sample of the decoded pixels, without reading back a GPU texture.
#[derive(Default)]
struct Activity {
    previous: Vec<eframe::egui::Color32>,
    smoothed: f32,
}
impl Activity {
    fn measure(&mut self, image: &ColorImage) -> f32 {
        let stride = (image.pixels.len() / 761).max(1);
        let sample = image.pixels.iter().step_by(stride).copied();
        let mut diff = 0u32;
        if self.previous.len() == sample.len() {
            for (last, now) in self.previous.iter_mut().zip(sample) {
                diff += last.r().abs_diff(now.r()) as u32
                    + last.g().abs_diff(now.g()) as u32
                    + last.b().abs_diff(now.b()) as u32;
                *last = now;
            }
        } else {
            self.previous.clear();
            self.previous.extend(sample);
        }
        let raw = (diff as f32 / (self.previous.len().max(1) as f32 * 45.)).min(1.);
        self.smoothed += 0.22 * (raw - self.smoothed);
        if self.smoothed < 0.01 {
            0.
        } else {
            self.smoothed
        }
    }
}
struct Frame {
    epoch: u64,
    at_ms: u64,
    energy: f32,
    image: ColorImage,
    sound: Vec<i16>,
}
type Packet = Result<Frame, String>;

/// Plays a session waits for. Clips under 4 s (often 0–3 s Booru GIFs) repeat
/// at least 3 times and for at least 10 s; longer clips play once in full.
pub fn plays_needed(duration_ms: Option<u64>) -> u32 {
    match duration_ms {
        Some(ms) if ms > 0 && ms < 4000 => 10_000u64.div_ceil(ms).max(3) as u32,
        _ => 1,
    }
}
type Children = Arc<Mutex<Option<Vec<Child>>>>;
// (request number, position in ms). The decoder restarts when the number changes.
type SeekRequest = Arc<Mutex<(u64, u64)>>;

fn decoder() -> PathBuf {
    let packaged = std::env::current_exe().unwrap().with_file_name("ffmpeg");
    // Development builds use the vendored copy. Release builds never embed this path.
    #[cfg(debug_assertions)]
    if !packaged.is_file() {
        return PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("packaging/vendor/ffmpeg");
    }
    packaged
}
pub fn format(path: &str) -> Option<&'static str> {
    match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "gif" => Some("gif"),
        "webm" => Some("matroska"),
        "mp4" | "m4v" | "mov" => Some("mov"),
        _ => None,
    }
}
fn inputs(path: &str, post: Option<&str>, children: &Children) -> Result<(File, File), String> {
    let cached = crate::booru::cached(path);
    if path.starts_with("https://") && cached.is_none() {
        let temp = tempfile::NamedTempFile::new()
            .map_err(|_| "Cannot allocate temporary media storage.")?;
        let audio = temp.reopen().map_err(|_| "Cannot open audio input.")?;
        // Keep open descriptors for FFmpeg, but remove the temporary path immediately.
        let (mut video, temp_path) = temp.into_parts();
        drop(temp_path);
        crate::booru::download_clip(path, post, &mut video, || {
            children.lock().unwrap().is_none()
        })?;
        Ok((video, audio))
    } else {
        let local = cached.unwrap_or_else(|| path.into());
        let open = || File::open(&local).map_err(|_| "Cannot open this media file.");
        Ok((open()?, open()?))
    }
}
fn start(
    file: &mut File,
    format: &str,
    audio: bool,
    offset_ms: u64,
    children: &Children,
) -> Result<ChildStdout, String> {
    file.rewind().map_err(|_| "Could not rewind media.")?;
    let mut cmd = Command::new(decoder());
    cmd.args([
        "-nostdin",
        "-v",
        "error",
        "-protocol_whitelist",
        "fd",
        "-threads",
        "3",
        "-ss",
        &format!("{:.3}", offset_ms as f64 / 1000.),
        "-f",
        format,
        "-i",
        "fd:",
    ]);
    if audio {
        cmd.args([
            "-map", "0:a:0", "-vn", "-ac", "2", "-ar", "48000", "-f", "s16le", "pipe:1",
        ]);
    } else {
        cmd.args([
            "-map",
            "0:v:0",
            "-an",
            "-vf",
            "fps=30,scale=w='min(1280,iw)':h='min(800,ih)':force_original_aspect_ratio=decrease",
            "-c:v",
            "ppm",
            "-f",
            "image2pipe",
            "pipe:1",
        ]);
    }
    let mut guard = children.lock().unwrap();
    let processes = guard.as_mut().ok_or("Playback closed.")?;
    let mut child = cmd
        .stdin(file.try_clone().map_err(|_| "Cannot read media.")?)
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| "Could not start the bundled FFmpeg player.")?;
    let pipe = child.stdout.take().unwrap();
    processes.push(child);
    Ok(pipe)
}
fn stop(children: &Children, close: bool) {
    let mut guard = children.lock().unwrap();
    if let Some(list) = guard.as_mut() {
        for mut child in list.drain(..) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    if close {
        *guard = None;
    }
}
fn pixels(input: &mut impl BufRead) -> Result<Option<ColorImage>, String> {
    let err = "Cannot read the next video frame.";
    let mut line = String::new();
    if input.read_line(&mut line).map_err(|_| err)? == 0 {
        return Ok(None);
    }
    if line != "P6\n" {
        return Err(err.into());
    }
    line.clear();
    input.read_line(&mut line).map_err(|_| err)?;
    let mut dims = line
        .split_whitespace()
        .filter_map(|s| s.parse::<usize>().ok());
    let (w, h) = (dims.next().ok_or(err)?, dims.next().ok_or(err)?);
    if !(1..=1280).contains(&w) || !(1..=800).contains(&h) {
        return Err(err.into());
    }
    line.clear();
    input.read_line(&mut line).map_err(|_| err)?;
    if line != "255\n" {
        return Err(err.into());
    }
    let mut data = vec![0; w * h * 3];
    input.read_exact(&mut data).map_err(|_| err)?;
    Ok(Some(ColorImage::from_rgb([w, h], &data)))
}
// Reads "Duration: 00:01:02.50" from FFmpeg's description of the input.
fn probe(file: &mut File, format: &str) -> Option<u64> {
    file.rewind().ok()?;
    let out = Command::new(decoder())
        .args(["-nostdin", "-hide_banner", "-protocol_whitelist", "fd", "-f", format, "-i", "fd:"])
        .stdin(file.try_clone().ok()?)
        .stdout(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    let time = text.split("Duration: ").nth(1)?.split(',').next()?;
    let mut parts = time.split(':').map(|p| p.trim().parse::<f64>().ok());
    let (h, m, s) = (parts.next()??, parts.next()??, parts.next()??);
    Some(((h * 3600. + m * 60. + s) * 1000.) as u64).filter(|ms| *ms > 0)
}
fn play(
    path: &str,
    post: Option<&str>,
    format: &str,
    ctx: &Context,
    tx: &SyncSender<Packet>,
    children: &Children,
    seek: &SeekRequest,
    duration: &AtomicU64,
) -> Result<(), String> {
    let (mut video, mut audio) = inputs(path, post, children)?;
    if let Some(ms) = probe(&mut video, format) {
        duration.store(ms, Ordering::Relaxed);
    }
    let mut has_audio = format != "gif";
    let (mut epoch, mut offset) = (0, 0);
    loop {
        let mut frames = BufReader::new(start(&mut video, format, false, offset, children)?);
        let mut pcm = if has_audio {
            start(&mut audio, format, true, offset, children).ok()
        } else {
            None
        };
        let mut sought = false;
        let mut count = 0u64;
        let mut activity = Activity::default();
        while let Some(image) = pixels(&mut frames)? {
            let mut sound = Vec::new();
            if let Some(reader) = pcm.as_mut() {
                let mut bytes = [0u8; SAMPLES * 2];
                let mut n = 0;
                while n < bytes.len() {
                    match reader.read(&mut bytes[n..]) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => n += read,
                    }
                }
                if n == 0 {
                    if count == 0 && offset == 0 {
                        has_audio = false;
                    }
                    pcm = None;
                } else {
                    sound = bytes[..n]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| i16::from_le_bytes([b[0], b[1]]))
                        .collect();
                }
            }
            if tx
                .send(Ok(Frame {
                    epoch,
                    at_ms: offset + count * 1000 / 30,
                    energy: activity.measure(&image),
                    image,
                    sound,
                }))
                .is_err()
            {
                return Ok(());
            }
            ctx.request_repaint();
            count += 1;
            let request = *seek.lock().unwrap();
            if request.0 != epoch {
                (epoch, offset) = request;
                sought = true;
                break;
            }
        }
        stop(children, false);
        if sought {
            continue;
        }
        if count == 0 && offset == 0 {
            return Err("This clip could not be decoded. Try a different original file.".into());
        }
        if offset == 0 && duration.load(Ordering::Relaxed) == 0 {
            duration.store(count * 1000 / 30, Ordering::Relaxed);
        }
        // Loop from the start, also after a seek near the end.
        offset = 0;
    }
}

pub struct Movie {
    children: Children,
    seek: SeekRequest,
    duration: Arc<AtomicU64>,
    shown_epoch: u64,
    position: u64,
    // Completed plays: counted when the clock wraps within one seek request.
    plays: u32,
    last: Option<(u64, u64)>,
    /// A clip of one frame, which has no motion to wait for.
    pub still: bool,
    frames: Receiver<Packet>,
    next: Option<Instant>,
    presented: Option<(Instant, u64, f32)>,
    pub has_sound: bool,
    /// True once the clip is known to have no audio track (GIFs from the start).
    pub silent: bool,
    output: Option<(OutputStream, Sink)>,
    pub audio_error: bool,
}
impl Drop for Movie {
    fn drop(&mut self) {
        stop(&self.children, true);
    }
}

pub fn validate(ctx: &Context, key: String, format: &'static str, cancelled: impl Fn() -> bool) -> Result<(), String> {
    let movie = Movie::new(ctx.clone(), key, format, None);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !cancelled() && Instant::now() < deadline {
        match movie.frames.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => return result.map(|_| ()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Err("Could not decode the first video frame.".into())
}
impl Movie {
    pub fn clock(&self) -> Option<(u64, f32)> {
        let (shown, at, energy) = self.presented?;
        (shown.elapsed() <= Duration::from_millis(200)).then_some((at, energy))
    }

    /// Clip length in ms, once known.
    pub fn duration(&self) -> Option<u64> {
        Some(self.duration.load(Ordering::Relaxed)).filter(|ms| *ms > 0)
    }
    /// True once the clip has played in full, short clips a few times.
    pub fn finished(&self) -> bool {
        self.plays >= plays_needed(self.duration())
    }
    /// Seconds until the clip finishes its plays, once its length is known.
    pub fn time_left(&self) -> Option<f32> {
        let total = self.duration()?;
        let later = plays_needed(Some(total)).saturating_sub(self.plays + 1) as u64;
        Some((later * total + total.saturating_sub(self.position)) as f32 / 1000.)
    }
    /// Starts counting plays again, for a new slide that keeps the same clip.
    pub fn count_again(&mut self) {
        self.plays = 0;
    }
    /// Timestamp of the frame on screen.
    pub fn position(&self) -> u64 {
        self.position
    }
    pub fn seek(&mut self, ms: u64) {
        let mut request = self.seek.lock().unwrap();
        *request = (request.0 + 1, ms);
        self.position = ms;
        self.next = None;
        self.presented = None;
        if let Some((_, sink)) = &self.output {
            sink.clear();
        }
    }

    pub fn new(ctx: Context, path: String, format: &'static str, post: Option<String>) -> Self {
        let (tx, frames) = mpsc::sync_channel(2);
        let children = Arc::new(Mutex::new(Some(vec![])));
        let workers = children.clone();
        let seek = SeekRequest::default();
        let duration = Arc::new(AtomicU64::new(0));
        let (seek_worker, duration_worker) = (seek.clone(), duration.clone());
        std::thread::spawn(move || {
            let result = play(
                &path,
                post.as_deref(),
                format,
                &ctx,
                &tx,
                &workers,
                &seek_worker,
                &duration_worker,
            );
            stop(&workers, true);
            if let Err(err) = result {
                let _ = tx.send(Err(err));
                ctx.request_repaint();
            }
        });
        Self {
            children,
            seek,
            duration,
            shown_epoch: 0,
            position: 0,
            plays: 0,
            last: None,
            still: false,
            frames,
            next: None,
            presented: None,
            has_sound: false,
            silent: format == "gif",
            output: None,
            audio_error: false,
        }
    }
    pub fn update(
        &mut self,
        ctx: &Context,
        texture: &mut Option<TextureHandle>,
        paused: bool,
        volume: f32,
    ) -> Result<(), String> {
        let muted = volume <= 0.;
        if muted {
            self.output = None;
        }
        let epoch = self.seek.lock().unwrap().0;
        // A paused clip still shows the first frame after a seek.
        let seeking = self.shown_epoch != epoch;
        if paused && texture.is_some() && !seeking {
            if let Some((_, sink)) = &self.output {
                sink.pause();
            }
            self.next = None;
            self.presented = None;
            return Ok(());
        }
        let now = Instant::now();
        if let Some((_, sink)) = &self.output {
            sink.play();
        }
        let due = self.next.unwrap_or(now);
        if now < due {
            ctx.request_repaint_after(due - now);
            return Ok(());
        }
        let frame = loop {
            match self.frames.try_recv() {
                Ok(f) => {
                    let f = f?;
                    if f.epoch == epoch {
                        break f;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(15));
                    return Ok(());
                }
                Err(_) => return Err("Playback stopped.".into()),
            }
        };
        self.shown_epoch = epoch;
        if self.last.is_some_and(|(e, at)| e == frame.epoch && frame.at_ms < at) {
            self.plays += 1;
        }
        self.still = self.last == Some((frame.epoch, frame.at_ms));
        self.last = Some((frame.epoch, frame.at_ms));
        if frame.epoch == 0 && frame.at_ms == 0 && frame.sound.is_empty() && !self.has_sound {
            self.silent = true;
        }
        self.position = frame.at_ms;
        if !frame.sound.is_empty() {
            self.has_sound = true;
            if !muted && !paused {
                if self.output.is_none() && !self.audio_error {
                    self.output = OutputStream::try_default()
                        .ok()
                        .and_then(|(stream, handle)| Some((stream, Sink::try_new(&handle).ok()?)));
                    self.audio_error = self.output.is_none();
                }
                if let Some((_, sink)) = &self.output
                    && sink.len() < 4
                {
                    sink.set_volume(volume);
                    sink.append(SamplesBuffer::new(2, RATE, frame.sound));
                }
            }
        }
        self.presented = Some((now, frame.at_ms, frame.energy));
        if let Some(t) = texture {
            t.set(frame.image, TextureOptions::LINEAR);
        } else {
            *texture = Some(ctx.load_texture("motion", frame.image, TextureOptions::LINEAR));
        }
        let next = (due + FRAME).max(now);
        self.next = Some(next);
        ctx.request_repaint_after(next - now);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    fn frame(movie: &Movie) -> Frame {
        movie
            .frames
            .recv_timeout(Duration::from_secs(25))
            .expect("decoder response")
            .expect("frame")
    }
    pub(crate) fn fixture(dir: &std::path::Path, ext: &str) -> String {
        let file = dir.join(format!("demo.{ext}"));
        let bytes: &[u8] = match ext {
            "gif" => include_bytes!("../tests/fixtures/demo.gif"),
            "mp4" => include_bytes!("../tests/fixtures/demo.mp4"),
            "webm" => include_bytes!("../tests/fixtures/demo.webm"),
            _ => unreachable!(),
        };
        std::fs::write(&file, bytes).unwrap();
        file.to_str().unwrap().to_owned()
    }
    #[test]
    fn animated_frames_loop_and_audio_decodes() {
        let dir = tempfile::tempdir().unwrap();
        for ext in ["gif", "mp4", "webm"] {
            let path = fixture(dir.path(), ext);
            let movie = Movie::new(
                Context::default(),
                path.clone(),
                format(&path).unwrap(),
                None,
            );
            let first = frame(&movie);
            assert_eq!(first.image.size, [160, 96]);
            assert_eq!((first.at_ms, first.energy), (0, 0.));
            assert_eq!(first.sound.iter().any(|s| *s != 0), ext == "mp4");
            let frames = (0..36).map(|_| frame(&movie)).collect::<Vec<_>>();
            assert_ne!(first.image.pixels, frames[10].image.pixels);
            assert_eq!(frames[10].at_ms, 366);
            assert!(frames.iter().any(|f| f.energy > 0.));
            assert!(frames[26..].iter().any(|f| f.at_ms == 0 && f.energy == 0.));
            assert!(
                frames[26..]
                    .iter()
                    .any(|f| f.image.pixels == first.image.pixels)
            );
        }
    }
    #[test]
    fn single_frame_gif_is_a_picture() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("still.gif");
        let delay = image::Delay::from_numer_denom_ms(40, 1);
        image::codecs::gif::GifEncoder::new(File::create(&path).unwrap())
            .encode_frame(image::Frame::from_parts(image::RgbaImage::new(20, 20), 0, 0, delay))
            .unwrap();
        let ctx = Context::default();
        let mut movie = Movie::new(ctx.clone(), path.to_str().unwrap().into(), "gif", None);
        let mut texture = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !movie.still && Instant::now() < deadline {
            movie.update(&ctx, &mut texture, false, 0.).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(movie.still);
    }
    #[test]
    fn short_clips_repeat() {
        assert_eq!(plays_needed(None), 1);
        assert_eq!(plays_needed(Some(0)), 1);
        assert_eq!(plays_needed(Some(400)), 25);
        assert_eq!(plays_needed(Some(1000)), 10);
        assert_eq!(plays_needed(Some(3999)), 3);
        assert_eq!(plays_needed(Some(4000)), 1);
    }
    #[test]
    fn seek_restarts_at_the_requested_time() {
        let dir = tempfile::tempdir().unwrap();
        for ext in ["gif", "mp4", "webm"] {
            let path = fixture(dir.path(), ext);
            let mut movie = Movie::new(Context::default(), path.clone(), format(&path).unwrap(), None);
            let first = frame(&movie);
            assert!(movie.duration().is_some_and(|ms| (900..=1100).contains(&ms)), "{ext}");
            movie.seek(500);
            let next = (0..40).map(|_| frame(&movie)).find(|f| f.epoch == 1).expect(ext);
            assert_eq!(next.at_ms, 500, "{ext}");
            assert_ne!(next.image.pixels, first.image.pixels, "{ext}");
        }
    }
    #[test]
    fn preview_pauses_resumes_and_closes() {
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "gif");
        let ctx = Context::default();
        let mut p = crate::library::Preview::default();
        let poll = |p: &mut crate::library::Preview, paused: bool| {
            let _ = ctx.run(Default::default(), |ctx| p.update(ctx, Some(&path), paused));
        };
        let deadline = Instant::now() + Duration::from_secs(8);
        while p.texture.is_none() && Instant::now() < deadline {
            poll(&mut p, false);
            std::thread::sleep(Duration::from_millis(10));
        }
        let movie = p.movie.as_ref().unwrap();
        let children = movie.children.clone();
        assert!(movie.next.is_some());
        assert_eq!(movie.clock(), Some((0, 0.)));
        poll(&mut p, true);
        assert!(p.movie.as_ref().unwrap().next.is_none());
        assert_eq!(p.movie.as_ref().unwrap().clock(), None);
        std::thread::sleep(Duration::from_millis(100));
        poll(&mut p, false);
        assert!(p.movie.as_ref().unwrap().next.is_some());
        p.update(&ctx, None, false);
        assert!(children.lock().unwrap().is_none() && p.texture.is_none());
    }
    #[test]
    #[ignore = "live e621 media"]
    fn live_motion() {
        use crate::booru::{self, ApiLogin, Site};
        for tag in ["landscape type:webm", "landscape type:gif"] {
            let results = booru::search(
                Site::E621,
                &format!("{tag} rating:s"),
                5,
                &ApiLogin::default(),
            )
            .unwrap();
            let path = results
                .iter()
                .find(|p| format(p).is_some())
                .expect("a motion result");
            let fmt = format(path).unwrap();
            println!("{tag} -> {fmt}");
            let movie = Movie::new(Context::default(), path.clone(), fmt, None);
            let first = frame(&movie);
            assert!((0..75).any(|_| frame(&movie).image.pixels != first.image.pixels));
        }
    }
}
