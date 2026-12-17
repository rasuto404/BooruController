mod booru;
mod browser;
mod cleanup;
mod device;
mod downloads;
mod gallery;
mod game;
mod guest;
mod library;
mod mascot;
mod media;
mod motion;
mod player;
mod preparation;
mod spotify;

use booru::{ApiLogin, Site};
use device::{Client, ConnectionMode, Device, Drive, Event, Kind, Limits, Profile, Signal};
use eframe::egui::*;
use game::{Game, Mode, Mood, Options, Phase, Pulse};
use library::{Library, Preview, collect_images};
use rodio::{OutputStream, OutputStreamHandle, Source, source::SineWave};
use serde::{Deserialize, Serialize};
use spotify::{Client as SpotifyClient, Event as SpotifyEvent};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const BG: Color32 = Color32::from_rgb(16, 19, 26);
const BORDER: Color32 = Color32::from_rgb(49, 56, 70);
const CARD: Color32 = Color32::from_rgb(26, 31, 41);
const INK: Color32 = Color32::from_rgb(243, 239, 230);
const MUTED: Color32 = Color32::from_rgb(183, 188, 198);
const ORANGE: Color32 = Color32::from_rgb(255, 164, 103);
const MINT: Color32 = Color32::from_rgb(157, 218, 200);
// Searches stack into one Booru list up to this size.
const MAX_RESULTS: usize = 1000;

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    options: Options,
    photos: Library,
    limits: Limits,
    profiles: BTreeMap<String, Profile>,
    preview_changes: bool,
    connection_mode: ConnectionMode,
    server: String,
    volume: f32,
    soloist_executable: Option<PathBuf>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            options: Options::default(),
            photos: Library::default(),
            connection_mode: ConnectionMode::default(),
            server: "ws://127.0.0.1:12345".into(),
            limits: Limits::default(),
            profiles: BTreeMap::new(),
            preview_changes: true,
            volume: 1.,
            soloist_executable: None,
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("BOORUCONTROLLER_SETTINGS") {
        return Some(PathBuf::from(path));
    }
    Some(
        PathBuf::from(std::env::var_os("HOME")?)
            .join("Library/Application Support/BooruController/settings.json"),
    )
}

#[derive(PartialEq, Clone, Copy, Hash)]
enum Page {
    Session,
    Pictures,
    Booru,
    Player,
    Intiface,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum PictureSource {
    #[default]
    Local,
    Booru,
    Both,
}
enum BooruResult {
    SignIn(Site, Result<(), String>),
    Search(BooruQuery, Result<booru::SearchPage, String>),
}
#[derive(Clone)]
struct BooruQuery {
    site: Site,
    tags: String,
    public: bool,
    options: guest::Options,
    page: usize,
    limit: usize,
}
#[derive(Default)]
struct SearchFilters {
    tags: String,
    animated: bool,
}
#[derive(Default)]
struct BooruAccount {
    login: ApiLogin,
    show_login: bool,
    signed_in: bool,
}
struct BooruView {
    site: Site,
    source: PictureSource,
    filters: [SearchFilters; Site::ALL.len()],
    display_all: bool,
    edit_search: bool,
    page_number: usize,
    applied: guest::Options,
    guest_limit: usize,
    links: String,
    limit: usize,
    watch: Option<downloads::Watch>,
    browser: Option<browser::Browser>,
    browser_downloads: Option<tempfile::TempDir>,
    accounts: [BooruAccount; Site::ALL.len()],
    job: Option<std::sync::mpsc::Receiver<BooruResult>>,
    next_query: Option<BooruQuery>,
    results: Vec<String>,
    thumbnails: BTreeMap<String, String>,
    selected: BTreeSet<String>,
    saved: Option<Vec<String>>,
    gallery: gallery::Thumbnails,
    reveal_result: Option<usize>,
    index: usize,
    status: String,
}
impl Default for BooruView {
    fn default() -> Self {
        Self {
            site: Site::default(),
            source: PictureSource::Local,
            filters: Default::default(),
            display_all: false,
            edit_search: false,
            page_number: 1,
            applied: guest::Options::default(),
            guest_limit: 42,
            links: String::new(),
            limit: 24,
            watch: None,
            browser: None,
            browser_downloads: None,
            accounts: Default::default(),
            job: None,
            next_query: None,
            results: Vec::new(),
            thumbnails: BTreeMap::new(),
            selected: BTreeSet::new(),
            saved: None,
            gallery: gallery::Thumbnails::default(),
            reveal_result: None,
            index: 0,
            status: String::new(),
        }
    }
}
impl BooruView {
    fn filters(&self) -> &SearchFilters {
        &self.filters[self.site as usize]
    }
    fn guest_options(&self) -> guest::Options {
        guest::Options {
            display_all: self.display_all,
            animated: self.filters().animated,
        }
    }
    fn query(&self) -> String {
        let filters = self.filters();
        if filters.animated && !filters.tags.split_whitespace().any(|t| t == "animated") {
            format!("{} animated", filters.tags)
        } else {
            filters.tags.clone()
        }
    }
    fn start_watch(&mut self, ctx: &Context, folder: PathBuf, named_only: bool) -> bool {
        match downloads::Watch::start(folder, named_only, ctx.clone()) {
            Ok(watch) => {
                self.watch = Some(watch);
                self.status.clear();
                true
            }
            Err(_) => {
                self.status="Cannot read the folder. Choose an accessible folder or enable Downloads access for BooruController.".into();
                false
            }
        }
    }

    fn open_private(&mut self, ctx: &Context, url: &str) {
        if self.browser_downloads.is_none() {
            match tempfile::Builder::new()
                .prefix("booru-downloads-")
                .tempdir()
            {
                Ok(dir) => self.browser_downloads = Some(dir),
                Err(e) => {
                    self.status = format!("Could not create temporary downloads folder: {e}");
                    return;
                }
            }
        }
        let folder = self.browser_downloads.as_ref().unwrap().path().to_owned();
        match browser::Browser::open(url, &folder) {
            Ok(browser) => {
                self.browser = Some(browser);
                if self
                    .watch
                    .as_ref()
                    .is_none_or(|watch| watch.folder != folder)
                {
                    self.start_watch(ctx, folder, false);
                }
                ctx.request_repaint_after(Duration::from_secs(1));
            }
            Err(error) => self.status = error,
        }
    }

    fn poll_browser(&mut self, ctx: &Context) {
        if let Some(browser) = &mut self.browser {
            if browser.is_running() {
                ctx.request_repaint_after(Duration::from_secs(1));
            } else {
                self.browser = None;
            }
        }
    }

    fn download_controls(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("Private browser").strong());
        ui.horizontal_wrapped(|ui| {
            if action(ui, "Open private browser").clicked() {
                let url = match self.site {
                    Site::Gelbooru => guest::page_url(&self.query(), self.page_number),
                    site => booru::browser_search(site, &self.query()),
                };
                self.open_private(ui.ctx(), &url);
            }
            if self.browser.is_some() && ui.button("Close private browser").clicked() {
                self.browser = None;
            }
        });
        secondary(
            ui,
            "The private browser uses a temporary profile and opens only Booru HTTPS sites and their media hosts. Safe Browsing is off for this window.",
        );
        ui.separator();
        ui.label(RichText::new("Automatic import").strong());
        ui.horizontal_wrapped(|ui| {
            if self.watch.is_some() {
                if ui.button("Stop importing").clicked() {
                    self.watch = None;
                    self.status = "Automatic import stopped.".into();
                }
            } else if self.site == Site::Gelbooru
                && ui.button("Watch Downloads").clicked()
                && let Some(home) = std::env::var_os("HOME")
            {
                self.start_watch(ui.ctx(), PathBuf::from(home).join("Downloads"), true);
            } else if ui.button("Watch dedicated folder…").clicked()
                && let Some(folder) = rfd::FileDialog::new()
                    .set_title("Import all new supported media in this folder")
                    .pick_folder()
            {
                self.start_watch(ui.ctx(), folder, false);
            }
        });
        if let Some(watch) = &self.watch {
            let what = if watch.named_only {
                "new gelbooru_ files"
            } else {
                "all new media"
            };
            let target = if self
                .browser_downloads
                .as_ref()
                .is_some_and(|dir| dir.path() == watch.folder)
            {
                "temporary browser downloads".to_owned()
            } else {
                watch.folder.display().to_string()
            };
            ui.label(RichText::new(format!("Watching {target} for {what}")).color(MINT));
        }
        secondary(
            ui,
            "Supported browser downloads join the Booru list and stay available until quit. Files from folders you choose stay on your Mac.",
        );
    }

    fn add_links(&mut self) {
        match booru::direct_links(&self.links, self.site) {
            Err(message) => self.status = message,
            Ok(links) => {
                if self.results.len() + links.iter().filter(|s| !self.results.contains(s)).count()
                    > MAX_RESULTS
                {
                    self.status =
                        format!("Clear the current list or keep it to {MAX_RESULTS} items.");
                    return;
                }
                let first = self.results.len();
                for link in links {
                    if !self.results.contains(&link) {
                        self.results.push(link);
                    }
                }
                if self.results.len() > first {
                    self.index = first;
                }
                self.status = format!("{} items available.", self.results.len());
                self.links.clear();
                self.edit_search = false;
            }
        }
    }
    fn run(&mut self, ctx: &Context, sign_in: bool) {
        let query = self.search_query();
        if !sign_in {
            self.next_query = None;
        }
        self.start_query(ctx, query, sign_in);
    }

    fn search_query(&self) -> BooruQuery {
        let public =
            self.site == Site::Gelbooru && !self.accounts[Site::Gelbooru as usize].signed_in;
        BooruQuery {
            site: self.site,
            tags: self.query(),
            public,
            options: self.guest_options(),
            page: if public { self.page_number } else { 1 },
            limit: if public { self.guest_limit } else { self.limit },
        }
    }

    fn start_query(&mut self, ctx: &Context, query: BooruQuery, sign_in: bool) {
        let site = query.site;
        let account = &self.accounts[site as usize];
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let login = if site.account_options().is_some() && (sign_in || account.signed_in) {
            account.login.clone()
        } else {
            ApiLogin::default()
        };
        self.job = Some(rx);
        self.status = if sign_in {
            format!("Checking {} account…", site.label())
        } else {
            format!("Loading {} page {}…", site.label(), query.page)
        };
        std::thread::spawn(move || {
            let result = if sign_in {
                BooruResult::SignIn(site, booru::sign_in(site, &login))
            } else {
                let results = if query.public {
                    guest::search(&query.tags, query.options, query.page, query.limit)
                } else {
                    booru::search_with_options(
                        site,
                        &query.tags,
                        query.page,
                        query.limit,
                        &login,
                        query.options.display_all,
                    )
                };
                BooruResult::Search(query, results)
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
    fn receive(&mut self) {
        let Some(result) = self.job.as_ref().and_then(|job| job.try_recv().ok()) else {
            return;
        };
        self.job = None;
        match result {
            BooruResult::SignIn(site, Ok(())) => {
                self.watch = None;
                self.next_query = None;
                self.accounts[site as usize].signed_in = true;
                self.status = format!("Signed in to {} for this run.", site.label());
            }
            BooruResult::SignIn(site, Err(error)) => self.search_error(site, error),
            BooruResult::Search(query, Err(error)) => self.search_error(query.site, error),
            BooruResult::Search(mut query, Ok(page)) => {
                if query.public {
                    self.watch = None;
                    self.applied = query.options;
                }
                let mut keys = Vec::new();
                for post in page.posts {
                    if !query.public && query.options.animated && media::format(&post.key).is_none()
                    {
                        continue;
                    }
                    if self.thumbnails.len() < MAX_RESULTS
                        && let Some(thumbnail) = post.thumbnail
                    {
                        self.thumbnails.insert(post.key.clone(), thumbnail);
                    }
                    keys.push(post.key);
                }
                let added = self.stack(keys);
                if added > 0 {
                    self.reveal_result = Some(self.index);
                }
                self.status = format!(
                    "{added} added from {} page {}.",
                    query.site.label(),
                    query.page
                );
                query.page += 1;
                self.next_query =
                    (page.has_more && query.page <= 10_000 && self.results.len() < MAX_RESULTS)
                        .then_some(query);
                self.edit_search = false;
            }
        }
    }

    fn search_error(&mut self, site: Site, error: String) {
        if matches!(
            error.as_str(),
            booru::CREDENTIAL_ERROR | booru::RULE34_CREDENTIAL_ERROR
        ) {
            let account = &mut self.accounts[site as usize];
            account.signed_in = false;
            account.login.api_key.clear();
            self.next_query = None;
        }
        self.status = error;
    }
    // New searches add to the list instead of replacing it. Shows the first new item.
    fn stack(&mut self, results: Vec<String>) -> usize {
        let first = self.results.len();
        for item in results {
            if self.results.len() < MAX_RESULTS && !self.results.contains(&item) {
                self.results.push(item);
            }
        }
        if self.results.len() > first {
            self.index = first;
        }
        self.results.len() - first
    }
}
struct LimitTest {
    device: Arc<Device>,
    kind: Kind,
    limits: Limits,
    start: Instant,
    duration: Duration,
    manual: bool,
}
impl LimitTest {
    fn new(
        device: Arc<Device>,
        limits: Limits,
        kind: Kind,
        minimum: bool,
        manual: bool,
    ) -> Option<Self> {
        let (limits, duration) = limits.preview(kind, minimum)?;
        let start = Instant::now()
            + if manual {
                Duration::ZERO
            } else {
                Duration::from_millis(180)
            };
        Some(Self {
            device,
            kind,
            limits,
            start,
            duration,
            manual,
        })
    }
    fn drive(&self, now: Instant) -> Option<Drive> {
        let end = self.start + self.duration;
        (now >= self.start && now < end)
            .then(|| Drive(self.device.clone(), self.limits, Signal::Preview(end)))
    }
}

fn limit_row(
    ui: &mut Ui,
    label: &str,
    slider: Slider<'_>,
    can_test: bool,
    auto: bool,
) -> Option<bool> {
    ui.horizontal_wrapped(|ui| {
        ui.add_sized([110., 22.], Label::new(label));
        let changed = ui.add(slider).changed();
        let manual = ui
            .add_enabled(can_test, Button::new("Test"))
            .on_hover_text(format!("Briefly test {label} only"))
            .clicked();
        (manual || (changed && auto)).then_some(manual)
    })
    .inner
}

struct App {
    settings: Settings,
    settings_writable: bool,
    mascot: mascot::Mascot,
    page: Page,
    fullscreen: bool,
    game: Option<Game>,
    preparation: Option<preparation::Preparation>,
    preview: Preview,
    upcoming: BTreeMap<String, Preview>,
    session_frame: Option<TextureHandle>,
    waiting_for_media: bool,
    reset: cleanup::Review,
    trashing: Option<std::sync::mpsc::Receiver<cleanup::Report>>,
    // Set once the quit prompt is confirmed, so the next close request goes through.
    quitting: bool,
    motion: motion::Player,
    booru: BooruView,
    devices: Vec<Arc<Device>>,
    client: Option<Client>,
    // Set once a connection lists devices; cleared only by Disconnect. While set,
    // a lost connection is retried every few seconds.
    keep_alive: bool,
    reconnect_at: Option<Instant>,
    session_keys: BTreeSet<String>,
    // Last real output of this session, repeated through loading, slide changes and rests.
    hold: Option<Signal>,
    spotify: Option<SpotifyClient>,
    music_wanted: Option<bool>,
    spotify_resume_after_pause: bool,
    spotify_installing: bool,
    spotify_ready: bool,
    spotify_paired: bool,
    spotify_track: Option<spotify::Track>,
    spotify_position_ms: u32,
    spotify_playing: bool,
    spotify_volume: u16,
    spotify_key: String,
    limit_test: Option<LimitTest>,
    save_at: Option<Instant>,
    scanning: bool,
    status: String,
    notice: String,
    last: Instant,
    sound: Option<(OutputStream, OutputStreamHandle)>,
    picture_index: usize,
    import: Option<std::sync::mpsc::Receiver<Vec<String>>>,
}

impl App {
    fn new(ctx: &Context) -> Self {
        Self::style(ctx);
        let (settings, writable, notice) = match settings_path() {
            Some(path) => match fs::read(path) {
                Ok(data) => match serde_json::from_slice(&data) {
                    Ok(settings) => (settings, true, String::new()),
                    Err(error) => (
                        Settings::default(),
                        false,
                        format!(
                            "Settings could not be read ({error}). The saved file is preserved."
                        ),
                    ),
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    (Settings::default(), true, String::new())
                }
                Err(error) => (
                    Settings::default(),
                    false,
                    format!("Settings could not be read ({error}). The saved file is preserved."),
                ),
            },
            None => (Settings::default(), true, String::new()),
        };
        let mut app = Self::with_settings(settings);
        app.settings_writable = writable;
        app.notice = notice;
        app
    }
    fn style(ctx: &Context) {
        let mut fonts = FontDefinitions::default();
        fonts.font_data.insert(
            "Inter Medium".into(),
            Arc::new(FontData::from_static(include_bytes!(
                "../packaging/fonts/Inter-Medium.ttf"
            ))),
        );
        fonts.font_data.insert(
            "Inter SemiBold".into(),
            Arc::new(FontData::from_static(include_bytes!(
                "../packaging/fonts/Inter-SemiBold.ttf"
            ))),
        );
        let body = fonts.families.entry(FontFamily::Proportional).or_default();
        body.insert(0, "Inter Medium".into());
        let heading_family = FontFamily::Name("Inter heading".into());
        let mut heading_fonts = body.clone();
        heading_fonts.insert(0, "Inter SemiBold".into());
        fonts.families.insert(heading_family.clone(), heading_fonts);
        ctx.set_fonts(fonts);
        let mut style = (*ctx.style()).clone();
        style.visuals = Visuals::dark();
        style.visuals.override_text_color = Some(INK);
        style.visuals.panel_fill = BG;
        style.visuals.window_fill = CARD;
        style.visuals.extreme_bg_color = Color32::from_rgb(17, 20, 26);
        style.visuals.selection.bg_fill = Color32::from_rgb(106, 65, 44);
        style.visuals.selection.stroke = Stroke::new(1_f32, ORANGE);
        style.visuals.window_corner_radius = 20.into();
        style.visuals.menu_corner_radius = 16.into();
        style.visuals.slider_trailing_fill = true;
        style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, BORDER);
        let w = &mut style.visuals.widgets;
        for (state, fill) in [
            (&mut w.inactive, [43, 51, 65]),
            (&mut w.hovered, [59, 70, 89]),
            (&mut w.active, [91, 65, 51]),
            (&mut w.open, [71, 55, 48]),
        ] {
            state.corner_radius = 16.into();
            state.weak_bg_fill = Color32::from_rgb(fill[0], fill[1], fill[2]);
            state.bg_fill = state.weak_bg_fill;
            state.bg_stroke = Stroke::NONE;
        }
        style.spacing.interact_size.y = 30.;
        style.spacing.slider_width = 170.;
        style.animation_time = if objc2_app_kit::NSWorkspace::sharedWorkspace()
            .accessibilityDisplayShouldReduceMotion()
        {
            0.
        } else {
            0.18
        };

        style.visuals.hyperlink_color = ORANGE;
        style.spacing.item_spacing = vec2(8., 12.);
        style.spacing.button_padding = vec2(12., 7.);
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(16.));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(14.));
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::new(26., heading_family));
        ctx.set_style(style);
    }

    fn with_settings(mut settings: Settings) -> Self {
        let options = &mut settings.options;
        options.minutes = options.minutes.clamp(5, 240);
        options.chance = options.chance.min(100);
        options.go = options.go.clamp(0.25, 3.);
        options.rest = options.rest.clamp(0.25, 3.);
        options.slides = options.slides.map(|v| v.clamp(5, 999));
        options.cycle_secs = options.cycle_secs.map(|v| v.clamp(1, 120));
        settings.volume = settings.volume.clamp(0., 1.);
        settings.limits.normalize();
        for profile in settings.profiles.values_mut() {
            profile.limits.normalize();
        }
        Self {
            settings,
            settings_writable: true,
            mascot: mascot::Mascot::default(),
            page: Page::Session,
            fullscreen: false,
            game: None,
            preparation: None,
            preview: Preview::default(),
            upcoming: BTreeMap::new(),
            session_frame: None,
            waiting_for_media: false,
            reset: cleanup::Review::default(),
            trashing: None,
            quitting: false,
            motion: motion::Player::default(),
            booru: BooruView::default(),
            devices: vec![],
            client: None,
            keep_alive: false,
            reconnect_at: None,
            session_keys: BTreeSet::new(),
            hold: None,
            spotify: None,
            music_wanted: None,
            spotify_resume_after_pause: false,
            spotify_installing: false,
            spotify_ready: false,
            spotify_paired: false,
            spotify_track: None,
            spotify_position_ms: 0,
            spotify_playing: false,
            spotify_volume: 50,
            spotify_key: String::new(),
            limit_test: None,
            save_at: None,
            scanning: false,
            status: "Disconnected".into(),
            notice: String::new(),
            last: Instant::now(),
            sound: None,
            picture_index: 0,
            import: None,
        }
    }

    fn save_settings(&self, path: Option<PathBuf>) -> std::io::Result<()> {
        if !self.settings_writable {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "saved settings were unreadable and were left untouched",
            ));
        }
        if let Some(path) = path {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let temporary = path.with_extension("tmp");
            fs::write(&temporary, serde_json::to_vec_pretty(&self.settings)?)?;
            fs::rename(temporary, path)?;
        }
        Ok(())
    }

    fn reset_dialog(&mut self, ctx: &Context) {
        if let Some(rx) = &self.trashing {
            match rx.try_recv() {
                Ok(report) => self.notice.push_str(&format!(
                    " Moved {} photos to Trash. Skipped {} changed or unavailable files.",
                    report.moved, report.skipped
                )),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    Modal::new("trash-progress".into()).show(ctx, |ui| {
                        ui.spinner();
                        ui.label("Moving selected photos to Trash…");
                    });
                    return;
                }
                Err(_) => self
                    .notice
                    .push_str(" Photo cleanup stopped. Check Trash before retrying."),
            }
            self.trashing = None;
            if self.quitting {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            ctx.request_repaint();
        }
        if let Some(files) = self.reset.show(ctx, &self.booru) {
            self.quitting = true;
            self.trashing = files.trash(ctx);
            if self.trashing.is_none() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn stop_output(&mut self) {
        self.session_keys.clear();
        self.hold = None;
        self.limit_test = None;
        if let Some(client) = &self.client {
            client.drive(vec![]);
        }
    }

    fn set_devices(&mut self, devices: Vec<Arc<Device>>) {
        if self
            .limit_test
            .as_ref()
            .is_some_and(|t| !devices.iter().any(|d| Arc::ptr_eq(d, &t.device)))
        {
            self.limit_test = None;
        }
        for d in &devices {
            self.settings
                .profiles
                .entry(d.key.clone())
                .or_insert_with(|| d.category().profile(self.settings.limits));
        }
        self.devices = devices;
    }

    fn enabled_devices(&self) -> impl Iterator<Item = &Arc<Device>> {
        self.devices.iter().filter(|d| {
            self.settings
                .profiles
                .get(&d.key)
                .is_some_and(|p| p.enabled)
                && d.kinds().next().is_some()
                && (self.game.is_none() || self.session_keys.contains(&d.key))
        })
    }

    fn tick_settings(&mut self, ctx: &Context, path: impl FnOnce() -> Option<PathBuf>) {
        let now = Instant::now();
        if let Some(at) = self.save_at {
            if now >= at {
                self.save_at = None;
                if let Err(e) = self.save_settings(path()) {
                    self.notice = format!("Could not save device settings ({e}).");
                }
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        if let Some(test) = &mut self.limit_test {
            if self.page != Page::Intiface
                || self.game.is_some()
                || self.reset.open
                || now >= test.start + test.duration
                || !self.settings.profiles[&test.device.key].enabled
                || !ctx.input(|i| i.focused)
            {
                self.limit_test = None;
            } else {
                if !test.manual && now < test.start && ctx.input(|i| i.pointer.any_down()) {
                    test.start = now + Duration::from_millis(180);
                }
                ctx.request_repaint_after(Duration::from_millis(20));
            }
        }
    }

    fn poll_device(&mut self, ctx: &Context) {
        let events: Vec<_> = self
            .client
            .as_ref()
            .map(|c| c.events.try_iter().collect())
            .unwrap_or_default();
        for event in events {
            match event {
                Event::List(devices) => {
                    self.keep_alive =
                        self.settings.connection_mode == ConnectionMode::IntifaceCentral;
                    self.set_devices(devices);
                    if !self.scanning {
                        self.status = format!("Connected · {} device(s)", self.devices.len());
                    }
                }
                Event::Info(message) => {
                    self.scanning = message.starts_with("Scanning");
                    self.status = message;
                }
                Event::Lost(message) => {
                    self.client = None;
                    self.devices.clear();
                    self.scanning = false;
                    if self.keep_alive {
                        // Keep the session's devices so they rejoin after reconnecting.
                        self.reconnect_at = Some(Instant::now() + Duration::from_secs(3));
                        self.status = format!("{message} Reconnecting…");
                    } else {
                        self.stop_output();
                        self.status = message;
                    }
                }
            }
        }
        if let Some(at) = self.reconnect_at {
            if Instant::now() >= at {
                self.reconnect_at = None;
                self.client = Some(Client::connect(
                    self.settings.connection_mode,
                    self.settings.server.clone(),
                ));
                self.status = "Connecting…".into();
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        if self.client.is_some() {
            ctx.request_repaint_after(Duration::from_millis(90));
        }
    }

    fn poll_downloads(&mut self) {
        let Some(watch) = &self.booru.watch else {
            return;
        };
        let messages: Vec<_> = watch.events.try_iter().collect();
        for message in messages {
            match message {
                Ok(files) => self.add_downloads(files),
                Err(_) => {
                    self.booru.watch = None;
                    self.booru.status = "Import stopped because the folder is unavailable.".into();
                    return;
                }
            }
        }
    }
    fn add_downloads(&mut self, files: Vec<String>) {
        let mut added = 0;
        for file in files {
            if self.booru.results.len() >= MAX_RESULTS {
                self.booru.watch = None;
                self.booru.status = format!(
                    "List full. Automatic import stopped at {MAX_RESULTS} items. Clear the list to start a new batch."
                );
                return;
            }
            if self.booru.results.contains(&file) || self.settings.photos.hidden.contains(&file) {
                continue;
            }
            self.booru.results.push(file);
            added += 1;
        }
        if added > 0 {
            self.booru.status = format!(
                "Added {added} downloads · {} items available.",
                self.booru.results.len()
            );
        }
    }

    fn session_pictures(&self) -> Vec<String> {
        let local = self.booru.source != PictureSource::Booru;
        let remote = self.booru.source != PictureSource::Local;
        let mut deck = if local {
            self.settings.photos.deck()
        } else {
            Vec::new()
        };
        if remote {
            deck.extend(
                self.booru
                    .saved
                    .as_ref()
                    .unwrap_or(&self.booru.results)
                    .iter()
                    .cloned(),
            );
        }
        let mut seen = std::collections::HashSet::new();
        deck.retain(|path| {
            !self.settings.photos.hidden.contains(path) && seen.insert(path.clone())
        });
        deck
    }

    fn build_session(&mut self) -> Option<Game> {
        let deck = self.session_pictures();
        if deck.is_empty()
            && (self.booru.source == PictureSource::Booru
                || self.settings.options.mode == Mode::Slideshow)
        {
            self.notice = "Add local pictures or load Booru search results before starting.".into();
            return None;
        }
        self.notice.clear();
        Some(Game::new(
            self.settings.options.clone(),
            deck,
            self.settings
                .photos
                .finish
                .as_ref()
                .filter(|path| {
                    self.booru.source != PictureSource::Booru
                        && !self.settings.photos.hidden.contains(*path)
                })
                .cloned(),
            game::cues(),
        ))
    }

    fn begin_session(&mut self, game: Game, preview: Preview) {
        self.stop_output();
        self.session_keys = self.enabled_devices().map(|d| d.key.clone()).collect();
        self.last = Instant::now();
        self.motion.reset();
        self.upcoming.clear();
        self.session_frame = None;
        self.waiting_for_media = false;
        self.preview = preview;
        self.game = Some(game);
    }

    fn start(&mut self, ctx: &Context) {
        if let Some(game) = self.build_session() {
            self.stop_output();
            self.preparation = Some(preparation::Preparation::start(ctx, game, self.booru.applied));
        }
    }

    fn poll_preparation(&mut self, ctx: &Context) {
        if let Some(mut preparation) = self.preparation.take() {
            match preparation.poll(ctx) {
                Ok(true) => self.begin_session(preparation.game.take().unwrap(), std::mem::take(&mut preparation.first)),
                Ok(false) => self.preparation = Some(preparation),
                Err(err) => self.notice = err,
            }
        }
    }

    fn end_session(&mut self) {
        self.game = None;
        self.upcoming.clear();
        self.preview.clear_media();
        self.session_frame = None;
        self.waiting_for_media = false;
        self.stop_output();
    }

    fn drive_requests(&self) -> Vec<Drive> {
        let Some(game) = &self.game else {
            return self
                .limit_test
                .as_ref()
                .and_then(|t| t.drive(Instant::now()))
                .into_iter()
                .collect();
        };
        // Only pausing, ending or Stop devices silences a session. Pause clip counts as pausing.
        if game.paused || self.preview.paused || game.done() || self.waiting_for_media || self.session_keys.is_empty() {
            return vec![];
        }
        let Some(value) = self.session_signal().or(self.hold) else {
            return vec![];
        };
        self.enabled_devices()
            .map(|d| Drive(d.clone(), self.settings.profiles[&d.key].limits, value))
            .collect()
    }

    // What the session asks for right now, before any hold.
    fn session_signal(&self) -> Option<Signal> {
        let game = self.game.as_ref()?;
        if game.phase == Phase::Slide {
            let activity = self.motion.mode == motion::Mode::Sync && self.preview.movie.is_some();
            self.motion.level.map(if activity {
                Signal::Level
            } else {
                Signal::Sample
            })
        } else {
            (game.power() > 0.).then(|| Signal::Steady(game.power()))
        }
    }

    fn update_game(&mut self, ctx: &Context) {
        let dt = std::mem::replace(&mut self.last, Instant::now())
            .elapsed()
            .as_secs_f32();
        if let Some(game) = &mut self.game {
            self.motion.level = None;
            let serial = game.slide_serial;
            let sync = game.phase == Phase::Slide && self.motion.mode != motion::Mode::Off;
            let mut delta = dt;
            if sync
                && !game.paused
                && let Some(key) = game.image()
            {
                self.motion.begin(serial, key, (game.length * 1000.) as u64);
                if let Some((ms, energy)) = self.preview.timing(key, game.phase_time) {
                    // The generated sequence spans the whole slide, even for very short GIFs.
                    let t = if self.motion.mode == motion::Mode::Random {
                        (game.phase_time * 1000.) as u64
                    } else {
                        ms
                    };
                    self.motion.level = self.motion.sample(t, energy);
                } else if self.preview.error.is_none() && dt <= 2. {
                    delta = 0.;
                }
            }
            let clip = self.preview.clip_playing(game.image());
            let beat = !self.waiting_for_media && game.update(delta, clip);
            if game.slide_serial != serial
                && let Some(movie) = &mut self.preview.movie
            {
                // A one-item deck keeps the same clip on the next slide.
                movie.count_again();
            }
            if game.paused || game.slide_serial != serial {
                self.motion.level = None;
            }
            if beat && game.opts.tick && !(game.phase == Phase::Finish && game.opts.quiet_end) {
                if self.sound.is_none() {
                    self.sound = OutputStream::try_default().ok();
                    if self.sound.is_none() {
                        game.opts.tick = false;
                        self.notice = "No audio output available.".into();
                    }
                }
                if let Some((_, handle)) = &self.sound {
                    let source = SineWave::new(880.)
                        .take_duration(Duration::from_millis(24))
                        .amplify(0.15);
                    let _ = handle.play_raw(source.convert_samples());
                }
            }
            if game.done() && !self.session_keys.is_empty() {
                self.stop_output();
            }
            if let Some(signal) = self.session_signal() {
                self.hold = Some(match signal {
                    Signal::Sample(v) => Signal::Held(v),
                    signal => signal,
                });
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        if let Some(client) = &self.client {
            client.drive(self.drive_requests());
        }
    }

    fn update_music(&mut self) {
        let Some(client) = &self.spotify else {
            return;
        };
        // Video audio is always on; any clip that may have sound silences the music first.
        let video_sound =
            self.settings.volume > 0. && self.preview.movie.as_ref().is_some_and(|m| !m.silent);
        let wanted = self
            .game
            .as_ref()
            .map(|game| game.opts.music && !game.paused && !game.done() && !video_sound);
        let previous = std::mem::replace(&mut self.music_wanted, wanted);
        match wanted {
            None if previous.is_some() => {
                self.spotify_resume_after_pause = false;
                client.send(spotify::Request::SetPlaying(false));
            }
            Some(false) if self.spotify_playing => {
                self.spotify_resume_after_pause = true;
                self.spotify_playing = false;
                client.send(spotify::Request::SetPlaying(false));
            }
            Some(true) if std::mem::take(&mut self.spotify_resume_after_pause) => {
                client.send(spotify::Request::SetPlaying(true));
            }
            _ => {}
        }
    }

    /// Drain Spotify worker events. Never blocks a frame.
    fn poll_spotify(&mut self) {
        while let Some(event) = self
            .spotify
            .as_ref()
            .and_then(|client| client.events.try_recv().ok())
        {
            match event {
                SpotifyEvent::Installed => {
                    if self.settings.soloist_executable.take().is_some() {
                        self.save_at = Some(Instant::now());
                    }
                    self.notice = "Spotify Soloist is installed and ready to start.".into();
                }
                SpotifyEvent::Ready => self.spotify_ready = true,
                SpotifyEvent::Paired(paired) => {
                    self.spotify_paired = paired;
                    if !paired {
                        self.spotify_track = None;
                        self.spotify_playing = false;
                        self.spotify_resume_after_pause = false;
                    }
                }
                SpotifyEvent::Playback(state) => {
                    self.spotify_track = state.track;
                    self.spotify_position_ms = state.position_ms;
                    self.spotify_playing = state.playing;
                    if let Some(volume) = state.volume {
                        self.spotify_volume = volume;
                    }
                }
                SpotifyEvent::CommandFailed => {
                    self.notice =
                        "Spotify Soloist couldn’t apply the last playback command.".into();
                }
                SpotifyEvent::Ended(error) => {
                    self.spotify = None;
                    self.spotify_installing = false;
                    self.spotify_ready = false;
                    self.spotify_paired = false;
                    self.spotify_track = None;
                    self.spotify_playing = false;
                    self.music_wanted = None;
                    self.spotify_resume_after_pause = false;
                    if let Some(error) = error {
                        self.notice = error;
                    }
                }
            }
        }
    }

    fn select_files(&mut self, ctx: &Context, folder: bool) {
        let dialog =
            rfd::FileDialog::new().add_filter("Photos, GIFs and videos", library::EXTENSIONS);
        let paths = if folder {
            dialog.pick_folder().into_iter().collect()
        } else {
            dialog.pick_files().unwrap_or_default()
        };
        if paths.is_empty() {
            return;
        }
        let nested = self.settings.photos.nested;
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        self.import = Some(receiver);
        std::thread::spawn(move || {
            let images = paths
                .iter()
                .flat_map(|p| collect_images(p, nested))
                .take(20_000)
                .collect();
            let _ = sender.send(images);
            ctx.request_repaint();
        });
    }

    fn keys(&mut self, ctx: &Context) {
        if self.preparation.is_some() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.preparation = None;
            return;
        }
        if ctx.wants_keyboard_input() && !self.fullscreen {
            return;
        }
        let pressed = |key| ctx.input(|i| i.key_pressed(key));
        if self.reset.open || self.trashing.is_some() {
            return;
        }
        if self.fullscreen && pressed(Key::Escape) {
            if let Some(g) = &mut self.game {
                g.paused = true;
            }
            self.full_view(ctx, false);
            return;
        }
        if pressed(Key::F)
            && (self.game.is_some()
                || self.fullscreen
                || (matches!(self.page, Page::Booru | Page::Pictures)
                    && self.preview.texture.is_some()))
        {
            self.full_view(ctx, !self.fullscreen);
        }
        if self.game.is_none() && self.fullscreen {
            if pressed(Key::ArrowLeft) || pressed(Key::A) {
                self.browse_skip(true);
            }
            if pressed(Key::ArrowRight) || pressed(Key::D) {
                self.browse_skip(false);
            }
            if pressed(Key::Space) && self.preview.movie.is_some() {
                self.preview.paused = !self.preview.paused;
            }
        }
        let Some(game) = &mut self.game else { return };
        if pressed(Key::Escape) {
            self.end_session();
            return;
        }
        if pressed(Key::P) || pressed(Key::Space) {
            game.paused = !game.paused;
        }
        if pressed(Key::M) {
            game.opts.tick = !game.opts.tick;
        }
        if pressed(Key::ArrowLeft) || pressed(Key::A) {
            game.skip(true);
        }
        if pressed(Key::ArrowRight) || pressed(Key::D) {
            game.skip(false);
        }
        if let Some(path) = game.image().map(str::to_owned) {
            if pressed(Key::B) && !path.starts_with("https://") {
                self.settings.photos.bookmarks.insert(path.clone());
            }
            if pressed(Key::X) {
                if !path.starts_with("https://") {
                    self.settings.photos.hidden.insert(path.clone());
                }
                game.block(&path);
            }
        }
    }
}

// Retain one timestamp per surface, never one per file or frame.
fn appearance(ui: &Ui, id: Id, value: impl std::hash::Hash) -> f32 {
    let duration = ui.style().animation_time as f64;
    if duration <= 0. {
        return 1.;
    }
    let now = ui.input(|i| i.time);
    let pass = ui.ctx().cumulative_pass_nr();
    let key = Id::new(value);
    let elapsed = ui.ctx().data_mut(|data| {
        let state = data.get_temp_mut_or_insert_with(id, || (key, now, pass));
        if state.0 != key || pass > state.2 + 1 {
            *state = (key, now, pass);
        }
        state.2 = pass;
        now - state.1
    });
    let t = (elapsed / duration).clamp(0., 1.) as f32;
    if t < 1. {
        ui.ctx().request_repaint();
    }
    1. - 0.85 * (1. - t).powi(3)
}

fn nav(ui: &mut Ui, page: &mut Page) {
    Frame::new()
        .corner_radius(25)
        .fill(CARD)
        .inner_margin(4)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.;
                for (dest, label) in [
                    (Page::Session, "Session"),
                    (Page::Pictures, "Pictures"),
                    (Page::Booru, "Booru"),
                    (Page::Player, "Player"),
                    (Page::Intiface, "Devices"),
                ] {
                    let selected = *page == dest;
                    let amount = if ui.style().animation_time == 0. {
                        if selected { 1. } else { 0. }
                    } else {
                        ui.ctx().animate_bool(Id::new(("nav", label)), selected)
                    };
                    let fill = Color32::from_rgb(
                        (CARD.r() as f32 + (ORANGE.r() - CARD.r()) as f32 * amount) as u8,
                        (CARD.g() as f32 + (ORANGE.g() - CARD.g()) as f32 * amount) as u8,
                        (CARD.b() as f32 + (ORANGE.b() - CARD.b()) as f32 * amount) as u8,
                    );
                    let text =
                        RichText::new(label)
                            .strong()
                            .color(if amount > 0.45 { BG } else { INK });
                    let button = Button::new(text)
                        .min_size(vec2(84., 32.))
                        .corner_radius(18)
                        .stroke(Stroke::NONE);
                    if ui
                        .add(if amount > 0. {
                            button.fill(fill)
                        } else {
                            button.frame(false)
                        })
                        .clicked()
                    {
                        *page = dest;
                    }
                }
            });
        });
}

impl App {
    fn brand(&mut self, ui: &mut Ui) {
        self.mascot.show(ui, self.trashing.is_some());
        ui.label(RichText::new("BooruController").heading().size(20.));
    }

    fn heading(&mut self, ui: &mut Ui, text: &str) {
        ui.label(RichText::new(text).heading().size(28.));
    }
}
fn secondary(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(MUTED));
}
fn section_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).heading().size(18.));
}
fn action(ui: &mut Ui, text: &str) -> Response {
    ui.add(Button::new(RichText::new(text).color(BG).strong()).fill(ORANGE))
}
fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1_f32, BORDER))
        .corner_radius(18.)
        .inner_margin(16.)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            body(ui)
        });
}

impl App {
    fn setup(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            self.heading(ui, "Session setup");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if action(ui, "Start session").clicked() {
                    self.start(ui.ctx());
                }
            });
        });
        if ui.available_width() >= 820. {
            ui.columns(2, |columns| {
                self.session_pacing(&mut columns[0]);
                self.session_media(&mut columns[1]);
            });
        } else {
            self.session_pacing(ui);
            self.session_media(ui);
        }
    }

    fn session_pacing(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            section_title(ui, "Session mode");
            let options = &mut self.settings.options;
            ui.horizontal_wrapped(|ui| {
                for mode in [Mode::Edge, Mode::Endurance, Mode::Slideshow] {
                    ui.selectable_value(&mut options.mode, mode, format!("{mode:?}"));
                }
            });
            ui.multiply_opacity(appearance(ui, Id::new("mode"), options.mode as usize));
            match options.mode {
                Mode::Edge => {
                    ui.add(
                        Slider::new(&mut options.minutes, 5..=240)
                            .step_by(5.)
                            .suffix(" min")
                            .text("Target duration"),
                    );
                    ui.add(
                        Slider::new(&mut options.chance, 0..=100)
                            .suffix("%")
                            .text("Chance of a final interval"),
                    );
                }
                Mode::Endurance => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Mood");
                        for (mood, label) in [
                            (Mood::Gentle, "Gentle"),
                            (Mood::Average, "Average"),
                            (Mood::Evil, "Hard"),
                        ] {
                            ui.selectable_value(&mut options.mood, mood, label);
                        }
                    });
                    secondary(
                        ui,
                        "The session adds a random number of rounds based on mood.",
                    );
                }
                Mode::Slideshow => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Interval");
                        ui.add(
                            DragValue::new(&mut options.slides[0])
                                .range(5..=999)
                                .suffix(" s"),
                        );
                        ui.label("to");
                        ui.add(
                            DragValue::new(&mut options.slides[1])
                                .range(5..=999)
                                .suffix(" s"),
                        );
                    });
                }
            }
        });
        if self.settings.options.mode == Mode::Slideshow {
            card(ui, |ui| self.motion_setup(ui));
        } else {
            card(ui, |ui| {
                let o = &mut self.settings.options;
                section_title(ui, "Pacing");
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut o.stops, "Rest intervals");
                    ui.checkbox(&mut o.timer, "Elapsed timer");
                    ui.checkbox(&mut o.tick, "Tick sound");
                });
                ui.horizontal_wrapped(|ui| {
                    ComboBox::from_label("Pace indicator")
                        .selected_text(format!("{:?}", o.pulse))
                        .show_ui(ui, |ui| {
                            for pulse in [Pulse::Circle, Pulse::Background, Pulse::Off] {
                                ui.selectable_value(&mut o.pulse, pulse, format!("{pulse:?}"));
                            }
                        });
                    ui.checkbox(&mut o.quiet_end, "Quiet final interval");
                });
                ui.collapsing("Pace and indicator colors", |ui| {
                    ui.add(
                        Slider::new(&mut o.go, 0.25..=3.)
                            .step_by(0.25)
                            .suffix("×")
                            .text("Active pace"),
                    );
                    ui.add(
                        Slider::new(&mut o.rest, 0.25..=3.)
                            .step_by(0.25)
                            .suffix("×")
                            .text("Rest pace"),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.color_edit_button_srgb(&mut o.colors[0]);
                        ui.label("Active color");
                        ui.color_edit_button_srgb(&mut o.colors[1]);
                        ui.label("Rest color");
                    });
                });
            });
        }
    }

    fn session_media(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            section_title(ui, "Media");
            ui.label("Media source");
            ui.horizontal_wrapped(|ui| {
                for (source, label) in [
                    (PictureSource::Local, "Local"),
                    (PictureSource::Booru, "Booru"),
                    (PictureSource::Both, "Both"),
                ] {
                    ui.selectable_value(&mut self.booru.source, source, label);
                }
            });
            let n = self.session_pictures().len();
            secondary(
                ui,
                &format!(
                    "{n} media {} available",
                    if n == 1 { "file" } else { "files" }
                ),
            );
            ui.horizontal_wrapped(|ui| {
                if ui.button("Manage local media").clicked() {
                    self.page = Page::Pictures;
                }
                if ui.button("Search Booru").clicked() {
                    self.page = Page::Booru;
                }
            });
            let options = &mut self.settings.options;
            if options.mode != Mode::Slideshow {
                ui.collapsing("Picture timing", |ui| {
                    ui.checkbox(&mut options.show_rest, "Show pictures during rests");
                    ui.checkbox(&mut options.cycle, "Cycle pictures within intervals");
                    if options.cycle {
                        ui.add(
                            Slider::new(&mut options.cycle_secs[0], 1..=120)
                                .suffix(" s")
                                .text("Active picture interval"),
                        );
                        ui.add(
                            Slider::new(&mut options.cycle_secs[1], 1..=120)
                                .suffix(" s")
                                .text("Final picture interval"),
                        );
                    }
                });
            }
        });
        card(ui, |ui| {
            section_title(ui, "Audio");
            ui.checkbox(&mut self.settings.options.music, "Background music")
                .on_hover_text("Pauses while a video with sound plays");
            if let Some(track) = &self.spotify_track {
                secondary(ui, &track.name);
            }
            let label = if self.spotify.is_some() {
                "Open player"
            } else {
                "Set up Spotify"
            };
            if ui.button(label).clicked() {
                self.page = Page::Player;
            }
        });
    }

    fn motion_setup(&mut self, ui: &mut Ui) {
        use motion::Mode::*;
        let m = &mut self.motion;
        section_title(ui, "Slideshow motion");
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [
                (Off, "Off"),
                (Random, "Random"),
                (Sync, "Media sync"),
                (Pawscript, "Pawscript"),
            ] {
                ui.selectable_value(&mut m.mode, mode, label);
            }
        });
        ui.multiply_opacity(appearance(ui, Id::new("motion-type"), m.mode as usize));
        match m.mode {
            Off => {
                secondary(ui, "The device stays idle during the slideshow.");
                return;
            }
            Random => secondary(
                ui,
                "A new random pattern for each slide. Pause to export it as a .funscript.",
            ),
            Sync => secondary(
                ui,
                "Video and GIF intensity follows frame changes. Still images get a new random pattern.",
            ),
            Pawscript => {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Choose scripts…").clicked()
                        && let Some(files) = rfd::FileDialog::new()
                            .add_filter("Pawscript", &["funscript"])
                            .pick_files()
                    {
                        m.scripts = files;
                    }
                    match m.scripts.as_slice() {
                        [] => secondary(ui, "Choose one .funscript or several to shuffle."),
                        [one] => {
                            secondary(ui, &one.file_name().unwrap_or_default().to_string_lossy())
                        }
                        files => secondary(
                            ui,
                            &format!("{} scripts · random pick per slide", files.len()),
                        ),
                    }
                    if !m.scripts.is_empty() && ui.button("Clear").clicked() {
                        m.scripts.clear();
                    }
                });
                ui.checkbox(
                    &mut m.match_local,
                    "Prefer a matching .funscript beside each local file",
                );
                ui.checkbox(
                    &mut m.repeat,
                    "Repeat short scripts until the slide changes",
                );
                secondary(
                    ui,
                    "Clips use playback time. Images start at zero. Online slides use your chosen files.",
                );
            }
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Device settings").clicked() {
                self.page = Page::Intiface;
            }
            secondary(
                ui,
                if self.enabled_devices().next().is_some() {
                    "Output enabled within device limits."
                } else {
                    "Preview only. Connect or enable a device in Device settings."
                },
            );
        });
    }

    fn pictures(&mut self, ui: &mut Ui) {
        self.heading(ui, "Local media");
        if ui.available_width() >= 820. {
            ui.columns(2, |columns| {
                self.media_import(&mut columns[0]);
                self.media_library_settings(&mut columns[1]);
            });
        } else {
            self.media_import(ui);
            self.media_library_settings(ui);
        }
        let deck = self.settings.photos.deck();
        if deck.is_empty() {
            secondary(
                ui,
                "Add photos, GIFs, videos or a folder to use in a session.",
            );
            return;
        }
        self.picture_index = self.picture_index.min(deck.len() - 1);
        let path = &deck[self.picture_index];
        self.preview.update(ui.ctx(), Some(path), false);
        self.photo(ui, 260.);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Previous").clicked() {
                self.picture_index = (self.picture_index + deck.len() - 1) % deck.len();
            }
            ui.label(format!("{} / {}", self.picture_index + 1, deck.len()));
            if ui.button("Next").clicked() {
                self.picture_index = (self.picture_index + 1) % deck.len();
            }
            let bookmarked = self.settings.photos.bookmarks.contains(path);
            if ui
                .button(if bookmarked {
                    "Remove bookmark"
                } else {
                    "Bookmark"
                })
                .clicked()
            {
                if bookmarked {
                    self.settings.photos.bookmarks.remove(path);
                } else {
                    self.settings.photos.bookmarks.insert(path.clone());
                }
            }
            if ui.button("Hide").clicked() {
                self.settings.photos.hidden.insert(path.clone());
            }
            let is_finish = self.settings.photos.finish.as_ref() == Some(path);
            if ui.button("Remove from library").clicked() {
                self.settings.photos.images.remove(path);
                self.settings.photos.hidden.remove(path);
                self.settings.photos.bookmarks.remove(path);
                if is_finish {
                    self.settings.photos.finish = None;
                }
                return;
            }
            if ui
                .button(if is_finish {
                    "Clear final picture"
                } else {
                    "Use for final interval"
                })
                .clicked()
            {
                self.settings.photos.finish = if is_finish { None } else { Some(path.clone()) };
            }
        });
    }

    fn media_import(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            section_title(ui, "Add media");
            ui.checkbox(&mut self.settings.photos.nested, "Include subfolders");
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(self.import.is_none(), Button::new("Add files…"))
                    .clicked()
                {
                    self.select_files(ui.ctx(), false);
                }
                if ui
                    .add_enabled(self.import.is_none(), Button::new("Add folder…"))
                    .clicked()
                {
                    self.select_files(ui.ctx(), true);
                }
                if self.import.is_some() {
                    ui.spinner();
                }
            });
        });
    }

    fn media_library_settings(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            section_title(ui, "Session library");
            secondary(
                ui,
                &format!(
                    "{} files · {} bookmarks",
                    self.settings.photos.images.len(),
                    self.settings.photos.bookmarks.len()
                ),
            );
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.settings.options.shuffle, "Shuffle");
                ui.checkbox(&mut self.settings.photos.bookmarks_only, "Bookmarks only");
                if !self.settings.photos.hidden.is_empty() && ui.button("Restore hidden").clicked()
                {
                    self.settings.photos.hidden.clear();
                }
            });
        });
    }

    fn booru(&mut self, ui: &mut Ui) {
        self.heading(ui, "Booru media");
        let busy = self.booru.job.is_some();
        let has_results = !self.booru.results.is_empty();
        let mut scroll_top = false;
        ui.horizontal_wrapped(|ui| {
            if has_results {
                let label = if self.booru.edit_search {
                    "Hide search"
                } else {
                    "Edit search"
                };
                if ui.add_enabled(!busy, Button::new(label)).clicked() {
                    self.booru.edit_search = !self.booru.edit_search;
                    scroll_top = self.booru.edit_search;
                }
                if ui.button("Select loaded").clicked() {
                    self.booru
                        .selected
                        .extend(self.booru.results.iter().cloned());
                }
                if ui
                    .add_enabled(
                        !self.booru.selected.is_empty(),
                        Button::new("Clear selection"),
                    )
                    .clicked()
                {
                    self.booru.selected.clear();
                }
                ui.add_enabled_ui(!self.booru.selected.is_empty(), |ui| {
                    if action(ui, "Save for session").clicked() {
                        self.save_booru_selection();
                    }
                });
                if ui
                    .add_enabled(!busy, Button::new("Clear results"))
                    .clicked()
                {
                    self.booru.results.clear();
                    self.booru.selected.clear();
                    self.booru.thumbnails.clear();
                    self.booru.gallery = gallery::Thumbnails::default();
                    self.booru.next_query = None;
                    self.booru.reveal_result = None;
                    self.booru.index = 0;
                    self.booru.status.clear();
                    scroll_top = true;
                }
                secondary(ui, &format!("{} selected", self.booru.selected.len()));
            }
            if let Some(saved) = &self.booru.saved {
                ui.colored_label(MINT, format!("{} saved for session", saved.len()));
            }
            if busy {
                ui.spinner();
            }
        });
        if !self.booru.status.is_empty() {
            secondary(ui, &self.booru.status);
        }
        let mut scroll = ScrollArea::vertical()
            .id_salt("booru-gallery")
            .auto_shrink([false, false]);
        if scroll_top {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show(ui, |ui| {
            if self.booru.results.is_empty() || self.booru.edit_search {
                self.search_panel(ui, busy);
            }
            self.booru_gallery(ui);
            if let Some(query) = self.booru.next_query.clone()
                && ui
                    .add_enabled(!busy, Button::new(format!("Load page {}", query.page)))
                    .clicked()
            {
                self.booru.start_query(ui.ctx(), query, false);
            }
        });
    }

    fn save_booru_selection(&mut self) {
        let selected: Vec<_> = self
            .booru
            .results
            .iter()
            .filter(|path| self.booru.selected.contains(*path))
            .cloned()
            .collect();
        if !selected.is_empty() {
            self.booru.saved = Some(selected);
            if self.booru.source == PictureSource::Local {
                self.booru.source = PictureSource::Booru;
            }
        }
    }

    fn booru_gallery(&mut self, ui: &mut Ui) {
        let gap = ui.spacing().item_spacing.x;
        let columns = ((ui.available_width() + gap) / (160. + gap))
            .floor()
            .max(1.) as usize;
        let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
        self.booru.gallery.poll(ui.ctx());
        let reveal = self.booru.reveal_result.take();
        let mut preview = None;
        for (row, items) in self.booru.results.chunks(columns).enumerate() {
            ui.horizontal(|ui| {
                for (column, key) in items.iter().enumerate() {
                    ui.push_id(key, |ui| {
                        ui.allocate_ui_with_layout(
                            vec2(width, 140.),
                            Layout::top_down(Align::Center),
                            |ui| {
                                ui.set_width(width);
                                let mut selected = self.booru.selected.contains(key);
                                let (tile, click) =
                                    ui.allocate_exact_size(vec2(width, 112.), Sense::click());
                                if reveal == Some(row * columns + column) {
                                    ui.scroll_to_rect(tile, Some(Align::Min));
                                }
                                if ui.is_rect_visible(tile) {
                                    ui.painter().rect_filled(tile, 8, CARD);
                                    let video = media::format(key).is_some_and(|fmt| fmt != "gif");
                                    let thumb =
                                        self.booru.thumbnails.get(key).map(String::as_str).or_else(
                                            || {
                                                (!video && !guest::is_post(key))
                                                    .then_some(key.as_str())
                                            },
                                        );
                                    if let Some(texture) = thumb
                                        .and_then(|path| self.booru.gallery.get(ui.ctx(), path))
                                    {
                                        let size = texture.size_vec2();
                                        let inner = tile.shrink(5.);
                                        let scale =
                                            (inner.width() / size.x).min(inner.height() / size.y);
                                        Image::new(texture).corner_radius(5).paint_at(
                                            ui,
                                            Rect::from_center_size(tile.center(), size * scale),
                                        );
                                    } else {
                                        ui.painter().text(
                                            tile.center(),
                                            Align2::CENTER_CENTER,
                                            if video { "Video" } else { "Media" },
                                            FontId::proportional(13.),
                                            MUTED,
                                        );
                                    }
                                    if selected || click.hovered() {
                                        ui.painter().rect_stroke(
                                            tile,
                                            8,
                                            Stroke::new(
                                                2_f32,
                                                if selected { MINT } else { BORDER },
                                            ),
                                            StrokeKind::Inside,
                                        );
                                    }
                                }
                                if click.on_hover_text("Toggle selection").clicked() {
                                    selected = !selected;
                                }
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut selected, "Select");
                                    if ui.small_button("Preview").clicked() {
                                        preview = Some(row * columns + column);
                                    }
                                });
                                if selected != self.booru.selected.contains(key) {
                                    if selected {
                                        self.booru.selected.insert(key.clone());
                                    } else {
                                        self.booru.selected.remove(key);
                                    }
                                }
                            },
                        );
                    });
                }
            });
        }
        if let Some(index) = preview {
            self.booru.index = index;
            self.full_view(ui.ctx(), true);
        }
    }

    fn search_panel(&mut self, ui: &mut Ui, busy: bool) {
        ui.add_enabled_ui(!busy, |ui| {
            if ui.available_width() >= 820. {
                ui.columns(2, |columns| {
                    self.booru_search_settings(&mut columns[0]);
                    self.booru_import_settings(&mut columns[1]);
                });
            } else {
                self.booru_search_settings(ui);
                self.booru_import_settings(ui);
            }
        });
    }

    fn booru_search_settings(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            section_title(ui, "Search filters");
            let previous = self.booru.site;
            ui.horizontal_wrapped(|ui| {
                let label = ui.label("Source");
                ComboBox::from_id_salt("booru_source")
                    .selected_text(self.booru.site.label())
                    .show_ui(ui, |ui| {
                        for site in Site::ALL {
                            ui.selectable_value(&mut self.booru.site, site, site.label());
                        }
                    })
                    .response
                    .labelled_by(label.id);
            });
            if self.booru.site != previous {
                self.booru.watch = None;
                self.booru.next_query = None;
                self.booru.links.clear();
                self.booru.status.clear();
            }
            let site = self.booru.site;
            let filters = &mut self.booru.filters[site as usize];
            ui.horizontal_wrapped(|ui| {
                let tags = ui.label("Tags");
                ui.add(
                    TextEdit::singleline(&mut filters.tags)
                        .id(Id::new(("booru_tags", site as usize)))
                        .hint_text("landscape")
                        .desired_width(230.)
                        .char_limit(500),
                )
                .labelled_by(tags.id);
            });
            ui.checkbox(&mut filters.animated, "Animated only");
            if site == Site::Gelbooru {
                ui.checkbox(&mut self.booru.display_all, "Display all site content");
            }
            let signed_in = self.booru.accounts[site as usize].signed_in;
            let guest = site == Site::Gelbooru && !signed_in;
            let needs_sign_in = site == Site::Rule34 && !signed_in;
            ui.horizontal_wrapped(|ui| {
                if guest {
                    ui.label("Page");
                    ui.add(DragValue::new(&mut self.booru.page_number).range(1..=10000));
                }
                ui.label("Result limit");
                if guest {
                    ui.add(DragValue::new(&mut self.booru.guest_limit).range(1..=42));
                } else {
                    ui.add(DragValue::new(&mut self.booru.limit).range(1..=100));
                }
            });
            if guest {
                secondary(ui, "Gelbooru limits automated retrieval in guest mode.");
            }
            if needs_sign_in {
                secondary(ui, "Sign in to the Rule34.xxx API to search in the app.");
            }
            ui.add_enabled_ui(!needs_sign_in, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if action(ui, if guest { "Search page" } else { "Search" }).clicked() {
                        self.booru.run(ui.ctx(), false);
                    }
                    if guest && ui.button("Site terms").clicked() {
                        self.booru
                            .open_private(ui.ctx(), "https://gelbooru.com/tos.php");
                    }
                })
            });
        });
    }

    fn booru_import_settings(&mut self, ui: &mut Ui) {
        let site = self.booru.site;
        if let Some(options_url) = site.account_options() {
            card(ui, |ui| {
                section_title(ui, &format!("{} account", site.label()));
                let account = &mut self.booru.accounts[site as usize];
                if account.signed_in {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("Signed in to {}", site.label())).color(MINT),
                        );
                        if ui.button("Sign out").clicked() {
                            account.signed_in = false;
                            account.login = ApiLogin::default();
                            self.booru.next_query = None;
                            self.booru.status.clear();
                        }
                    });
                    return;
                }
                if site == Site::Gelbooru {
                    ui.toggle_value(
                        &mut account.show_login,
                        "Sign in to Gelbooru API (optional)",
                    );
                }
                if site == Site::Rule34 || account.show_login {
                    ui.horizontal_wrapped(|ui| {
                        let id = ui.label("User ID");
                        let mut field = TextEdit::singleline(&mut account.login.user_id)
                            .id(Id::new(("booru_user", site as usize)))
                            .desired_width(100.)
                            .char_limit(25)
                            .show(ui);
                        field.response.clone().labelled_by(id.id);
                        field.state.clear_undoer();
                        if field.response.changed() {
                            self.booru.status.clear();
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        let key = ui.label("API key");
                        let mut field = TextEdit::singleline(&mut account.login.api_key)
                            .id(Id::new(("booru_key", site as usize)))
                            .password(true)
                            .desired_width(210.)
                            .char_limit(512)
                            .show(ui);
                        field.response.clone().labelled_by(key.id);
                        field.state.clear_undoer();
                        if field.response.changed() {
                            self.booru.status =
                                account.login.parse_paste().unwrap_or_default().to_owned();
                        }
                    });
                    secondary(
                        ui,
                        "Paste the full API Access Credentials line into API key, or enter both fields separately. Credentials are cleared when you sign out or quit.",
                    );
                    let complete = account.login.complete();
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(complete, Button::new("Sign in")).clicked() {
                            self.booru.run(ui.ctx(), true);
                        }
                        if site == Site::Gelbooru {
                            if ui.button("Open Gelbooru Account Options").clicked() {
                                self.booru.open_private(ui.ctx(), options_url);
                            }
                        } else {
                            ui.hyperlink_to("Open Rule34.xxx Account Options", options_url);
                        }
                    });
                }
            });
        }
        card(ui, |ui| {
            section_title(ui, "Import media");
            ui.collapsing("Private browser and folder import", |ui| {
                self.booru.download_controls(ui)
            });
            ui.collapsing("Add direct links", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add(TextEdit::singleline(&mut self.booru.links).id(Id::new("direct_links"))
                        .hint_text("Paste direct file links").desired_width(300.).char_limit(32_000));
                    if ui.add_enabled(!self.booru.links.trim().is_empty(), Button::new("Add links")).clicked() {
                        self.booru.add_links();
                    }
                });
                secondary(ui, "Separate original image or video links with spaces. Direct links skip search filters.");
            });
        });
    }

    fn spotify_setup(&mut self, ui: &mut Ui) {
        let saved_key = spotify::has_saved_key();
        let installed = spotify::default_executable();
        let executable = self
            .settings
            .soloist_executable
            .as_ref()
            .filter(|path| path.is_file())
            .cloned()
            .or_else(|| installed.clone());
        section_title(ui, "Spotify account");
        if saved_key {
            secondary(ui, "Start with your saved key or paste a replacement.");
        } else {
            secondary(
                ui,
                "Generate a Soloist API key with your Spotify Premium account, then paste it here.",
            );
        }
        ui.hyperlink_to("Get a Spotify Soloist API key", spotify::KEY_PAGE);
        ui.add_space(8.);
        let label = ui.label("Soloist API key");
        let key_field = ui
            .add(
                TextEdit::singleline(&mut self.spotify_key)
                    .password(true)
                    .char_limit(4096)
                    .desired_width(320.),
            )
            .labelled_by(label.id);
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            let can_start =
                executable.is_some() && (!self.spotify_key.trim().is_empty() || saved_key);
            if ui
                .add_enabled_ui(can_start, |ui| action(ui, "Start Spotify Soloist"))
                .inner
                .clicked()
                && let Some(executable) = executable.clone()
            {
                self.notice.clear();
                if let Some(mut state) = TextEdit::load_state(ui.ctx(), key_field.id) {
                    state.clear_undoer();
                    state.store(ui.ctx(), key_field.id);
                }
                match spotify::start(
                    ui.ctx().clone(),
                    spotify::Launch::Playback {
                        executable,
                        key: std::mem::take(&mut self.spotify_key),
                    },
                ) {
                    Ok(client) => self.spotify = Some(client),
                    Err(message) => self.notice = message,
                }
            }
        });
        ui.separator();
        section_title(ui, "Soloist installation");
        ui.horizontal_wrapped(|ui| {
            let install_label = if installed.is_some() {
                "Update Spotify Soloist"
            } else {
                "Install Spotify Soloist"
            };
            if self.spotify.is_none() && ui.button(install_label).clicked() {
                self.notice.clear();
                match spotify::start(ui.ctx().clone(), spotify::Launch::Install) {
                    Ok(client) => {
                        self.spotify = Some(client);
                        self.spotify_installing = true;
                    }
                    Err(message) => self.notice = message,
                }
            }
            if ui.button("Choose Soloist executable…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_title("Choose the Spotify Soloist executable")
                    .pick_file()
            {
                self.settings.soloist_executable = Some(path);
                self.save_at = Some(Instant::now());
            }
        });
        if executable.is_none() {
            secondary(
                ui,
                "Install Soloist to let BooruController download it directly from Spotify.",
            );
        }
        ui.hyperlink_to(
            "Spotify Soloist downloads and updates",
            spotify::DOWNLOAD_PAGE,
        );
    }

    fn player(&mut self, ui: &mut Ui) {
        self.heading(ui, "Spotify");
        let Some(client) = &self.spotify else {
            card(ui, |ui| self.spotify_setup(ui));
            return;
        };
        card(ui, |ui| {
            section_title(ui, "Connection");
            ui.horizontal_wrapped(|ui| {
                if self.spotify_paired {
                    ui.label(RichText::new("Spotify connected through Soloist").color(MINT));
                } else if self.spotify_ready {
                    secondary(ui, "Ready to pair");
                } else {
                    ui.spinner();
                    secondary(
                        ui,
                        if self.spotify_installing {
                            "Downloading Spotify Soloist…"
                        } else {
                            "Starting Spotify Soloist…"
                        },
                    );
                }
                let stop = if self.spotify_installing {
                    "Cancel"
                } else {
                    "Stop Soloist"
                };
                if ui.button(stop).clicked() {
                    client.send(spotify::Request::Quit);
                }
            });
            if self.spotify_ready && !self.spotify_paired {
                secondary(
                    ui,
                    &format!(
                        "In Spotify on the same network, choose {} in the device picker.",
                        spotify::DEVICE_NAME
                    ),
                );
            }
        });
        if !self.spotify_paired {
            return;
        }
        card(ui, |ui| {
            section_title(ui, "Now playing");
            if let Some(track) = &self.spotify_track {
                ui.label(RichText::new(&track.name).heading().size(22.));
                if !track.creator.is_empty() {
                    secondary(ui, &track.creator);
                }
                if track.duration_ms > 0 {
                    ui.horizontal(|ui| {
                        let seek_id = ui.id().with(("spotify-seek", &track.uri));
                        let held = ui.data(|data| data.get_temp::<u32>(seek_id));
                        let mut position = held
                            .unwrap_or(self.spotify_position_ms)
                            .min(track.duration_ms);
                        ui.spacing_mut().slider_width = 220.;
                        let bar = ui
                            .add(
                                Slider::new(&mut position, 0..=track.duration_ms).show_value(false),
                            )
                            .on_hover_text("Spotify playback position");
                        let clock = |ms| {
                            let seconds = ms / 1000;
                            format!("{}:{:02}", seconds / 60, seconds % 60)
                        };
                        secondary(
                            ui,
                            &format!("{} / {}", clock(position), clock(track.duration_ms)),
                        );
                        if bar.dragged() {
                            ui.data_mut(|data| data.insert_temp(seek_id, position));
                        } else if bar.drag_stopped() || bar.changed() || held.is_some() {
                            ui.data_mut(|data| data.remove::<u32>(seek_id));
                            if let Some(client) = &self.spotify {
                                client.send(spotify::Request::Seek(position));
                            }
                        }
                    });
                }
            } else {
                secondary(
                    ui,
                    &format!(
                        "Start a song in Spotify, then choose {} under Connect.",
                        spotify::DEVICE_NAME
                    ),
                );
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.;
                // Transport: previous / play-pause / next, animated like nav.
                let playing = self.spotify_playing;
                let has_track = self.spotify_track.is_some();
                let amount = if ui.style().animation_time == 0. {
                    if playing { 1. } else { 0. }
                } else {
                    ui.ctx().animate_bool(Id::new("spotify-play"), playing)
                };
                let fill = Color32::from_rgb(
                    (CARD.r() as f32 + (ORANGE.r() - CARD.r()) as f32 * amount) as u8,
                    (CARD.g() as f32 + (ORANGE.g() - CARD.g()) as f32 * amount) as u8,
                    (CARD.b() as f32 + (ORANGE.b() - CARD.b()) as f32 * amount) as u8,
                );
                let label = if playing { "Pause" } else { "Play" };
                let button = Button::new(RichText::new(label).strong().color(if amount > 0.45 {
                    BG
                } else {
                    INK
                }))
                .min_size(vec2(96., 34.))
                .corner_radius(18)
                .stroke(Stroke::NONE);
                if ui
                    .add_enabled(
                        has_track,
                        if amount > 0. {
                            button.fill(fill)
                        } else {
                            button.frame(false)
                        },
                    )
                    .clicked()
                {
                    client.send(spotify::Request::SetPlaying(!playing));
                }
                let pill = |ui: &mut Ui, text: &str, request: spotify::Request| {
                    let button = Button::new(RichText::new(text).color(INK))
                        .min_size(vec2(84., 34.))
                        .corner_radius(18)
                        .stroke(Stroke::new(1_f32, BORDER))
                        .fill(Color32::from_rgb(43, 51, 65));
                    if ui.add_enabled(has_track, button).clicked() {
                        client.send(request);
                    }
                };
                pill(ui, "Previous", spotify::Request::Previous);
                pill(ui, "Next", spotify::Request::Next);
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let label = ui.label("Volume");
                let mut volume = self.spotify_volume;
                if ui
                    .add(Slider::new(&mut volume, 0..=100).suffix("%"))
                    .labelled_by(label.id)
                    .changed()
                {
                    self.spotify_volume = volume;
                    client.send(spotify::Request::SetVolume(volume));
                }
            });
        });
    }

    fn intiface(&mut self, ui: &mut Ui) {
        self.heading(ui, "Devices");
        card(ui, |ui| {
            section_title(ui, "Connection");
            let can_change = self.client.is_none() && self.reconnect_at.is_none();
            ui.add_enabled_ui(can_change, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let mode = &mut self.settings.connection_mode;
                    let previous = *mode;
                    ui.selectable_value(mode, ConnectionMode::IntifaceCentral, "Intiface Central");
                    ui.selectable_value(mode, ConnectionMode::DirectBluetooth, "Direct Bluetooth");
                    if *mode != previous {
                        self.status = "Disconnected".into();
                        self.save_at = Some(Instant::now());
                    }
                });
            });
            let direct = self.settings.connection_mode == ConnectionMode::DirectBluetooth;
            ui.label(RichText::new(&self.status).color(if self.client.is_some() {
                MINT
            } else {
                MUTED
            }));
            ui.horizontal_wrapped(|ui| {
                if !direct {
                    let address = ui.label("Server address");
                    ui.add_enabled(
                        can_change,
                        TextEdit::singleline(&mut self.settings.server).desired_width(325.),
                    )
                    .labelled_by(address.id);
                }
                if self.client.is_some() {
                    if ui.button("Disconnect").clicked() {
                        self.stop_output();
                        self.keep_alive = false;
                        self.client = None;
                        self.devices.clear();
                        self.scanning = false;
                        self.status = "Disconnected".into();
                    }
                } else if self.reconnect_at.is_some() {
                    if ui.button("Stop reconnecting").clicked() {
                        self.stop_output();
                        self.keep_alive = false;
                        self.reconnect_at = None;
                        self.status = "Disconnected".into();
                    }
                } else if action(ui, "Connect").clicked() {
                    self.client = Some(Client::connect(
                        self.settings.connection_mode,
                        self.settings.server.clone(),
                    ));
                    self.status = "Connecting…".into();
                }
            });
            secondary(
                ui,
                if direct {
                    "Turn on Bluetooth and allow access if macOS asks. Disconnect your device from other apps before scanning."
                } else {
                    "Start Intiface Central’s server. Use the default address if it’s running on this Mac."
                },
            );
            if let Some(client) = &self.client
                && self.status != "Connecting…"
            {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!self.scanning, Button::new("Scan for devices"))
                        .clicked()
                    {
                        client.scan();
                    }
                    if ui.button("Refresh").clicked() {
                        client.refresh();
                    }
                });
            }
        });
        if self.devices.is_empty() {
            secondary(ui, "Connect and scan to see your device controls.");
            return;
        }
        card(ui, |ui| {
            section_title(ui, "Session output");
            if ui
                .checkbox(&mut self.settings.preview_changes, "Preview changes")
                .changed()
            {
                self.limit_test = None;
                self.save_at = Some(Instant::now());
            }
            secondary(
                ui,
                "A brief test plays after you adjust a limit on an enabled device.",
            );
            ui.checkbox(
                &mut self.settings.options.full_end,
                "Use configured limits for the whole final interval",
            );
        });
        section_title(ui, "Device limits");
        for d in self.devices.clone() {
            let shared = self
                .devices
                .iter()
                .filter(|other| other.key == d.key)
                .count()
                > 1;
            let profile = self.settings.profiles.get_mut(&d.key).unwrap();
            let before = *profile;
            let mut requested = None;
            let mut cancel = false;
            let auto = self.settings.preview_changes;
            ui.push_id(d.index, |ui| {
                card(ui, |ui| {
                    ui.multiply_opacity(appearance(ui, Id::new(("device", d.index)), &d.key));
                    ui.horizontal_wrapped(|ui| {
                        section_title(ui, &d.name);
                        secondary(ui, &format!("#{}", d.index));
                        if d.kinds().next().is_some() {
                            let (text, fg, bg) = if profile.enabled {
                                ("Enabled", MINT, Color32::from_rgb(26, 67, 61))
                            } else {
                                ("Disabled", MUTED, BORDER)
                            };
                            let toggle = Button::new(RichText::new(text).color(fg)).fill(bg);
                            if ui.add(toggle).on_hover_text("Toggle device output").clicked() {
                                profile.enabled = !profile.enabled;
                            }
                        }
                        if let Some(test) = self.limit_test.as_ref().filter(|t| Arc::ptr_eq(&t.device, &d)) {
                            ui.colored_label(ORANGE, format!("Testing {}", test.kind.name()));
                            cancel = ui.button("Stop test").clicked();
                        }
                    });
                    if shared {
                        secondary(ui, "Devices with the same reported name and controls share settings.");
                    }
                    if d.kinds().next().is_none() {
                        secondary(ui, "This device reports no supported output controls.");
                        return;
                    }
                    let reported: Vec<_> = d.kinds().map(Kind::name).collect();
                    let category = d.category();
                    ui.label(RichText::new(category.label()).color(ORANGE));
                    secondary(ui, &format!("{}. Linear and Position follow the stroke position. Other motors follow stroke speed.", reported.join(", ")));
                    if category == device::Category::Estim {
                        ui.colored_label(ORANGE, "E-stim starts disabled at 10%. Enable it only once the electrodes are placed, and raise limits slowly.");
                    }
                    ui.add_enabled_ui(profile.enabled, |ui| {
                        let limits = &mut profile.limits;
                        let high = limits.high;
                        ui.horizontal_wrapped(|ui| {
                            ui.add_sized([110., 22.], Label::new("Min intensity"));
                            ui.add(Slider::new(&mut limits.low, 0..=high).suffix("%"))
                                .on_hover_text("While a session drives this device, it never runs below this. Raise it if a stroker stalls at low speed.");
                        });
                        let low = limits.low;
                        ui.horizontal_wrapped(|ui| {
                            ui.add_sized([110., 22.], Label::new("Max intensity"));
                            ui.add(Slider::new(&mut limits.high, low..=100).suffix("%"));
                        });
                        for kind in d.kinds() {
                            let label = if kind == Kind::Linear { "Linear travel" } else { kind.name() };
                            let value = limits.value(kind);
                            let can_test = *value > 0;
                            let slider = Slider::new(value, 0..=100).suffix("%");
                            if let Some(test) = limit_row(ui, label, slider, can_test, auto) {
                                requested = Some((kind, false, test));
                            }
                            if kind == Kind::Linear {
                                let min = Slider::new(&mut limits.min, 0.5..=limits.max).suffix(" BPS");
                                if let Some(test) = limit_row(ui, "Min speed", min, can_test, auto) {
                                    requested = Some((kind, true, test));
                                }
                                let max = Slider::new(&mut limits.max, limits.min..=6.).suffix(" BPS");
                                if let Some(test) = limit_row(ui, "Max speed", max, can_test, auto) {
                                    requested = Some((kind, false, test));
                                }
                                if limits.length == 0 {
                                    secondary(ui, "Increase travel above zero to test linear motion.");
                                }
                            }
                        }
                        if d.kinds().all(|k| *limits.value(k) == 0) {
                            secondary(ui, "All limits are zero. Raise a limit to allow motion.");
                        }
                    });
                });
            });
            if *profile != before {
                self.save_at = Some(
                    Instant::now()
                        + if profile.enabled != before.enabled {
                            Duration::ZERO
                        } else {
                            Duration::from_millis(300)
                        },
                );
                self.limit_test = None;
            }
            if cancel {
                self.limit_test = None;
            }
            if let Some((kind, minimum, manual)) = requested
                && profile.enabled
            {
                self.limit_test = LimitTest::new(d, profile.limits, kind, minimum, manual);
            }
        }
        secondary(
            ui,
            "Enabled devices join the next session. Each device’s switch and limits are saved on this Mac.",
        );
    }

    fn clip_controls(&mut self, ui: &mut Ui) {
        if let Some(movie) = &self.preview.movie {
            if ui
                .button(if self.preview.paused {
                    "Play clip"
                } else {
                    "Pause clip"
                })
                .clicked()
            {
                self.preview.paused = !self.preview.paused;
            }
            if movie.has_sound {
                ui.add(
                    Slider::new(&mut self.settings.volume, 0.0..=1.0)
                        .text("Volume")
                        .custom_formatter(|v, _| format!("{:.0}%", v * 100.)),
                );
            }
            if movie.audio_error {
                secondary(ui, "Audio unavailable");
            }
            if let Some(total) = movie.duration() {
                // Holds the dragged time so playback does not pull the handle back; seeks on release.
                let id = Id::new("scrub");
                let held = ui.data(|d| d.get_temp::<f32>(id));
                let mut at = held.unwrap_or(movie.position().min(total) as f32 / 1000.);
                ui.spacing_mut().slider_width = 220.;
                let bar =
                    ui.add(Slider::new(&mut at, 0.0..=total as f32 / 1000.).show_value(false));
                let clock = |s: f32| format!("{}:{:02}", s as u64 / 60, s as u64 % 60);
                ui.label(format!("{} / {}", clock(at), clock(total as f32 / 1000.)));
                if bar.dragged() {
                    ui.data_mut(|d| d.insert_temp(id, at));
                } else if bar.drag_stopped() || bar.changed() || held.is_some() {
                    ui.data_mut(|d| d.remove::<f32>(id));
                    if let Some(movie) = &mut self.preview.movie {
                        movie.seek((at * 1000.) as u64);
                    }
                }
            }
        }
    }
    fn photo(&mut self, ui: &mut Ui, height: f32) {
        if self.game.is_none() || self.preview.movie.is_some() {
            ui.horizontal_wrapped(|ui| {
                if self.game.is_none()
                    && ui
                        .button("Full screen")
                        .on_hover_text("F or double-click")
                        .clicked()
                {
                    self.full_view(ui.ctx(), true);
                }
                self.clip_controls(ui);
            });
        }
        self.stage(ui, height, false);
    }
    fn windowed(&mut self, ctx: &Context) {
        let wide = ctx.screen_rect().width() >= 810.;
        TopBottomPanel::top("header")
            .frame(
                Frame::new()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(26, 14)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    self.brand(ui);
                    if self.game.is_none() && self.preparation.is_none() && wide {
                        ui.add_space(10.);
                        nav(ui, &mut self.page);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let n = self.enabled_devices().count();
                        let (status, tint) = if n > 0 {
                            (format!("{n} enabled"), MINT)
                        } else if self.client.is_some() {
                            ("Output off".into(), ORANGE)
                        } else {
                            ("Local session".into(), MUTED)
                        };
                        Frame::new()
                            .fill(CARD)
                            .corner_radius(20)
                            .inner_margin(Margin::symmetric(12, 7))
                            .show(ui, |ui| {
                                ui.label(RichText::new(status).size(13.).color(tint));
                                let (r, _) = ui.allocate_exact_size(vec2(8., 8.), Sense::hover());
                                ui.painter().circle_filled(r.center(), 3.5, tint);
                            });
                    });
                });
                if self.game.is_none() && self.preparation.is_none() && !wide {
                    nav(ui, &mut self.page);
                }
            });
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(26, 12)),
            )
            .show(ctx, |ui| {
                if let Some(preparation) = &self.preparation {
                    let (ready, total) = (preparation.completed(), preparation.total);
                    self.heading(ui, "Preparing session media");
                    ui.add(ProgressBar::new(ready as f32 / total.max(1) as f32)
                        .text(format!("{ready} of {total} ready")));
                    if ui.button("Cancel").clicked() {
                        self.preparation = None;
                    }
                    return;
                }
                if self.game.is_none() && self.page == Page::Booru {
                    self.booru(ui);
                    return;
                }
                ScrollArea::vertical()
                    .id_salt(("screen", self.page, self.game.is_some()))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.game.is_some() {
                            self.play(ui);
                        } else {
                            let alpha = appearance(ui, Id::new("main-surface"), self.page);
                            ui.multiply_opacity(alpha);
                            match self.page {
                                Page::Session => self.setup(ui),
                                Page::Pictures => self.pictures(ui),
                                Page::Booru => unreachable!("Booru has its own scroll area"),
                                Page::Player => self.player(ui),
                                Page::Intiface => self.intiface(ui),
                            }
                        }
                        if !self.notice.is_empty() {
                            secondary(ui, &self.notice);
                        }
                    });
            });
    }

    fn play(&mut self, ui: &mut Ui) {
        self.update_session_preview(ui.ctx());
        let game = self.game.as_ref().unwrap();
        let phase = game.phase;
        let paused = game.paused;
        let rate = if paused || (game.phase == Phase::Finish && game.opts.quiet_end) {
            0.
        } else {
            game.rate
        };
        let beat = rate > 0. && (game.phase_time * rate).fract() < 0.23;
        let rest = game.rest();
        let color = if rest { MINT } else { ORANGE };
        let background = game.opts.colors[usize::from(rest)];
        let label = player::phase_label(game);
        let message = game.message.clone();
        let image = game.image().map(str::to_owned);
        let elapsed = game.elapsed as u32;
        let (left, progress, _) = self.countdown();
        let left = left.ceil() as u32;
        let warning = game.warn;
        let clock = game.opts.timer;
        let pulse = game.opts.pulse;
        let done = game.done();
        let mut back = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Full screen")
                .on_hover_text("F or double-click")
                .clicked()
            {
                self.full_view(ui.ctx(), true);
            }
            if ui.button("End session").clicked() {
                back = true;
            }
            if !self.session_keys.is_empty() && ui.button("Stop devices").clicked() {
                self.stop_output();
            }
            if clock {
                secondary(
                    ui,
                    &format!("Elapsed  {:02}:{:02}", elapsed / 60, elapsed % 60),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!done, Button::new(if paused { "Resume" } else { "Pause" }))
                    .clicked()
                {
                    self.game.as_mut().unwrap().paused = !paused;
                }
            });
        });
        let [r, g, b] = background;
        let fill = if beat && pulse == Pulse::Background {
            Color32::from_rgb(
                r.saturating_add(26),
                g.saturating_add(15),
                b.saturating_add(8),
            )
        } else {
            Color32::from_rgb(r, g, b)
        };
        Frame::new()
            .fill(fill)
            .stroke(Stroke::new(1_f32, BORDER))
            .corner_radius(22.)
            .inner_margin(22.)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(label).size(30.).color(color).strong());
                    if pulse == Pulse::Circle && rate > 0. {
                        let (rect, _) = ui.allocate_exact_size(vec2(24., 24.), Sense::hover());
                        ui.painter().circle_filled(
                            rect.center(),
                            if beat { 9. } else { 5. },
                            color,
                        );
                    }
                    if warning {
                        secondary(ui, "Final interval may be next");
                    }
                });
                if !message.is_empty() {
                    ui.label(RichText::new(message).size(20.));
                }
                ui.add(ProgressBar::new(progress).fill(color).text(if done {
                    "Done".into()
                } else {
                    format!("{left} s")
                }));
                if phase == Phase::Slide && self.motion.mode != motion::Mode::Off {
                    let preview_only = self.enabled_devices().next().is_none();
                    let m = &self.motion;
                    ui.horizontal_wrapped(|ui| {
                        let level = m.level.unwrap_or_default();
                        let text = if paused || self.preview.paused {
                            "Paused".into()
                        } else if m.level.is_some() {
                            format!("{:.0}%", 100. * level)
                        } else {
                            "Idle".into()
                        };
                        ui.add(
                            ProgressBar::new(level)
                                .desired_width(105.)
                                .fill(MINT)
                                .text(text),
                        );
                        if preview_only {
                            secondary(ui, "Preview");
                        }
                        secondary(ui, &m.label);
                        if paused
                            && m.mode == motion::Mode::Random
                            && ui.button("Save pattern…").clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .set_file_name("Slideshow.funscript")
                                .add_filter("Pawscript", &["funscript"])
                                .save_file()
                        {
                            self.notice = m
                                .save_random(&path)
                                .map_or_else(|e| e, |_| "Saved Pawscript pattern.".into());
                        }
                    });
                }
                if image.is_some() {
                    self.photo(ui, (ui.available_height() - 95.).clamp(140., 500.));
                }
            });
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(image.is_some(), Button::new("Previous"))
                .clicked()
            {
                self.game.as_mut().unwrap().skip(true);
            }
            if ui
                .add_enabled(image.is_some(), Button::new("Next"))
                .clicked()
            {
                self.game.as_mut().unwrap().skip(false);
            }
            if let Some(path) = image {
                if !path.starts_with("https://") && ui.button("Bookmark").clicked() {
                    self.settings.photos.bookmarks.insert(path.clone());
                    self.notice = "Picture bookmarked.".into();
                }
                if ui.button("Hide").clicked() {
                    if !path.starts_with("https://") {
                        self.settings.photos.hidden.insert(path.clone());
                    }
                    self.game.as_mut().unwrap().block(&path);
                }
            }
        });
        secondary(
            ui,
            "Space  pause   ·   A / D  pictures   ·   M  tick   ·   Esc  end",
        );
        if back {
            self.end_session();
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        // Runs before any clip is drawn, so the music is paused before video audio plays.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.reset.open = true;
        }
        // The clip's sound fades out with its picture at the end of a slide.
        self.preview.volume = self.settings.volume * self.countdown().2;
        self.poll_spotify();
        self.update_music();
        self.preview.visible = false;
        self.poll_device(ctx);
        self.booru.receive();
        self.booru.poll_browser(ctx);
        self.preview.guest_options(self.booru.applied);
        self.poll_downloads();
        self.poll_preparation(ctx);
        if let Some(files) = self.import.as_ref().and_then(|job| job.try_recv().ok()) {
            self.notice = format!("Added {} pictures.", self.settings.photos.merge(files));
            self.import = None;
        }
        self.keys(ctx);
        if self.fullscreen {
            self.fullscreen_player(ctx);
        } else {
            self.windowed(ctx);
        }
        if !self.preview.visible {
            self.preview.update(ctx, None, false);
        }
        self.tick_settings(ctx, settings_path);
        self.update_game(ctx);
        if self.game.is_some() && let Some(error) = self.preview.error.clone() {
            self.end_session();
            self.full_view(ctx, false);
            self.notice = format!("Session ended because media became unavailable. {error}");
        }
        self.reset_dialog(ctx);
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.preparation = None;
        self.stop_output();
        if let Some(client) = &self.spotify {
            client.send(spotify::Request::Quit);
        }
        booru::clear_cache();
        if let Err(error) = self.save_settings(settings_path()) {
            eprintln!("Could not save settings: {error}");
        }
        self.client = None;
    }
}

// Holds an exclusive lock for the life of the process; the OS releases it on exit or crash.
fn already_running() -> bool {
    use std::os::fd::AsRawFd;
    let path = std::env::temp_dir().join("booru-controller.lock");
    let Ok(file) = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
    else {
        return false;
    };
    // SAFETY: flock only reads the descriptor, which stays open below.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return true;
    }
    std::mem::forget(file);
    false
}

fn main() -> eframe::Result<()> {
    if already_running() {
        rfd::MessageDialog::new()
            .set_title("BooruController")
            .set_description("You already have this app open! You horn dog.")
            .set_level(rfd::MessageLevel::Info)
            .set_buttons(rfd::MessageButtons::Ok)
            .show();
        return Ok(());
    }
    // After the lock, so a second copy never deletes the running copy's cache.
    booru::remove_stale_cache();
    eframe::run_native(
        "BooruController for macOS",
        eframe::NativeOptions {
            viewport: ViewportBuilder::default()
                .with_icon(
                    eframe::icon_data::from_png_bytes(include_bytes!("../packaging/window.png"))
                        .expect("embedded window icon"),
                )
                .with_inner_size([980., 780.])
                .with_min_inner_size([590., 475.]),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))),
    )
}

#[cfg(test)]
mod ui_tests {
    use super::*;

    fn start_test_session(app: &mut App) {
        let game = app.build_session().unwrap();
        app.begin_session(game, Preview::default());
    }

    fn connected(index: u64) -> Arc<Device> {
        Device::parse(&serde_json::json!({"DeviceName":"Test device","DeviceIndex":index,"DeviceMessages":{"ScalarCmd":[{"ActuatorType":"Vibrate"}]}})).unwrap()
    }

    fn booru_output(ctx: &Context, app: &mut App, events: Vec<eframe::egui::Event>) -> FullOutput {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 710.))),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| app.booru(ui));
        })
    }

    fn render_form(ctx: &Context, app: &mut App, events: Vec<eframe::egui::Event>) -> String {
        booru_output(ctx, app, events)
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn click_booru(ctx: &Context, app: &mut App, label: &str) {
        let output = booru_output(ctx, app, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() / 2.)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing Booru control {label}"));
        for pressed in [true, false] {
            booru_output(
                ctx,
                app,
                vec![
                    eframe::egui::Event::PointerMoved(pos),
                    eframe::egui::Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
    }

    fn deliver(app: &mut App, reply: BooruResult) {
        let (tx, rx) = std::sync::mpsc::channel();
        app.booru.job = Some(rx);
        tx.send(reply).unwrap();
        app.booru.receive();
    }

    #[test]
    fn settings_columns_stack_at_the_minimum_window_width() {
        for (page, first, second) in [
            (Page::Session, "Session mode", "Media"),
            (Page::Pictures, "Add media", "Session library"),
            (Page::Booru, "Search filters", "Gelbooru account"),
        ] {
            for width in [590., 960.] {
                let ctx = Context::default();
                let mut app = App::with_settings(Settings::default());
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1400.))),
                    ..Default::default()
                };
                let output = ctx.run(input, |ctx| {
                    CentralPanel::default().show(ctx, |ui| match page {
                        Page::Session => app.setup(ui),
                        Page::Pictures => app.pictures(ui),
                        Page::Booru => app.booru(ui),
                        _ => unreachable!(),
                    });
                });
                let origin = |label| {
                    output
                        .shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            Shape::Text(text) if text.galley.text() == label => Some(text.pos),
                            _ => None,
                        })
                        .unwrap()
                };
                let start = origin(first);
                let end = origin(second);
                if width < 820. {
                    assert!((start.x - end.x).abs() < 2. && end.y > start.y);
                } else {
                    assert!(end.x > start.x && (start.y - end.y).abs() < 2.);
                }
            }
        }
    }

    #[test]
    fn spotify_player_shows_track_progress_and_clears_when_disconnected() {
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        let (client, events) = SpotifyClient::test_client();
        app.spotify = Some(client);
        for event in [
            SpotifyEvent::Ready,
            SpotifyEvent::Paired(true),
            SpotifyEvent::Playback(spotify::Playback {
                track: Some(spotify::Track {
                    uri: "spotify:track:example".into(),
                    name: "Example song".into(),
                    creator: "Example artist".into(),
                    duration_ms: 185_000,
                }),
                position_ms: 42_000,
                playing: true,
                volume: Some(50),
            }),
        ] {
            events.send(event).unwrap();
        }
        app.poll_spotify();
        let output = ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| app.player(ui));
        });
        let text = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        for label in ["Example song", "Example artist", "0:42 / 3:05", "Pause"] {
            assert!(text.contains(label), "{text}");
        }
        events
            .send(SpotifyEvent::Ended(Some(
                "Spotify Soloist disconnected.".into(),
            )))
            .unwrap();
        app.poll_spotify();
        assert!(!app.spotify_paired && app.spotify_track.is_none() && !app.spotify_playing);
        assert!(app.notice.contains("Spotify Soloist disconnected"));
    }

    #[test]
    fn gelbooru_form_masks_paste_and_handles_rejection_and_success() {
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        app.booru.accounts[Site::Gelbooru as usize].show_login = true;
        let form = render_form(&ctx, &mut app, vec![]);
        for label in [
            "User ID",
            "API key",
            "Sign in",
            "Open Gelbooru Account Options",
        ] {
            assert!(form.contains(label), "{form}");
        }
        ctx.memory_mut(|m| m.request_focus(Id::new(("booru_key", Site::Gelbooru as usize))));
        let event = eframe::egui::Event::Paste("&api_key=DummySecret&user_id=123".into());
        assert!(!render_form(&ctx, &mut app, vec![event]).contains("DummySecret"));
        let text = render_form(&ctx, &mut app, vec![]);
        assert!(text.contains("123") && !text.contains("DummySecret"));
        assert_eq!(
            app.booru.accounts[Site::Gelbooru as usize].login.api_key,
            "DummySecret"
        );
        assert!(
            !serde_json::to_string(&app.settings)
                .unwrap()
                .contains("DummySecret")
        );
        deliver(
            &mut app,
            BooruResult::SignIn(Site::Gelbooru, Err(booru::CREDENTIAL_ERROR.into())),
        );
        assert!(
            !app.booru.accounts[Site::Gelbooru as usize].signed_in
                && app.booru.accounts[Site::Gelbooru as usize]
                    .login
                    .api_key
                    .is_empty()
        );
        assert!(render_form(&ctx, &mut app, vec![]).contains("Gelbooru denied access"));
        app.booru.accounts[Site::Gelbooru as usize].login.api_key = "DummySecret".into();
        deliver(&mut app, BooruResult::SignIn(Site::Gelbooru, Ok(())));
        assert!(render_form(&ctx, &mut app, vec![]).contains("Sign out"));
        let query = app.booru.search_query();
        deliver(
            &mut app,
            BooruResult::Search(query, Err(booru::CREDENTIAL_ERROR.into())),
        );
        assert!(
            !app.booru.accounts[Site::Gelbooru as usize].signed_in
                && app.booru.accounts[Site::Gelbooru as usize]
                    .login
                    .api_key
                    .is_empty()
        );
    }

    #[test]
    fn blank_guest_key_is_never_submitted() {
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        app.booru.accounts[Site::Gelbooru as usize].show_login = true;
        let text = render_form(&ctx, &mut app, vec![]);
        assert!(text.contains("Search page"));
        ctx.memory_mut(|m| m.request_focus(Id::new(("booru_key", Site::Gelbooru as usize))));
        let event = eframe::egui::Event::Paste("&api_key=&user_id=9455".into());
        render_form(&ctx, &mut app, vec![event]);
        let text = render_form(&ctx, &mut app, vec![]);
        assert!(text.contains("API key is blank"), "{text}");
        assert!(
            !app.booru.accounts[Site::Gelbooru as usize].login.complete()
                && app.booru.accounts[Site::Gelbooru as usize]
                    .login
                    .api_key
                    .is_empty()
                && app.booru.job.is_none()
        );
    }

    #[test]
    fn downloaded_gif_reaches_the_player_without_links() {
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        app.page = Page::Booru;
        let folder = tempfile::tempdir().unwrap();
        assert!(app.booru.start_watch(&ctx, folder.path().to_owned(), true));
        let temp = folder.path().join("gelbooru_42.gif.crdownload");
        let file = folder.path().join("gelbooru_42.gif");
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(fs::File::create(&temp).unwrap());
            for g in [44, 200] {
                let pixels = image::RgbaImage::from_pixel(20, 16, image::Rgba([80, g, 0, 255]));
                encoder
                    .encode_frame(image::Frame::from_parts(
                        pixels,
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(200, 1),
                    ))
                    .unwrap();
            }
        }
        fs::rename(temp, &file).unwrap();
        let deadline = Instant::now() + Duration::from_secs(9);
        while app.booru.results.is_empty() && Instant::now() < deadline {
            app.poll_downloads();
            std::thread::sleep(Duration::from_millis(40));
        }
        click_booru(&ctx, &mut app, "Preview");
        assert!(app.fullscreen);
        while app.preview.texture.is_none() && Instant::now() < deadline {
            let _ = ctx.run(Default::default(), |ctx| app.fullscreen_player(ctx));
            std::thread::sleep(Duration::from_millis(40));
        }
        assert_eq!(app.booru.results, [file.to_str().unwrap()]);
        assert_eq!(app.preview.texture.as_ref().unwrap().size(), [20, 16]);
        assert!(app.preview.movie.is_some());
        assert!(app.booru.links.is_empty() && app.booru.job.is_none());
        assert!(file.exists());
    }
    #[test]
    fn new_browser_download_waits_for_the_next_session() {
        let mut app = App::with_settings(Settings::default());
        app.booru.source = PictureSource::Booru;
        app.add_downloads(vec!["gelbooru_12.gif".into()]);
        start_test_session(&mut app);
        app.add_downloads(vec!["gelbooru_12.gif".into(), "gelbooru_13.webm".into()]);
        assert_eq!(
            app.game.as_ref().unwrap().deck,
            ["gelbooru_12.gif"]
        );
        assert_eq!(app.booru.results.len(), 2);
        assert!(app.settings.photos.images.is_empty());
    }

    #[test]
    #[ignore = "opens one public general-rated result through the viewer"]
    fn guest_viewer_live() {
        check_guest_result(true);
    }
    #[test]
    #[ignore = "opens a public general-rated still image"]
    fn guest_still_live() {
        check_guest_result(false);
    }
    fn check_guest_result(animated: bool) {
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        app.page = Page::Booru;
        let f = &mut app.booru.filters[Site::Gelbooru as usize];
        f.tags = if animated {
            "landscape rating:general"
        } else {
            "landscape -animated rating:general"
        }
        .into();
        f.animated = animated;
        app.booru.guest_limit = 2;
        app.booru.run(&ctx, false);
        let deadline = Instant::now() + Duration::from_secs(95);
        while app.preview.texture.is_none() && Instant::now() < deadline {
            app.booru.receive();
            app.preview.guest_options(app.booru.applied);
            if app.booru.job.is_none() {
                assert!(!app.booru.results.is_empty(), "{}", app.booru.status);
            }
            if !app.booru.results.is_empty() {
                let _ = ctx.run(Default::default(), |ctx| app.fullscreen_player(ctx));
            }
            assert!(app.preview.error.is_none(), "{:?}", app.preview.error);
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(app.preview.movie.is_some(), animated);
        assert!(app.preview.texture.is_some());
        assert!(
            app.booru.accounts[Site::Gelbooru as usize]
                .login
                .api_key
                .is_empty()
                && !app.booru.accounts[Site::Gelbooru as usize].signed_in
        );
        assert!(app.booru.watch.is_none() && app.booru.links.is_empty());
        app.booru.source = PictureSource::Booru;
        app.settings.options.mode = Mode::Slideshow;
        app.settings.options.shuffle = false;
        start_test_session(&mut app);
        assert_eq!(
            app.game.as_ref().unwrap().image(),
            Some(app.booru.results[0].as_str())
        );
        println!(
            "Guest preview size {:?}",
            app.preview.texture.as_ref().unwrap().size()
        );
    }
    #[test]
    fn display_all_keeps_gelbooru_search_filters_and_stays_off_e621() {
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        let ui = render_form(&ctx, &mut app, vec![]);
        assert!(ui.contains("Display all site content") && ui.contains("Search page"));
        assert!(!ui.contains("General-rated only"));
        let f = &mut app.booru.filters[Site::Gelbooru as usize];
        f.tags = "landscape -clouds".into();
        f.animated = true;
        app.booru.display_all = true;
        let options = app.booru.guest_options();
        assert!(options.display_all && options.animated);
        assert_eq!(app.booru.query(), "landscape -clouds animated");
        app.booru.site = Site::E621;
        let ui = render_form(&ctx, &mut app, vec![]);
        assert!(!ui.contains("Display all site content"));
        assert!(!ui.contains("Include all ratings"));
        let f = &mut app.booru.filters[Site::E621 as usize];
        f.tags = "landscape -clouds".into();
        f.animated = true;
        assert_eq!(app.booru.query(), "landscape -clouds animated");
        assert!(!ui.contains("General-rated only"));
    }

    #[test]
    fn all_modes_use_online_and_mixed_pictures() {
        let mut app = App::with_settings(Settings::default());
        let picture = "https://img3.gelbooru.com/images/sample.jpg";
        app.settings.photos.images.insert("local.jpg".into());
        let query = app.booru.search_query();
        deliver(
            &mut app,
            BooruResult::Search(
                query,
                Ok(booru::SearchPage {
                    posts: vec![booru::Post {
                        key: picture.into(),
                        thumbnail: None,
                    }],
                    has_more: false,
                }),
            ),
        );
        for mode in [Mode::Edge, Mode::Endurance, Mode::Slideshow] {
            app.settings.options.mode = mode;
            app.booru.source = PictureSource::Booru;
            start_test_session(&mut app);
            assert_eq!(app.game.as_ref().unwrap().image(), Some(picture));
            app.booru.source = PictureSource::Both;
            start_test_session(&mut app);
            let deck = &app.game.as_ref().unwrap().deck;
            assert!(deck.contains(&"local.jpg".into()) && deck.contains(&picture.into()));
            assert!(app.client.is_none() && app.session_keys.is_empty());
        }
    }

    #[test]
    fn slideshow_controls_and_still_playback() {
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        app.settings.options.mode = Mode::Slideshow;
        assert_eq!(app.motion.mode, motion::Mode::Off);
        app.motion.mode = motion::Mode::Pawscript;
        app.motion.match_local = true;
        let ui = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 710.))),
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| app.setup(ui));
            },
        );
        let text = ui
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        for label in [
            "Random",
            "Media sync",
            "Pawscript",
            "Choose scripts",
            "Device settings",
            "Start session",
        ] {
            assert!(text.contains(label), "{text}");
        }
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("still.png");
        image::RgbImage::new(100, 100).save(&photo).unwrap();
        fs::write(
            photo.with_extension("funscript"),
            r#"{"actions":[{"at":0,"pos":0},{"at":1000,"pos":100}]}"#,
        )
        .unwrap();
        let key = photo.to_str().unwrap();
        app.settings.photos.images.insert(key.to_owned());
        start_test_session(&mut app);
        app.update_game(&ctx);
        assert_eq!(app.game.as_ref().unwrap().phase_time, 0.);
        assert!(app.motion.level.is_none());
        let deadline = Instant::now() + Duration::from_secs(4);
        while app.motion.level.is_none() && Instant::now() < deadline {
            let _ = ctx.run(Default::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| app.play(ui));
            });
            app.update_game(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.motion.label, "still.funscript");
        app.game.as_mut().unwrap().phase_time = 0.5;
        app.update_game(&ctx);
        assert_eq!(app.motion.level, Some(0.5));
        assert!(app.drive_requests().is_empty());
        app.set_devices(vec![connected(3)]);
        app.session_keys.insert(app.devices[0].key.clone());
        assert!(matches!(
            app.drive_requests().as_slice(),
            [Drive(d, _, Signal::Sample(0.5))] if d.index==3
        ));
        app.game.as_mut().unwrap().paused = true;
        app.update_game(&ctx);
        assert!(app.drive_requests().is_empty());
        app.game.as_mut().unwrap().paused = false;
        // Past the script's end, on a new slide or while it loads, the last level holds.
        let held = |app: &App| {
            matches!(
                app.drive_requests().as_slice(),
                [Drive(_, _, Signal::Held(0.5))]
            )
        };
        app.game.as_mut().unwrap().phase_time = 1.01;
        app.update_game(&ctx);
        assert!(held(&app));
        app.game.as_mut().unwrap().skip(false);
        app.update_game(&ctx);
        assert!(held(&app));
        app.game.as_mut().unwrap().block(key);
        app.update_game(&ctx);
        assert!(held(&app));
        app.stop_output();
        assert!(app.drive_requests().is_empty());
        assert!(app.session_keys.is_empty());
    }
    #[test]
    fn video_slide_counts_down_its_clip() {
        let dir = tempfile::tempdir().unwrap();
        let path = media::tests::fixture(dir.path(), "mp4");
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        app.settings.options.mode = Mode::Slideshow;
        app.settings.photos.images.insert(path.clone());
        start_test_session(&mut app);
        let deadline = Instant::now() + Duration::from_secs(8);
        while app
            .preview
            .movie
            .as_ref()
            .and_then(|m| m.time_left())
            .is_none()
            && Instant::now() < deadline
        {
            let _ = ctx.run(Default::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| app.play(ui));
            });
            app.update_game(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        // A 1 s clip plays 10 times, however long the slide interval is.
        let (left, progress, fade) = app.countdown();
        assert!((5. ..=10.).contains(&left), "{left}");
        assert!(progress < 0.5 && fade == 1.);
        app.game.as_mut().unwrap().phase_time = 999.;
        app.update_game(&ctx);
        assert_eq!(app.game.as_ref().unwrap().slide_serial, 1);
    }
    #[test]
    fn searches_stack_without_duplicates() {
        let mut view = BooruView::default();
        assert_eq!(view.stack(vec!["a".into(), "b".into()]), 2);
        assert_eq!(view.stack(vec!["b".into(), "c".into()]), 1);
        assert_eq!(view.results, ["a", "b", "c"]);
        assert_eq!(view.index, 2);
    }

    #[test]
    fn booru_selection_saves_across_pages_and_stays_in_gallery() {
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        app.page = Page::Booru;
        app.booru.site = Site::Yandere;
        app.booru.filters[Site::Yandere as usize].tags = "landscape".into();
        let page = |keys: &[&str], has_more| booru::SearchPage {
            posts: keys
                .iter()
                .map(|key| booru::Post {
                    key: (*key).into(),
                    thumbnail: None,
                })
                .collect(),
            has_more,
        };
        let first = app.booru.search_query();
        deliver(
            &mut app,
            BooruResult::Search(first, Ok(page(&["1.mp4", "2.mp4"], true))),
        );
        click_booru(&ctx, &mut app, "Select");
        assert!(app.booru.selected.contains("1.mp4"));
        let second = app.booru.next_query.clone().unwrap();
        assert_eq!((second.page, second.tags.as_str()), (2, "landscape"));
        deliver(
            &mut app,
            BooruResult::Search(second, Ok(page(&["3.mp4"], false))),
        );
        app.booru.selected.insert("3.mp4".into());
        click_booru(&ctx, &mut app, "Save for session");
        assert!(app.page == Page::Booru);
        assert_eq!(app.session_pictures(), ["1.mp4", "3.mp4"]);
        click_booru(&ctx, &mut app, "Clear results");
        assert!(app.booru.results.is_empty());
        assert_eq!(app.session_pictures(), ["1.mp4", "3.mp4"]);
    }

    #[test]
    fn session_prepares_the_whole_deck_and_holds_the_frame_during_a_switch() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("00-first.png");
        image::RgbaImage::new(20, 16).save(&photo).unwrap();
        let clip = media::tests::fixture(dir.path(), "mp4");
        let mut app = App::with_settings(Settings::default());
        app.settings.options.mode = Mode::Slideshow;
        app.settings.options.shuffle = false;
        app.settings.photos.images.insert(photo.to_str().unwrap().into());
        app.settings.photos.images.insert(clip);
        app.start(&ctx);
        assert!(app.game.is_none());
        assert_eq!(app.preparation.as_ref().unwrap().total, 2);
        let deadline = Instant::now() + Duration::from_secs(12);
        while app.preparation.is_some() && Instant::now() < deadline {
            app.poll_preparation(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.game.is_some(), "{}", app.notice);
        let first = app.preview.texture.as_ref().unwrap().id();
        app.game.as_mut().unwrap().skip(false);
        app.update_session_preview(&ctx);
        assert!(app.waiting_for_media);
        assert_eq!(app.session_frame.as_ref().unwrap().id(), first);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.waiting_for_media && Instant::now() < deadline {
            app.update_session_preview(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.waiting_for_media && app.preview.movie.is_some());
        assert_ne!(app.preview.texture.as_ref().unwrap().id(), first);

        app.end_session();
        app.settings.photos.images.insert(dir.path().join("missing.png").to_str().unwrap().into());
        app.start(&ctx);
        let deadline = Instant::now() + Duration::from_secs(12);
        while app.preparation.is_some() && Instant::now() < deadline {
            app.poll_preparation(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.game.is_none());
        assert!(app.notice.contains("Could not prepare item 3 of 3"), "{}", app.notice);
    }
    #[test]
    fn edge_rest_keeps_the_toy_running() {
        let mut app = App::with_settings(Settings::default());
        app.settings.photos.images.insert("/a.png".into());
        start_test_session(&mut app);
        app.set_devices(vec![connected(4)]);
        app.session_keys.insert(app.devices[0].key.clone());
        app.update_game(&Context::default());
        let go = app.drive_requests();
        assert!(matches!(go.as_slice(), [Drive(_, _, Signal::Steady(v))] if *v > 0.));
        app.game.as_mut().unwrap().advance();
        assert!(app.game.as_ref().unwrap().rest());
        app.update_game(&Context::default());
        assert_eq!(app.drive_requests()[0].2, go[0].2);
    }
    #[test]
    fn slideshow_follows_presented_frames_across_loops() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("selected.funscript");
        fs::write(
            &script,
            r#"{"actions":[{"at":0,"pos":0},{"at":1000,"pos":100}]}"#,
        )
        .unwrap();
        for ext in ["mp4", "gif", "webm"] {
            let ctx = Context::default();
            let mut app = App::with_settings(Settings::default());
            app.settings.options.mode = Mode::Slideshow;
            app.motion.mode = motion::Mode::Pawscript;
            app.motion.scripts.push(script.clone());
            let path = media::tests::fixture(dir.path(), ext);
            app.settings.photos.images.insert(path.clone());
            app.set_devices(vec![connected(1)]);
            start_test_session(&mut app);
            let mut advanced = false;
            let mut looped = false;
            let deadline = Instant::now() + Duration::from_secs(8);
            while Instant::now() < deadline {
                let _ = ctx.run(Default::default(), |ctx| {
                    CentralPanel::default().show(ctx, |ui| app.play(ui));
                });
                app.update_game(&ctx);
                if let Some((ms, _)) = app.preview.timing(&path, 0.)
                    && let Some(Drive(_, _, Signal::Sample(v))) = app.drive_requests().pop()
                {
                    assert!((v - ms as f32 / 1000.).abs() < 0.001);
                    if ms > 500 {
                        advanced = true;
                    }
                    if advanced && ms == 0 {
                        looped = true;
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(8));
            }
            assert!(looped, "{ext} did not loop");
            let time = app.game.as_ref().unwrap().phase_time;
            app.preview.paused = true;
            app.update_game(&ctx);
            assert!(app.drive_requests().is_empty());
            assert_eq!(app.game.as_ref().unwrap().phase_time, time);
            app.preview.paused = false;
            app.game.as_mut().unwrap().skip(false);
            app.motion.mode = motion::Mode::Sync;
            app.update_game(&ctx);
            assert_eq!(app.motion.label, "Media sync");
            assert_eq!(app.motion.level, Some(0.));
            assert!(matches!(
                app.drive_requests().as_slice(),
                [Drive(_, _, Signal::Level(_))]
            ));
        }
    }
    fn device_screen(
        app: &mut App,
        ctx: &Context,
        events: Vec<eframe::egui::Event>,
    ) -> Vec<(String, Pos2)> {
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(980., 780.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| app.intiface(ui));
            },
        );
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some((t.galley.text().into(), t.pos + t.galley.size() / 2.)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn profile_toggle_limit_test_and_repairing() {
        use eframe::egui::Event::{PointerButton as Press, PointerMoved};
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.json");
        let mut app = App::with_settings(Settings::default());
        app.page = Page::Intiface;
        let dev = connected(2);
        app.set_devices(vec![dev.clone()]);
        assert_eq!(app.enabled_devices().count(), 1);
        assert!(app.drive_requests().is_empty());
        let click = |app: &mut App, label: &str| {
            let screen = device_screen(app, &ctx, vec![]);
            let pos = screen
                .iter()
                .find(|(t, _)| t == label)
                .unwrap_or_else(|| panic!("missing {label}: {screen:?}"))
                .1;
            for pressed in [true, false] {
                device_screen(
                    app,
                    &ctx,
                    vec![
                        PointerMoved(pos),
                        Press {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::default(),
                        },
                    ],
                );
            }
        };
        let screen = device_screen(&mut app, &ctx, vec![]);
        assert!(screen.iter().any(|(label, _)| label == "Vibrate"));
        assert!(!screen.iter().any(|(label, _)| matches!(
            label.as_str(),
            "Constrict" | "Oscillate" | "Rotate" | "Linear travel" | "Max speed"
        )));
        click(&mut app, "Test");
        assert!(
            matches!(app.drive_requests().as_slice(),[Drive(d,_,Signal::Preview(_))] if d.index==2)
        );
        click(&mut app, "Stop test");
        assert!(app.drive_requests().is_empty());
        app.settings
            .profiles
            .get_mut(&dev.key)
            .unwrap()
            .limits
            .vibration = 46;
        click(&mut app, "Enabled");
        app.tick_settings(&ctx, || Some(path.clone()));
        assert_eq!(app.enabled_devices().count(), 0);
        click(&mut app, "Test");
        assert!(app.drive_requests().is_empty());
        let settings = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut app = App::with_settings(settings);
        app.page = Page::Intiface;
        app.set_devices(vec![connected(97)]);
        assert_eq!(app.enabled_devices().count(), 0);
        assert_eq!(app.settings.profiles[&dev.key].limits.vibration, 46);
        click(&mut app, "Disabled");
        assert_eq!(app.enabled_devices().count(), 1);
        assert!(app.drive_requests().is_empty());
        start_test_session(&mut app);
        app.game.as_mut().unwrap().rate = 3.;
        assert!(
            matches!(app.drive_requests().as_slice(),[Drive(d,l,_)] if d.index==97 && l.vibration==46)
        );
        app.set_devices(vec![]);
        assert!(app.drive_requests().is_empty());
        app.set_devices(vec![connected(22)]);
        assert!(matches!(app.drive_requests().as_slice(),[Drive(d,_,_)] if d.index==22));
        app.stop_output();
        app.set_devices(vec![connected(99)]);
        assert!(app.drive_requests().is_empty());
        app.game = None;
        start_test_session(&mut app);
        app.game.as_mut().unwrap().rate = 2.;
        assert_eq!(app.drive_requests().len(), 1);
    }
    #[test]
    fn separate_named_devices_and_revoked_test() {
        let mut app = App::with_settings(Settings::default());
        let named = |alias: &str, id: u64| {
            Device::parse(&serde_json::json!({"DeviceIndex":id,"DeviceName":"Model","DeviceDisplayName":alias,"DeviceMessages":{"ScalarCmd":[{"ActuatorType":"Vibrate"}]}})).unwrap()
        };
        let a = named("A", 0);
        let b = named("B", 1);
        app.set_devices(vec![a.clone(), b.clone()]);
        app.settings.profiles.get_mut(&a.key).unwrap().enabled = false;
        app.limit_test = LimitTest::new(b, Limits::default(), Kind::Vibrate, false, true);
        app.set_devices(vec![named("A", 1), named("B", 0)]);
        assert!(app.drive_requests().is_empty());
        assert_eq!(
            app.enabled_devices().map(|d| d.index).collect::<Vec<_>>(),
            [0]
        );
    }
    #[test]
    fn fullscreen_edge_controls_and_escape() {
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        app.set_devices(vec![connected(42)]);
        start_test_session(&mut app);
        let frame = |app: &mut App, key: Option<Key>| {
            let events = key
                .into_iter()
                .map(|key| eframe::egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::default(),
                })
                .collect();
            ctx.run(
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1024., 768.))),
                    ..Default::default()
                },
                |ctx| {
                    app.keys(ctx);
                    if app.fullscreen {
                        app.fullscreen_player(ctx);
                    }
                },
            )
        };
        let output = frame(&mut app, Some(Key::F));
        assert!(app.fullscreen);
        assert!(
            output.viewport_output[&ViewportId::ROOT]
                .commands
                .iter()
                .any(|c| matches!(c, ViewportCommand::Fullscreen(true)))
        );
        for _ in 0..8 {
            frame(&mut app, None);
        }
        let output = frame(&mut app, None);
        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect();
        for label in [
            "Warm-up",
            "Pause",
            "Stop devices",
            "Exit full screen",
            "End session",
        ] {
            assert!(text.contains(&label), "{text:?}");
        }
        frame(&mut app, Some(Key::Escape));
        assert!(!app.fullscreen && app.game.as_ref().unwrap().paused);
        assert!(app.drive_requests().is_empty());
    }
    #[test]
    fn slider_click_previews_only_the_changed_limit_and_expires() {
        let ctx = Context::default();
        let mut app = App::with_settings(Settings::default());
        app.page = Page::Intiface;
        let dev=Device::parse(&serde_json::json!({"DeviceIndex":3,"DeviceName":"Demo","DeviceMessages":{"ScalarCmd":[{"ActuatorType":"Vibrate"},{"ActuatorType":"Oscillate"}]}})).unwrap();
        app.set_devices(vec![dev.clone()]);
        let screen = device_screen(&mut app, &ctx, vec![]);
        let label = screen
            .iter()
            .find(|(name, _)| name == "Oscillate")
            .unwrap()
            .1;
        let pos = label + vec2(137., 0.);
        for pressed in [true, false] {
            device_screen(
                &mut app,
                &ctx,
                vec![
                    eframe::egui::Event::PointerMoved(pos),
                    eframe::egui::Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::default(),
                    },
                ],
            );
        }
        let limit = app.settings.profiles[&dev.key].limits.oscillation;
        assert_ne!(limit, 30);
        let test = app.limit_test.as_ref().expect("automatic preview");
        assert_eq!(test.kind, Kind::Oscillate);
        assert!(!test.manual);
        let Drive(_, l, _) = test.drive(test.start).unwrap();
        assert_eq!(l.oscillation, limit);
        assert_eq!(l.vibration, 0);
        assert!(test.drive(test.start + test.duration).is_none());
        app.page = Page::Session;
        app.tick_settings(&ctx, || None);
        assert!(app.limit_test.is_none());
    }
}
