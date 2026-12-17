//! Installs and runs the Spotify Soloist receiver and controls its loopback API.

use std::{
    fs::{self, DirBuilder},
    io::{ErrorKind, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

pub const KEY_PAGE: &str = "https://developer.spotify.com/dashboard/soloist";
pub const DOWNLOAD_PAGE: &str =
    "https://developer.spotify.com/personal/documentation/soloist/reference/downloads-and-updates";
const MACOS_ARCHIVE: &str =
    "https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz";
pub const DEVICE_NAME: &str = "Controller";
const SOCKET_POLL: Duration = Duration::from_millis(50);

pub enum Event {
    Installed,
    Ready,
    Paired(bool),
    Playback(Playback),
    CommandFailed,
    Ended(Option<String>),
}

pub enum Launch {
    Install,
    Playback { executable: PathBuf, key: String },
}

#[derive(Default)]
pub struct Playback {
    pub track: Option<Track>,
    pub position_ms: u32,
    pub playing: bool,
    pub volume: Option<u16>,
}

pub struct Track {
    pub uri: String,
    pub name: String,
    pub creator: String,
    pub duration_ms: u32,
}

pub enum Request {
    SetPlaying(bool),
    Previous,
    Next,
    Seek(u32),
    SetVolume(u16),
    Quit,
}

pub struct Client {
    tx: Sender<Request>,
    pub events: Receiver<Event>,
    worker: Option<JoinHandle<()>>,
}

impl Client {
    pub fn send(&self, request: Request) {
        let _ = self.tx.send(request);
    }

    #[cfg(test)]
    pub fn test_client() -> (Self, Sender<Event>) {
        let (tx, _) = mpsc::channel();
        let (sender, events) = mpsc::channel();
        (
            Self {
                tx,
                events,
                worker: None,
            },
            sender,
        )
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.send(Request::Quit);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn support_dir() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("HOME")?)
            .join("Library/Application Support/BooruController/Soloist"),
    )
}

pub fn default_executable() -> Option<PathBuf> {
    Some(support_dir()?.join("bin/soloist")).filter(|path| path.is_file())
}

pub fn has_saved_key() -> bool {
    support_dir().is_some_and(|dir| dir.join("data/credentials/api_key").is_file())
}

pub fn start(ctx: eframe::egui::Context, launch: Launch) -> Result<Client, String> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("Could not locate your home folder.")?);
    let support = support_dir().ok_or("Could not locate Spotify's local data folder.")?;
    let data = support.join("data");
    let cache = home.join("Library/Caches/BooruController/Soloist");
    let (tx, requests) = mpsc::channel();
    let (events_tx, events) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("spotify-soloist".into())
        .spawn(move || {
            let emit = |event| {
                let _ = events_tx.send(event);
                ctx.request_repaint();
            };
            let result = match launch {
                Launch::Install => install(&support.join("bin"), &requests).map(|installed| {
                    if installed {
                        emit(Event::Installed);
                    }
                }),
                Launch::Playback { executable, key } => {
                    run(&executable, &data, &cache, key, &requests, &emit)
                }
            };
            emit(Event::Ended(result.err()));
        })
        .map_err(|_| "Could not start the Spotify worker.".to_string())?;
    Ok(Client {
        tx,
        events,
        worker: Some(worker),
    })
}

fn install(bin: &Path, requests: &Receiver<Request>) -> Result<bool, String> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err("Spotify provides this Mac download for Apple Silicon.".into());
    }
    fs::create_dir_all(bin)
        .map_err(|_| "Could not create the Spotify Soloist installation folder.")?;
    let staging =
        tempfile::tempdir_in(bin).map_err(|_| "Could not prepare the Soloist download.")?;
    let archive = staging.path().join("soloist.tar.gz");
    let mut download = Command::new("/usr/bin/curl")
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "60",
            "--max-filesize",
            "67108864",
            "--output",
        ])
        .arg(&archive)
        .arg(MACOS_ARCHIVE)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not start the Spotify Soloist download.")?;
    loop {
        if matches!(
            requests.try_recv(),
            Ok(Request::Quit) | Err(TryRecvError::Disconnected)
        ) {
            let _ = download.kill();
            let _ = download.wait();
            return Ok(false);
        }
        match download.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) => thread::sleep(SOCKET_POLL),
            _ => {
                let _ = download.kill();
                let _ = download.wait();
                return Err("Could not download Soloist from Spotify. Check your internet connection and retry.".into());
            }
        }
    }
    install_archive(
        &archive,
        &staging.path().join("soloist"),
        &bin.join("soloist"),
    )?;
    Ok(true)
}

fn install_archive(archive: &Path, candidate: &Path, destination: &Path) -> Result<(), String> {
    let output = fs::File::create_new(candidate)
        .map_err(|_| "Could not stage the Spotify Soloist executable.")?;
    let extracted = Command::new("/usr/bin/tar")
        .arg("-xOf")
        .arg(archive)
        .arg("soloist")
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(Stdio::null())
        .status();
    if !extracted.is_ok_and(|status| status.success()) {
        return Err("Spotify’s download did not contain a Soloist executable.".into());
    }
    if !spotify_signed(candidate) {
        return Err("The download did not pass Spotify’s code signature check.".into());
    }
    fs::set_permissions(candidate, fs::Permissions::from_mode(0o755))
        .and_then(|()| fs::rename(candidate, destination))
        .map_err(|_| "Could not install the verified Spotify Soloist executable.".into())
}

fn spotify_signed(executable: &Path) -> bool {
    Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "-R=identifier \"com.spotify.soloist\" and anchor apple generic and certificate leaf[subject.OU] = \"2FNC3A47ZF\""])
        .arg(executable)
        .stdout(Stdio::null()).stderr(Stdio::null()).status()
        .is_ok_and(|status| status.success())
}

fn run(
    executable: &Path,
    data: &Path,
    cache: &Path,
    key: String,
    requests: &Receiver<Request>,
    emit: &impl Fn(Event),
) -> Result<(), String> {
    if !spotify_signed(executable) {
        return Err(
            "Install Spotify Soloist or choose the official Spotify-signed executable.".into(),
        );
    }
    for dir in [data, cache] {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|_| "Could not create Soloist's local storage.")?;
    }
    if !key.trim().is_empty() {
        save_key(executable, data, &key)?;
    }
    drop(key);

    let child = Command::new(executable)
        .args([
            "--device-name",
            DEVICE_NAME,
            "--ws",
            "127.0.0.1:0",
            "--data-dir",
        ])
        .arg(data)
        .arg("--cache-dir")
        .arg(cache)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not launch Spotify Soloist.")?;
    let mut soloist = Soloist(child);
    let started = Instant::now();
    let mut socket = loop {
        if matches!(
            requests.try_recv(),
            Ok(Request::Quit) | Err(TryRecvError::Disconnected)
        ) {
            return Ok(());
        }
        soloist.check_running()?;
        if let Some(port) = soloist_port(data, soloist.0.id()) {
            break connect(port)?;
        }
        if started.elapsed() >= Duration::from_secs(10) {
            return Err("Soloist started without its local playback controls. Stop any duplicate Soloist instance and retry.".into());
        }
        thread::sleep(SOCKET_POLL);
    };
    emit(Event::Ready);
    control(&mut socket, &mut soloist, requests, emit)
}

fn save_key(executable: &Path, data: &Path, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.len() > 4096 || key.chars().any(char::is_whitespace) || key.contains('\0') {
        return Err("Paste one Soloist API key from the Spotify developer dashboard.".into());
    }
    let mut setup = Command::new(executable)
        .args(["setup-api-key", "--data-dir"])
        .arg(data)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not open Soloist's API key setup.")?;
    let written = setup
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(key.as_bytes());
    let status = setup.wait();
    if written.is_err() || !status.is_ok_and(|status| status.success()) {
        return Err("Soloist could not save the key. Check the key and use the current Spotify Soloist release.".into());
    }
    Ok(())
}

struct Soloist(Child);

impl Soloist {
    fn check_running(&mut self) -> Result<(), String> {
        match self.0.try_wait() {
            Ok(None) => Ok(()),
            Ok(Some(status)) => Err(soloist_exit_message(status).into()),
            Err(_) => Err("Could not check the Spotify Soloist process.".into()),
        }
    }
}

impl Drop for Soloist {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            // The child remains ours until reaped. SIGTERM lets Soloist save its Connect session.
            unsafe { libc::kill(self.0.id() as libc::pid_t, libc::SIGTERM) };
            for _ in 0..8 {
                if !matches!(self.0.try_wait(), Ok(None)) {
                    return;
                }
                thread::sleep(SOCKET_POLL);
            }
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn soloist_exit_message(status: ExitStatus) -> &'static str {
    if status.code() == Some(10) {
        "This Soloist build has expired. Use Update Spotify Soloist to install the current build."
    } else {
        "Spotify Soloist stopped. Check the API key or update Soloist, then try again."
    }
}

fn soloist_port(data: &Path, pid: u32) -> Option<u16> {
    let owner = fs::read_to_string(data.join("soloist.pid")).ok()?;
    let host = fs::read_to_string(data.join("ws.addr")).ok()?;
    if owner.trim().parse::<u32>().ok()? != pid || host.trim() != "127.0.0.1" {
        return None;
    }
    let port = fs::read_to_string(data.join("ws.port")).ok()?;
    port.trim().parse::<u16>().ok().filter(|port| *port != 0)
}

fn connect(port: u16) -> Result<WebSocket<TcpStream>, String> {
    let open = || -> Result<_, Box<dyn std::error::Error>> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let tcp = TcpStream::connect_timeout(&address, Duration::from_secs(1))?;
        tcp.set_read_timeout(Some(Duration::from_secs(1)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(1)))?;
        let (socket, _) = tungstenite::client(format!("ws://{address}"), tcp)?;
        socket.get_ref().set_read_timeout(Some(SOCKET_POLL))?;
        Ok(socket)
    };
    open().map_err(|_| "Could not reach Spotify Soloist's local playback controls.".into())
}

fn control(
    socket: &mut WebSocket<TcpStream>,
    soloist: &mut Soloist,
    requests: &Receiver<Request>,
    emit: &impl Fn(Event),
) -> Result<(), String> {
    let mut paired = false;
    let mut next_snapshot = Instant::now();
    let send = |socket: &mut WebSocket<TcpStream>, message: Value| {
        socket
            .send(Message::text(message.to_string()))
            .map_err(|_| "Could not send a command to Spotify Soloist.")
    };
    loop {
        soloist.check_running()?;
        loop {
            match requests.try_recv() {
                Ok(Request::Quit) | Err(TryRecvError::Disconnected) => return Ok(()),
                Ok(request) if paired => {
                    if let Some(message) = command(request) {
                        send(socket, message)?;
                    }
                }
                Ok(_) => {}
                Err(TryRecvError::Empty) => break,
            }
        }
        if paired && Instant::now() >= next_snapshot {
            send(socket, json!({"type":"command", "command":"get_state"}))?;
            next_snapshot = Instant::now() + Duration::from_millis(500);
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Ok(event) = serde_json::from_str::<Value>(&text) {
                    match event["type"].as_str() {
                        Some("auth_state") => {
                            paired = event["logged_in"].as_bool().unwrap_or(false);
                            emit(Event::Paired(paired));
                        }
                        Some("playback_state") if paired => emit(Event::Playback(playback(&event))),
                        Some("error") if paired => emit(Event::CommandFailed),
                        _ => {}
                    }
                }
            }
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Ok(Message::Close(_)) | Err(_) => {
                return Err("Spotify Soloist disconnected. Start it again to reconnect.".into());
            }
            _ => {}
        }
    }
}

fn command(request: Request) -> Option<Value> {
    let name = match request {
        Request::SetPlaying(true) => "play",
        Request::SetPlaying(false) => "pause",
        Request::Previous => "skip_prev",
        Request::Next => "skip_next",
        Request::Seek(_) => "seek",
        Request::SetVolume(_) => "set_volume",
        Request::Quit => return None,
    };
    let mut message = json!({"type":"command", "command":name});
    match request {
        Request::Seek(position) => message["position_ms"] = json!(position),
        Request::SetVolume(volume) => message["volume"] = json!(volume.min(100)),
        _ => {}
    }
    Some(message)
}

fn playback(event: &Value) -> Playback {
    let mut state = Playback {
        volume: event["volume"]
            .as_u64()
            .map(|volume| volume.min(100) as u16),
        ..Default::default()
    };
    if event["is_active"].as_bool() != Some(true) {
        return state;
    }
    state.playing = matches!(event["status"].as_str(), Some("playing" | "buffering"));
    let item = &event["item"];
    let Some(uri) = item["uri"].as_str().filter(|uri| !uri.is_empty()) else {
        return state;
    };
    let details = &item["decorations"];
    let creator = details["creators"]
        .as_array()
        .map(|creators| {
            creators
                .iter()
                .filter_map(|creator| creator["entity"]["decorations"]["identity"]["name"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|names| !names.is_empty())
        .unwrap_or_else(|| {
            if item["entity_type"] == "episode" {
                details["parent"]["entity"]["decorations"]["identity"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            } else {
                String::new()
            }
        });
    let duration_ms = details["playback"]["duration_ms"]
        .as_u64()
        .unwrap_or(0)
        .min(u32::MAX.into()) as u32;
    let position = &event["position"];
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let elapsed = position["timestamp_ms"]
        .as_u64()
        .map_or(0, |timestamp| now.saturating_sub(timestamp.into()));
    let advance = elapsed as f64 * position["speed"].as_f64().unwrap_or(0.0);
    state.position_ms = (position["position_ms"].as_f64().unwrap_or(0.0) + advance) as u32;
    state.track = Some(Track {
        uri: uri.to_owned(),
        name: details["identity"]["name"]
            .as_str()
            .unwrap_or("Spotify track")
            .to_owned(),
        creator,
        duration_ms,
    });
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsigned_soloist_archive_cannot_replace_an_existing_installation() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("installed-soloist");
        let archive = dir.path().join("download.tar.gz");
        fs::write(&existing, "existing executable").unwrap();
        fs::write(dir.path().join("soloist"), "unsigned download").unwrap();
        assert!(
            Command::new("/usr/bin/tar")
                .arg("-czf")
                .arg(&archive)
                .arg("soloist")
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        let error =
            install_archive(&archive, &dir.path().join("staged-soloist"), &existing).unwrap_err();
        assert!(error.contains("signature"));
        assert_eq!(
            fs::read_to_string(&existing).unwrap(),
            "existing executable"
        );
    }

    #[test]
    fn soloist_snapshot_and_commands_follow_the_local_api() {
        let mut event = json!({
            "type": "playback_state", "status": "playing", "is_active": true, "volume": 61,
            "position": {"position_ms": 42_000, "speed": 0.0},
            "item": {"uri":"spotify:track:sample", "entity_type":"track", "decorations":{
                "identity":{"name":"Example song"}, "playback":{"duration_ms":185_000},
                "creators":[{"entity":{"decorations":{"identity":{"name":"Example artist"}}}}]
            }}
        });
        let state = playback(&event);
        assert!(state.playing);
        assert_eq!(state.position_ms, 42_000);
        assert_eq!(state.volume, Some(61));
        let track = state.track.unwrap();
        assert_eq!(
            (&*track.name, &*track.creator, track.duration_ms),
            ("Example song", "Example artist", 185_000)
        );
        event["is_active"] = json!(false);
        assert!(playback(&event).track.is_none());
        assert!(!playback(&event).playing);
        assert_eq!(
            command(Request::Seek(42_000)).unwrap(),
            json!({"type":"command", "command":"seek", "position_ms":42_000})
        );
        assert_eq!(command(Request::SetVolume(125)).unwrap()["volume"], 100);
        assert_eq!(
            command(Request::SetPlaying(true)).unwrap()["command"],
            "play"
        );
    }

    #[test]
    fn endpoint_must_be_loopback_and_belong_to_the_child() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name, value| fs::write(dir.path().join(name), value).unwrap();
        write("soloist.pid", "123");
        write("ws.port", "4567");
        write("ws.addr", "0.0.0.0");
        assert_eq!(soloist_port(dir.path(), 123), None);
        write("ws.addr", "127.0.0.1");
        assert_eq!(soloist_port(dir.path(), 456), None);
        assert_eq!(soloist_port(dir.path(), 123), Some(4567));
    }
}
