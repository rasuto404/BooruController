// Buttplug v3 client. I/O and linear timing run on a dedicated worker.
mod bluetooth;

use serde::{Deserialize, Serialize};
use serde_json::{Value as V, json};
use std::{
    collections::BTreeMap,
    io::ErrorKind,
    net::{SocketAddr, TcpStream},
    sync::Arc,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Limits {
    pub vibration: u8,
    pub oscillation: u8,
    pub rotation: u8,
    pub constriction: u8,
    pub inflation: u8,
    pub position: u8,
    pub length: u8,
    pub min: f32,
    pub max: f32,
    /// Intensity range in percent. While driven, output stays between them.
    pub low: u8,
    pub high: u8,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            vibration: 30,
            oscillation: 30,
            rotation: 30,
            constriction: 0,
            inflation: 0,
            position: 0,
            length: 0,
            min: 1.,
            max: 2.,
            low: 0,
            high: 100,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Vibrate,
    Oscillate,
    Rotate,
    Constrict,
    Inflate,
    Position,
    Linear,
}
impl Kind {
    const ALL: [Self; 7] = [
        Self::Vibrate,
        Self::Oscillate,
        Self::Rotate,
        Self::Constrict,
        Self::Inflate,
        Self::Position,
        Self::Linear,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Vibrate => "Vibrate",
            Self::Oscillate => "Oscillate",
            Self::Rotate => "Rotate",
            Self::Constrict => "Constrict",
            Self::Inflate => "Inflate",
            Self::Position => "Position",
            Self::Linear => "Linear",
        }
    }
}
impl Limits {
    pub fn value(&mut self, kind: Kind) -> &mut u8 {
        match kind {
            Kind::Vibrate => &mut self.vibration,
            Kind::Oscillate => &mut self.oscillation,
            Kind::Rotate => &mut self.rotation,
            Kind::Constrict => &mut self.constriction,
            Kind::Inflate => &mut self.inflation,
            Kind::Position => &mut self.position,
            Kind::Linear => &mut self.length,
        }
    }
    pub fn normalize(&mut self) {
        for k in Kind::ALL {
            let n = self.value(k);
            *n = (*n).min(100);
        }
        self.min = self.min.clamp(0.5, 6.);
        self.max = self.max.clamp(self.min, 6.);
        self.high = self.high.min(100);
        self.low = self.low.min(self.high);
    }
    /// Maps a requested level 0..1 into the device's intensity range.
    fn intensity(&self, p: f32) -> f32 {
        (self.low as f32 + (self.high - self.low) as f32 * p.clamp(0., 1.)) / 100.
    }
    /// Strokes per second for a requested level 0..1.
    fn strokes(&self, p: f32) -> f32 {
        let p = self.intensity(p);
        (self.min + (self.max - self.min) * ((p * 5. - 1.) / 4.).clamp(0., 1.)).clamp(0.5, 6.)
    }
    pub fn preview(mut self, kind: Kind, minimum: bool) -> Option<(Self, Duration)> {
        if *self.value(kind) == 0 {
            return None;
        }
        for k in Kind::ALL {
            if k != kind {
                *self.value(k) = 0;
            }
        }
        if minimum {
            self.max = self.min;
        }
        let duration = if kind == Kind::Linear {
            Duration::from_secs_f32(1. / self.max.clamp(0.5, 6.))
        } else {
            Duration::from_millis(600)
        };
        Some((self, duration))
    }
}

/// What kind of toy a device is. Intiface reports only a name and motors, so
/// the name is matched against known product lines first, then the motors decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Estim,
    Stroker,
    AutoStroker,
    Machine,
    Thruster,
    Plug,
    Prostate,
    GSpot,
    Wand,
    Ring,
    Egg,
    Pump,
    Rotator,
    Vibrator,
    Other,
}
// Lowercase name fragments, checked in order. Earlier entries win.
const NAMES: &[(Category, &[&str])] = &[
    (Category::Estim, &["coyote", "dg-lab", "dglab", "estim", "e-stim", "electro", "mk312", "et312", "shock"]),
    (Category::Machine, &["hismith", "machine", "lovense mini sex", "fucking"]),
    (Category::Stroker, &["handy", "keon", "onyx", "osr", "sr6", "solace", "launch", "kiiroo titan"]),
    (Category::AutoStroker, &["stroker", "glider", "mowgli", "masturbat", "cup", "max", "calor", "sleeve", "airplane", "aircraft", "piston"]),
    (Category::Thruster, &["gravity", "thrust", "dildo", "mission", "dido"]),
    (Category::Plug, &["plug", "hush", "ditto", "butt", "anal", "ridge", "beads"]),
    (Category::Prostate, &["edge", "vector", "prostate", "p-spot"]),
    (Category::Wand, &["wand", "domi"]),
    (Category::Ring, &["ring", "diamo", "pivot", "bond"]),
    (Category::GSpot, &["g-spot", "gspot", "rabbit", "nora", "nova", "osci", "lush", "chorus", "sync", "dolce", "rose", "suction"]),
    (Category::Egg, &["egg", "bullet", "panty", "ferri", "tango", "jive", "moxie"]),
];
impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::Estim => "E-stim",
            Self::Stroker => "Stroker",
            Self::AutoStroker => "Auto stroker",
            Self::Machine => "Sex machine",
            Self::Thruster => "Thrusting dildo",
            Self::Plug => "Butt plug",
            Self::Prostate => "Prostate massager",
            Self::GSpot => "G-spot vibrator",
            Self::Wand => "Wand",
            Self::Ring => "Cock ring",
            Self::Egg => "Egg or bullet",
            Self::Pump => "Pump",
            Self::Rotator => "Rotating toy",
            Self::Vibrator => "Vibrator",
            Self::Other => "Toy",
        }
    }
    /// Starting profile for a device seen for the first time.
    pub fn profile(self, base: Limits) -> Profile {
        let mut limits = base;
        let mut enabled = true;
        match self {
            // Never start electricity on connect: low limits and off until enabled.
            Self::Estim => {
                enabled = false;
                for k in Kind::ALL {
                    let v = limits.value(k);
                    *v = (*v).min(10);
                }
                limits.low = 0;
            }
            // Speed-driven motors stall and strain at a crawl.
            Self::AutoStroker | Self::Machine | Self::Thruster => {
                limits.oscillation = limits.oscillation.max(60);
                limits.rotation = limits.rotation.max(60);
                limits.low = limits.low.max(15);
            }
            _ => {}
        }
        // A stroker with zero travel barely moves.
        if limits.length == 0 && !matches!(self, Self::Estim) {
            limits.length = 60;
        }
        limits.normalize();
        Profile { enabled, limits }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub enabled: bool,
    pub limits: Limits,
}

#[derive(Debug, PartialEq)]
pub struct Device {
    pub index: u64,
    pub name: String,
    pub key: String,
    scalars: Vec<(usize, Kind)>,
    rotations: Vec<usize>,
    linear: Vec<usize>,
    gap: Duration,
}
impl Device {
    pub fn parse(d: &V) -> Option<Arc<Self>> {
        let model = d["DeviceName"].as_str()?.trim();
        let alias = d["DeviceDisplayName"].as_str().unwrap_or("").trim();
        let alias = if alias == model { "" } else { alias };
        let name = if alias.is_empty() {
            model.to_owned()
        } else {
            format!("{alias} · {model}")
        };
        // A v3 index is only for routing this connection. User names distinguish identical models.
        let key = json!([model, alias]).to_string();
        let outputs = |cmd: &str| {
            d["DeviceMessages"][cmd]
                .as_array()
                .into_iter()
                .flatten()
                .take(32)
                .enumerate()
                .filter(|(_, f)| f.is_object() && f["Enabled"] != false && f["StepCount"] != 0)
        };
        let scalars = outputs("ScalarCmd")
            .filter_map(|(i, f)| {
                let kind = Kind::ALL
                    .into_iter()
                    .find(|k| *k != Kind::Linear && f["ActuatorType"] == k.name())?;
                Some((i, kind))
            })
            .collect();
        Some(Arc::new(Self {
            index: d["DeviceIndex"].as_u64()?,
            name,
            key,
            scalars,
            rotations: outputs("RotateCmd").map(|(i, _)| i).collect(),
            linear: outputs("LinearCmd").map(|(i, _)| i).collect(),
            gap: Duration::from_millis(
                d["DeviceMessageTimingGap"].as_u64().unwrap_or(0).min(60000),
            ),
        }))
    }
    pub fn category(&self) -> Category {
        let name = self.name.to_ascii_lowercase();
        if let Some((category, _)) = NAMES
            .iter()
            .find(|(_, words)| words.iter().any(|w| name.contains(w)))
        {
            return *category;
        }
        let has = |k| self.kinds().any(|x| x == k);
        if has(Kind::Linear) || has(Kind::Position) {
            Category::Stroker
        } else if has(Kind::Oscillate) {
            Category::AutoStroker
        } else if has(Kind::Rotate) {
            Category::Rotator
        } else if has(Kind::Vibrate) {
            Category::Vibrator
        } else if has(Kind::Constrict) || has(Kind::Inflate) {
            Category::Pump
        } else {
            Category::Other
        }
    }
    pub fn kinds(&self) -> impl Iterator<Item = Kind> + '_ {
        Kind::ALL.into_iter().filter(|k| match k {
            Kind::Linear => !self.linear.is_empty(),
            Kind::Rotate if !self.rotations.is_empty() => true,
            _ => self.scalars.iter().any(|(_, kind)| kind == k),
        })
    }
    /// Position actuators follow `position`; every other motor follows `speed`.
    fn outputs(&self, mut l: Limits, position: f32, speed: f32) -> Vec<V> {
        let mut res = vec![];
        // Whole percents, so an unchanged level is not sent again.
        let range = l;
        let level = |kind: Kind, limit: u8| {
            let p = if kind == Kind::Position { position } else { speed };
            // The minimum is real motor output, so a low limit cannot push it below a stall.
            let high = range.high as f32 * limit.min(100) as f32 / 100.;
            let low = (range.low as f32).min(high);
            (low + (high - low) * p.clamp(0., 1.)).round() / 100.
        };
        let mut scalars = vec![];
        for &(i, kind) in &self.scalars {
            let limit = *l.value(kind);
            if limit > 0 {
                scalars.push(json!({"Index":i,"Scalar":level(kind, limit),"ActuatorType":kind.name()}));
            }
        }
        if !scalars.is_empty() {
            res.push(json!({"ScalarCmd":{"DeviceIndex":self.index,"Scalars":scalars}}));
        }
        if l.rotation > 0 && !self.rotations.is_empty() {
            let speed = level(Kind::Rotate, l.rotation);
            let rotations:Vec<_>=self.rotations.iter().map(|i|json!({"Index":i,"Speed":speed,"Clockwise":true})).collect();
            res.push(json!({"RotateCmd":{"DeviceIndex":self.index,"Rotations":rotations}}));
        }
        res
    }
    fn linear_command(&self, pos: f32, ms: u64) -> V {
        let vectors: Vec<_> = self
            .linear
            .iter()
            .map(|i| json!({"Index":i,"Duration":ms,"Position":pos}))
            .collect();
        json!({"LinearCmd":{"DeviceIndex":self.index,"Vectors":vectors}})
    }
    fn follow(&self, l: Limits, value: f32, position: &mut f32) -> Option<V> {
        if l.length == 0 || self.linear.is_empty() {
            return None;
        }
        let travel = l.length.min(100) as f32 / 100.;
        let target = 0.5 + (value.clamp(0., 1.) - 0.5) * travel;
        let step = travel * 2. * l.strokes(1.) * SAMPLE.as_secs_f32();
        let next = target.clamp(*position - step, *position + step);
        if *position == next {
            return None;
        }
        *position = next;
        Some(self.linear_command(next, SAMPLE.as_millis() as u64))
    }
    fn linear(&self, l: Limits, p: f32, forward: bool) -> Option<(V, Duration)> {
        if l.length == 0 || self.linear.is_empty() {
            return None;
        }
        let speed = l.strokes(p);
        let length = ((1. - speed / 5.) * 4. / 3. + 0.2)
            .max(0.2)
            .min(l.length as f32 / 100.)
            .min(1.);
        let time = (500. / speed).round() as u64;
        let pos = 0.5 + if forward { length / 2. } else { -length / 2. };
        Some((self.linear_command(pos, time), Duration::from_millis(time)))
    }
}
pub enum Event {
    List(Vec<Arc<Device>>),
    Info(String),
    Lost(String),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Signal {
    Steady(f32),
    /// Script position. Motors follow how fast it moves.
    Sample(f32),
    /// Media activity. Motors follow the level itself.
    Level(f32),
    /// Last script position while the next one loads. Motors keep their speed.
    Held(f32),
    Preview(Instant),
}
const SAMPLE: Duration = Duration::from_millis(100);
// Script travel per second that counts as full speed: two full strokes a second.
const FULL_SPEED: f32 = 4.;
#[derive(Clone, Debug)]
pub struct Drive(pub Arc<Device>, pub Limits, pub Signal);

struct Running {
    last: Option<Signal>,
    sent: Vec<V>,
    sample: Option<(f32, Instant)>,
    speed: f32,
    pulse: Instant,
    forward: bool,
    position: f32,
}
impl Running {
    fn new() -> Self {
        Self {
            last: None,
            sent: vec![],
            sample: None,
            speed: 0.,
            pulse: Instant::now(),
            forward: true,
            position: 0.5,
        }
    }
    // How fast the script strokes, smoothed over about half a second, 0..1.
    fn stroke_speed(&mut self, v: f32, now: Instant) -> f32 {
        if let Some((last, at)) = self.sample {
            let dt = (now - at).as_secs_f32();
            if dt > 0. {
                let raw = ((v - last).abs() / dt / FULL_SPEED).min(1.);
                self.speed += (raw - self.speed) * (dt / 0.6).min(1.);
            }
        }
        self.sample = Some((v, now));
        self.speed
    }
    fn tick(&mut self, drive: &Drive, wire: &mut Wire) -> Result<(), String> {
        let Drive(d, limits, signal) = drive;
        let now = Instant::now();
        if now < self.pulse {
            return Ok(());
        }
        let (position, speed) = match *signal {
            Signal::Steady(v) => (v, v),
            Signal::Sample(v) => (v, self.stroke_speed(v, now)),
            Signal::Level(v) => {
                self.sample = None;
                self.speed = v;
                (v, v)
            }
            Signal::Held(v) => {
                self.sample = None;
                (v, self.speed)
            }
            Signal::Preview(_) => (1., 1.),
        };
        let cmds = d.outputs(*limits, position, speed);
        if cmds != self.sent {
            for cmd in &cmds {
                wire.send(cmd.clone())?;
            }
            self.sent = cmds;
        }
        self.last = Some(*signal);
        let mut delay = d.gap;
        if matches!(signal, Signal::Sample(_) | Signal::Level(_) | Signal::Held(_)) {
            if let Some(cmd) = d.follow(*limits, position, &mut self.position) {
                wire.send(cmd)?;
            }
            delay = delay.max(SAMPLE);
        } else if let Some((cmd, time)) = d.linear(*limits, speed, self.forward) {
            wire.send(cmd)?;
            self.forward = !self.forward;
            delay = delay.max(time);
        }
        self.pulse = now + delay;
        Ok(())
    }
}
enum Request {
    Output(Vec<Drive>, Instant),
    Scan,
    Refresh,
    Quit,
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ConnectionMode {
    #[default]
    IntifaceCentral,
    DirectBluetooth,
}

pub struct Client {
    tx: Sender<Request>,
    pub events: Receiver<Event>,
    join: Option<thread::JoinHandle<()>>,
}
impl Client {
    pub fn connect(mode: ConnectionMode, url: String) -> Self {
        let (tx, rx) = mpsc::channel();
        let (out, events) = mpsc::channel();
        let join = thread::spawn(move || {
            let why = run(mode, url, rx, &out)
                .err()
                .unwrap_or_else(|| "Disconnected".into());
            let _ = out.send(Event::Lost(why));
        });
        Self {
            tx,
            events,
            join: Some(join),
        }
    }
    pub fn scan(&self) {
        let _ = self.tx.send(Request::Scan);
    }
    pub fn refresh(&self) {
        let _ = self.tx.send(Request::Refresh);
    }
    pub fn drive(&self, drive: Vec<Drive>) {
        let _ = self.tx.send(Request::Output(drive, Instant::now()));
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.tx.send(Request::Quit);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
enum Transport {
    Intiface(Box<WebSocket<TcpStream>>),
    Bluetooth(Box<bluetooth::Bluetooth>),
}
struct Wire {
    transport: Transport,
    id: u32,
}
impl Wire {
    fn send(&mut self, mut msg: V) -> Result<(), String> {
        self.id += 1;
        let payload = msg.as_object_mut().unwrap().values_mut().next().unwrap();
        payload["Id"] = self.id.into();
        let batch = json!([msg]).to_string();
        match &mut self.transport {
            Transport::Intiface(ws) => ws.send(Message::text(batch)).map_err(|e| e.to_string()),
            Transport::Bluetooth(bluetooth) => bluetooth.send(batch),
        }
    }
    fn read(&mut self) -> Result<Option<String>, String> {
        match &mut self.transport {
            Transport::Intiface(ws) => match ws.read() {
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    Ok(None)
                }
                Err(_) | Ok(Message::Close(_)) => {
                    Err("Connection closed. Check Intiface and other clients.".into())
                }
                Ok(Message::Text(t)) => Ok(Some(t.to_string())),
                _ => Ok(None),
            },
            Transport::Bluetooth(bluetooth) => bluetooth.read(),
        }
    }
    fn stop(&mut self, id: u64) -> Result<(), String> {
        self.send(json!({"StopDeviceCmd":{"DeviceIndex":id}}))
    }
}
fn address(url: &str) -> Result<SocketAddr, String> {
    let addr = url
        .trim()
        .strip_prefix("ws://")
        .ok_or("Use ws:// with a local IP and port.")?
        .trim_end_matches('/');
    let addr = addr
        .strip_prefix("localhost:")
        .map(|port| format!("127.0.0.1:{port}"))
        .unwrap_or_else(|| addr.to_string());
    let socket: SocketAddr = addr
        .parse()
        .map_err(|_| "Enter a local address, e.g. ws://127.0.0.1:12345")?;
    if !socket.ip().is_loopback()
        && !matches!(socket.ip(),std::net::IpAddr::V4(ip) if ip.is_private())
    {
        return Err("Use localhost or a private LAN IP.".into());
    }
    Ok(socket)
}
fn connect_intiface(url: &str) -> Result<WebSocket<TcpStream>, String> {
    let tcp = TcpStream::connect_timeout(&address(url)?, Duration::from_secs(2))
        .map_err(|_| "Could not reach Intiface. Start the server and check the address.")?;
    tcp.set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    tcp.set_write_timeout(Some(Duration::from_secs(1)))
        .map_err(|e| e.to_string())?;
    let (ws, _) =
        tungstenite::client(url.trim(), tcp).map_err(|e| format!("Handshake failed: {e}"))?;
    ws.get_ref()
        .set_read_timeout(Some(Duration::from_millis(18)))
        .map_err(|e| e.to_string())?;
    Ok(ws)
}
fn run(
    mode: ConnectionMode,
    url: String,
    rx: Receiver<Request>,
    out: &Sender<Event>,
) -> Result<(), String> {
    let transport = match mode {
        ConnectionMode::IntifaceCentral => Transport::Intiface(Box::new(connect_intiface(&url)?)),
        ConnectionMode::DirectBluetooth => {
            Transport::Bluetooth(Box::new(bluetooth::Bluetooth::connect()?))
        }
    };
    let mut wire = Wire { transport, id: 0 };
    let mut active = BTreeMap::<u64, Running>::new();
    let result = (|| -> Result<(), String> {
        wire.send(
            json!({"RequestServerInfo":{"ClientName":"BooruController","MessageVersion":3}}),
        )?;
        let mut devices = Vec::<Arc<Device>>::new();
        let mut ping = None;
        let mut ready = false;
        let mut ready_list = false;
        let mut scan_end = None;
        let mut last_ping = Instant::now();
        let mut last_response = Instant::now();
        let mut last_check = Instant::now();
        let mut heartbeat = Instant::now();
        let mut desired = Vec::<Drive>::new();
        let mut stalled = false;
        loop {
            for req in rx.try_iter() {
                match req {
                    Request::Quit => return Ok(()),
                    Request::Scan if ready => {
                        wire.send(json!({"StartScanning":{}}))?;
                        scan_end = Some(Instant::now() + Duration::from_secs(8));
                        let _ = out.send(Event::Info("Scanning for 8 seconds…".into()));
                    }
                    Request::Refresh if ready => wire.send(json!({"RequestDeviceList":{}}))?,
                    Request::Output(v, at) => {
                        if v.is_empty() {
                            for id in active.keys() {
                                wire.stop(*id)?;
                            }
                            active.clear();
                        }
                        if stalled && !v.is_empty() {
                            stalled = false;
                            let _ = out.send(Event::Info("Output resumed".into()));
                        }
                        desired = v;
                        heartbeat = at;
                    }
                    _ => {}
                }
            }
            let now = Instant::now();
            // An old UI frame can outlive a removal and reuse of the same device index.
            desired.retain(|Drive(target, _, signal)| {
                !matches!(signal,Signal::Preview(end) if now>=*end)
                    && devices.iter().any(|d| Arc::ptr_eq(d, target))
            });
            // A hidden or busy window skips frames. Keep the connection and output through it;
            // only a long freeze stops the toy, and the next frame resumes it.
            if !desired.is_empty() && heartbeat.elapsed() > Duration::from_secs(30) {
                desired.clear();
                stalled = true;
                let _ = out.send(Event::Info("Output paused. The app stopped responding.".into()));
            }
            let mut stopped = vec![];
            for (&id, state) in &active {
                let next = desired.iter().find(|d| d.0.index == id);
                if next.is_none()
                    || matches!(state.last, Some(Signal::Preview(_)))
                        && next.map(|d| d.2) != state.last
                {
                    wire.stop(id)?;
                    stopped.push(id);
                }
            }
            for id in stopped {
                active.remove(&id);
            }
            for drive in &desired {
                active
                    .entry(drive.0.index)
                    .or_insert_with(Running::new)
                    .tick(drive, &mut wire)?;
            }
            if let Some(end) = scan_end
                && Instant::now() >= end
            {
                wire.send(json!({"StopScanning":{}}))?;
                scan_end = None;
                let _ = out.send(Event::Info("Scan complete".into()));
            }
            if let Some(delay) = ping
                && last_ping.elapsed() >= delay
            {
                wire.send(json!({"Ping":{}}))?;
                last_ping = Instant::now()
            }
            if ready && last_check.elapsed() > Duration::from_secs(3) {
                wire.send(json!({"RequestDeviceList":{}}))?;
                last_check = Instant::now()
            }
            if last_response.elapsed() > Duration::from_secs(8) {
                return Err(match mode {
                    ConnectionMode::IntifaceCentral => {
                        "Intiface timed out. Check for another connected client."
                    }
                    ConnectionMode::DirectBluetooth => "The Bluetooth connection timed out.",
                }
                .into());
            }
            let Some(msg) = wire.read()? else { continue };
            let batch: Vec<V> =
                serde_json::from_str(&msg).map_err(|_| "Unexpected device server response.")?;
            last_response = Instant::now();
            for item in batch {
                if let Some(info) = item.get("ServerInfo") {
                    ready = true;
                    if let Some(t) = info["MaxPingTime"].as_u64().filter(|x| *x > 0) {
                        ping = Some(Duration::from_millis(t / 2))
                    }
                    wire.send(json!({"RequestDeviceList":{}}))?;
                } else if let Some(list) = item["DeviceList"]["Devices"].as_array() {
                    let mut next: Vec<_> = list.iter().filter_map(Device::parse).collect();
                    for d in &mut next {
                        if let Some(old) = devices.iter().find(|old| *old == d) {
                            *d = old.clone();
                        }
                    }
                    if devices != next || !ready_list {
                        ready_list = true;
                        for old in &devices {
                            if let Some(reported) = next.iter().find(|d| d.index == old.index) {
                                if !Arc::ptr_eq(old, reported)
                                    && active.remove(&old.index).is_some()
                                {
                                    wire.stop(old.index)?;
                                }
                            } else {
                                active.remove(&old.index);
                            }
                        }
                        devices = next;
                        let _ = out.send(Event::List(devices.clone()));
                    }
                } else if item.get("DeviceAdded").is_some()
                    || item.get("DeviceRemoved").is_some()
                    || item.get("ScanningFinished").is_some()
                {
                    if item.get("ScanningFinished").is_some() {
                        scan_end = None;
                        let _ = out.send(Event::Info("Scan complete".into()));
                    }
                    if let Some(id) = item["DeviceRemoved"]["DeviceIndex"].as_u64() {
                        active.remove(&id);
                        devices.retain(|d| d.index != id);
                        let _ = out.send(Event::List(devices.clone()));
                    }
                    wire.send(json!({"RequestDeviceList":{}}))?;
                } else if let Some(err) = item.get("Error") {
                    let text: String = err["ErrorMessage"]
                        .as_str()
                        .unwrap_or("The device server rejected a command.")
                        .chars()
                        .take(160)
                        .collect();
                    // Only a failed handshake ends the connection. A rejected command
                    // must not drop the devices.
                    if !ready {
                        return Err(text);
                    }
                    let _ = out.send(Event::Info(text));
                }
            }
        }
    })();
    match &mut wire.transport {
        Transport::Intiface(_) => {
            for id in active.into_keys() {
                let _ = wire.stop(id);
            }
            if let Transport::Intiface(ws) = &mut wire.transport {
                let _ = ws.close(None);
            }
        }
        Transport::Bluetooth(bluetooth) => bluetooth.close(),
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toys_are_recognized_and_start_safely() {
        let device = |name: &str, messages: V| {
            Device::parse(&json!({"DeviceIndex":1,"DeviceName":name,"DeviceMessages":messages})).unwrap()
        };
        let vib = json!({"ScalarCmd":[{"ActuatorType":"Vibrate"}]});
        for (name, msgs, want) in [
            ("JoyHub Mowgli II", json!({"ScalarCmd":[{"ActuatorType":"Oscillate"},{"ActuatorType":"Constrict","StepCount":7}]}), Category::AutoStroker),
            ("Lovense Hush", vib.clone(), Category::Plug),
            ("Lovense Domi", vib.clone(), Category::Wand),
            ("Lovense Nora", json!({"ScalarCmd":[{"ActuatorType":"Vibrate"}],"RotateCmd":[{}]}), Category::GSpot),
            ("DG-Lab Coyote", vib.clone(), Category::Estim),
            ("The Handy", json!({"LinearCmd":[{}]}), Category::Stroker),
            ("Unknown Brand X", json!({"LinearCmd":[{}]}), Category::Stroker),
            ("Unknown Brand X", json!({"ScalarCmd":[{"ActuatorType":"Oscillate"}]}), Category::AutoStroker),
            ("Unknown Brand X", json!({"RotateCmd":[{}]}), Category::Rotator),
            ("Unknown Brand X", json!({"ScalarCmd":[{"ActuatorType":"Inflate"}]}), Category::Pump),
            ("Unknown Brand X", vib.clone(), Category::Vibrator),
        ] {
            assert_eq!(device(name, msgs).category(), want, "{name}");
        }
        let estim = Category::Estim.profile(Limits::default());
        assert!(!estim.enabled && estim.limits.vibration <= 10 && estim.limits.low == 0);
        let auto = Category::AutoStroker.profile(Limits::default());
        assert!(auto.enabled && auto.limits.low == 15 && auto.limits.oscillation == 60);
        assert_eq!(Category::Stroker.profile(Limits::default()).limits.length, 60);
    }
    #[test]
    fn intensity_range_and_stroke_speed() {
        let l = Limits { low: 20, high: 80, ..Limits::default() };
        assert_eq!((l.intensity(0.), l.intensity(1.)), (0.2, 0.8));
        let d = Device::parse(&json!({"DeviceIndex":0,"DeviceName":"X","DeviceMessages":{"ScalarCmd":[{"ActuatorType":"Oscillate"},{"ActuatorType":"Position"}]}})).unwrap();
        let one = Limits { oscillation: 100, position: 100, ..Limits::default() };
        let cmd = &d.outputs(one, 0.25, 0.75)[0]["ScalarCmd"]["Scalars"];
        assert_eq!((cmd[0]["Scalar"].as_f64(), cmd[1]["Scalar"].as_f64()), (Some(0.75), Some(0.25)));
        let mut run = Running::new();
        let start = Instant::now();
        let mut speed = 0.;
        for i in 0..40 {
            // Full strokes every 0.25 s: the speed rises toward full.
            speed = run.stroke_speed((i % 2) as f32, start + Duration::from_millis(250 * i));
        }
        assert!(speed > 0.9, "{speed}");
        for i in 40..80 {
            speed = run.stroke_speed(1., start + Duration::from_millis(250 * i));
        }
        assert!(speed < 0.05, "{speed}");
    }
    #[test]
    fn intensity_range_is_the_real_output() {
        let device = |messages: V| {
            Device::parse(&json!({"DeviceIndex":0,"DeviceName":"X","DeviceMessages":messages})).unwrap()
        };
        let d = device(json!({"ScalarCmd":[{"ActuatorType":"Oscillate"}]}));
        let out = |l: Limits, p: f32| d.outputs(l, p, p)[0]["ScalarCmd"]["Scalars"][0]["Scalar"].as_f64().unwrap() as f32;
        let auto = Category::AutoStroker.profile(Limits::default()).limits;
        assert_eq!((out(auto, 0.), out(auto, 1.)), (0.15, 0.6));
        // The minimum never pushes a motor past its own limit or the maximum.
        let l = Limits { oscillation: 10, low: 50, ..Limits::default() };
        assert_eq!((out(l, 0.), out(l, 1.)), (0.1, 0.1));
        let l = Limits { oscillation: 60, low: 20, high: 20, ..Limits::default() };
        assert_eq!((out(l, 0.), out(l, 1.)), (0.12, 0.12));
        // The maximum also slows a linear stroker that follows a script.
        let d = device(json!({"LinearCmd":[{}]}));
        let step = |high: u8| {
            let mut at = 0.5;
            d.follow(Limits { length: 100, min: 1., max: 2., high, ..Limits::default() }, 1., &mut at);
            at - 0.5
        };
        assert!(step(20) < step(60) && step(60) < step(100), "{} {}", step(20), step(60));
    }
    #[test]
    fn bounds() {
        assert!(address("ws://127.0.0.1:12345").is_ok());
        assert!(address("ws://192.168.1.23:12345").is_ok());
        assert!(address("ws://8.8.8.8:12345").is_err());
        let d=Device::parse(&json!({"DeviceIndex":0,"DeviceName":"Sim","DeviceMessages":{"LinearCmd":[{}],"RotateCmd":[{}],"ScalarCmd":[{"ActuatorType":"Constrict"}]}})).unwrap();
        let mut l = Limits::default();
        assert!(d.linear(l, 1., true).is_none());
        assert_eq!(d.outputs(l, 0.5, 0.5).len(), 1);
        l.length = 10;
        let (v, _) = d.linear(l, 1., true).unwrap();
        assert!(v["LinearCmd"]["Vectors"][0]["Position"].as_f64().unwrap() < 0.56);
    }
    #[test]
    fn loopback() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let mock = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let mut output = false;
            while let Ok(Message::Text(raw)) = ws.read() {
                let m: V = serde_json::from_str(&raw).unwrap();
                let m = &m[0];
                let reply = if m.get("RequestServerInfo").is_some() {
                    json!({"ServerInfo":{"MaxPingTime":0}})
                } else if m.get("RequestDeviceList").is_some() {
                    json!({"DeviceList":{"Devices":[{"DeviceIndex":5,"DeviceName":"Mock","DeviceMessages":{"ScalarCmd":[{"ActuatorType":"Vibrate"}]}}]}})
                } else if m.get("ScalarCmd").is_some() {
                    assert_eq!(m["ScalarCmd"]["DeviceIndex"], 5);
                    let x = m["ScalarCmd"]["Scalars"][0]["Scalar"].as_f64().unwrap();
                    assert!((x - 0.15).abs() < 0.001);
                    output = true;
                    json!({"Ok":{"Id":3}})
                } else if m.get("StopDeviceCmd").is_some() {
                    return output;
                } else {
                    panic!("unexpected command")
                };
                ws.send(Message::text(json!([reply]).to_string())).unwrap();
            }
            false
        });
        let client = Client::connect(ConnectionMode::IntifaceCentral, url);
        let Ok(Event::List(devices)) = client.events.recv_timeout(Duration::from_secs(3)) else {
            panic!("no list")
        };
        assert_eq!(devices.len(), 1);
        client.drive(vec![Drive(
            devices[0].clone(),
            Limits::default(),
            Signal::Steady(0.5),
        )]);
        assert!(mock.join().unwrap());
    }
    #[test]
    fn sampled_output_uses_limits_and_stops_between_slides() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            while let Ok(Message::Text(raw)) = ws.read() {
                let m: V = serde_json::from_str(&raw).unwrap();
                let m = &m[0];
                let reply = if m.get("RequestServerInfo").is_some() {
                    json!({"ServerInfo":{"MaxPingTime":0}})
                } else if m.get("RequestDeviceList").is_some() {
                    json!({"DeviceList":{"Devices":[{"DeviceIndex":2,"DeviceName":"Sim","DeviceMessages":{"LinearCmd":[{}],"ScalarCmd":[{"ActuatorType":"Vibrate"}]}}]}})
                } else {
                    tx.send(m.clone()).unwrap();
                    if m.get("StopDeviceCmd").is_some() {
                        return;
                    }
                    json!({"Ok":{"Id":1}})
                };
                ws.send(Message::text(json!([reply]).to_string())).unwrap();
            }
        });
        let c = Client::connect(ConnectionMode::IntifaceCentral, url);
        let timeout = Duration::from_secs(3);
        let Ok(Event::List(devices)) = c.events.recv_timeout(timeout) else {
            panic!("no list")
        };
        let l = Limits {
            length: 50,
            max: 1.,
            ..Default::default()
        };
        let recv = || rx.recv_timeout(timeout).unwrap();
        c.drive(vec![Drive(devices[0].clone(), l, Signal::Sample(0.6))]);
        // Vibration follows stroke speed, which starts at zero.
        assert_eq!(recv()["ScalarCmd"]["Scalars"][0]["Scalar"], 0.0);
        let pos = recv()["LinearCmd"]["Vectors"][0]["Position"]
            .as_f64()
            .unwrap();
        assert!((pos - 0.55).abs() < 0.001);
        c.drive(vec![Drive(devices[0].clone(), l, Signal::Sample(0.))]);
        let moving = recv()["ScalarCmd"]["Scalars"][0]["Scalar"].as_f64().unwrap();
        assert!(moving > 0. && moving <= 0.3, "{moving}");
        let pos = recv()["LinearCmd"]["Vectors"][0]["Position"]
            .as_f64()
            .unwrap();
        assert!((pos - 0.45).abs() < 0.001);
        // While the next slide loads, the motor keeps its speed: no new level is sent.
        c.drive(vec![Drive(devices[0].clone(), l, Signal::Held(0.))]);
        thread::sleep(Duration::from_millis(1200));
        assert!(rx.try_iter().all(|m| m.get("ScalarCmd").is_none()));
        // Steady media activity keeps the motor running at that level.
        c.drive(vec![Drive(devices[0].clone(), l, Signal::Level(0.9))]);
        assert_eq!(recv()["ScalarCmd"]["Scalars"][0]["Scalar"].as_f64().unwrap() as f32, 0.27);
        thread::sleep(Duration::from_millis(1200));
        assert!(rx.try_iter().all(|m| m.get("ScalarCmd").is_none()));
        c.drive(vec![]);
        while recv().get("StopDeviceCmd").is_none() {}
        server.join().unwrap();
    }
    #[test]
    fn reported_features_preserve_indices_and_preview_one_function() {
        let d=Device::parse(&json!({"DeviceIndex":8,"DeviceName":"X","DeviceMessages":{
            "ScalarCmd":[{"ActuatorType":"Vibrate","Enabled":false},{"ActuatorType":"Oscillate","StepCount":20},{"ActuatorType":"Unknown"},{"ActuatorType":"Constrict"},{"ActuatorType":"Inflate"},{"ActuatorType":"Position","StepCount":0}],
            "LinearCmd":[{}],"RotateCmd":[{}]
        }})).unwrap();
        assert_eq!(
            d.kinds().collect::<Vec<_>>(),
            [
                Kind::Oscillate,
                Kind::Rotate,
                Kind::Constrict,
                Kind::Inflate,
                Kind::Linear
            ]
        );
        let l = Limits {
            length: 20,
            constriction: 27,
            inflation: 12,
            ..Limits::default()
        };
        for (kind, index, expected) in [
            (Kind::Oscillate, 1, 0.30),
            (Kind::Constrict, 3, 0.27),
            (Kind::Inflate, 4, 0.12),
        ] {
            let (one, time) = l.preview(kind, false).unwrap();
            assert_eq!(time, Duration::from_millis(600));
            let cmds = d.outputs(one, 1., 1.);
            assert_eq!(cmds.len(), 1);
            let values = cmds[0]["ScalarCmd"]["Scalars"].as_array().unwrap();
            assert_eq!(values.len(), 1);
            assert_eq!(values[0]["Index"], index);
            assert!((values[0]["Scalar"].as_f64().unwrap() - expected).abs() < 0.0001);
            assert!(d.linear(one, 1., true).is_none());
        }
        let (one, _) = l.preview(Kind::Rotate, false).unwrap();
        assert!(d.outputs(one, 1., 1.)[0].get("RotateCmd").is_some());
        assert!(Limits::default().preview(Kind::Constrict, false).is_none());
        for (minimum, ms) in [(true, 500), (false, 250)] {
            let (one, _) = l.preview(Kind::Linear, minimum).unwrap();
            assert!(d.outputs(one, 1., 1.).is_empty());
            assert_eq!(
                d.linear(one, 1., true).unwrap().1,
                Duration::from_millis(ms)
            );
        }
    }

    #[test]
    fn concurrent_outputs_and_worker_deadline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let timeout = Duration::from_secs(3);
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(timeout)).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            while let Ok(Message::Text(raw)) = ws.read() {
                let m: V = serde_json::from_str(&raw).unwrap();
                let m = &m[0];
                let reply = if m.get("RequestServerInfo").is_some() {
                    assert_eq!(m["RequestServerInfo"]["ClientName"], "BooruController");
                    json!({"ServerInfo":{"MaxPingTime":0}})
                } else if m.get("RequestDeviceList").is_some() {
                    json!({"DeviceList":{"Devices":[
                        {"DeviceIndex":1,"DeviceName":"First","DeviceMessages":{"ScalarCmd":[{"ActuatorType":"Vibrate"}]}},
                        {"DeviceIndex":9,"DeviceName":"Second","DeviceMessages":{"ScalarCmd":[{"ActuatorType":"Oscillate"}]}}
                    ]}})
                } else {
                    tx.send(m.clone()).unwrap();
                    json!({"Ok":{"Id":1}})
                };
                if ws.send(Message::text(json!([reply]).to_string())).is_err() {
                    break;
                }
            }
        });
        let client = Client::connect(ConnectionMode::IntifaceCentral, url);
        let Ok(Event::List(devices)) = client.events.recv_timeout(timeout) else {
            panic!("no list")
        };
        let recv = || rx.recv_timeout(timeout).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(60)).is_err());
        let limits = Limits::default();
        let drives: Vec<_> = devices
            .iter()
            .map(|d| Drive(d.clone(), limits, Signal::Steady(1.)))
            .collect();
        client.drive(drives.clone());
        assert_eq!(recv()["ScalarCmd"]["DeviceIndex"], 1);
        assert_eq!(recv()["ScalarCmd"]["DeviceIndex"], 9);
        client.drive(vec![drives[1].clone()]);
        assert_eq!(recv()["StopDeviceCmd"]["DeviceIndex"], 1);
        client.drive(vec![]);
        assert_eq!(recv()["StopDeviceCmd"]["DeviceIndex"], 9);
        let deadline = Instant::now() + Duration::from_millis(200);
        client.drive(vec![Drive(
            devices[0].clone(),
            limits,
            Signal::Preview(deadline),
        )]);
        assert_eq!(recv()["ScalarCmd"]["DeviceIndex"], 1);
        assert_eq!(recv()["StopDeviceCmd"]["DeviceIndex"], 1);
        assert!(Instant::now() >= deadline);
        drop(client);
        server.join().unwrap();
    }
}
