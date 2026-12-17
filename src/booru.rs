use reqwest::{
    StatusCode, Url,
    blocking::{Client, Response},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Duration,
};

const USER_AGENT: &str = concat!(
    "BooruController/",
    env!("CARGO_PKG_VERSION"),
    " (local desktop app)"
);
const IMAGE_LIMIT: usize = 24 * 1024 * 1024;
// Large enough for long compilation videos; still stops a runaway download from filling the disk.
const CLIP_LIMIT: usize = 8 * 1024 * 1024 * 1024;
const SEARCH_LIMIT: usize = 3 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Site {
    #[default]
    Gelbooru,
    E621,
}

impl Site {
    pub fn label(self) -> &'static str {
        match self {
            Self::Gelbooru => "Gelbooru",
            Self::E621 => "e621",
        }
    }
}

#[derive(Clone, Default)]
pub struct GelbooruLogin {
    pub user_id: String,
    pub api_key: String,
}

impl GelbooruLogin {
    // Gelbooru shows a ready-to-copy query fragment in Account Options.
    pub fn parse_paste(&mut self) -> Option<&'static str> {
        let input = self.api_key.trim().trim_start_matches(['?', '&']);
        if !input.starts_with("api_key=") && !input.starts_with("user_id=") {
            return None;
        }
        let mut parsed = GelbooruLogin::default();
        for field in input.split('&') {
            match field.split_once('=') {
                Some(("api_key", value)) => parsed.api_key = value.trim().into(),
                Some(("user_id", value)) => parsed.user_id = value.trim().into(),
                _ => {}
            }
        }
        *self = parsed;
        if self.api_key.is_empty() {
            self.user_id.clear();
            return Some(
                "The API key is blank. A guest ID cannot sign in. Use Search page without an account.",
            );
        }
        if !self.complete() {
            return Some("The credentials line needs a numeric user ID and an API key.");
        }
        None
    }

    pub fn complete(&self) -> bool {
        !self.user_id.trim().is_empty()
            && self.user_id.trim().bytes().all(|c| c.is_ascii_digit())
            && !self.api_key.trim().is_empty()
            && !self.api_key.contains("api_key=")
            && !self.api_key.contains("user_id=")
            && self.api_key.trim().bytes().all(|c| c.is_ascii_graphic())
    }
}

pub(crate) fn client() -> Result<&'static Client, String> {
    static SESSION: OnceLock<Result<Client, String>> = OnceLock::new();
    SESSION
        .get_or_init(|| {
            Client::builder()
                .user_agent(USER_AGENT)
                .https_only(true)
                .default_headers(reqwest::header::HeaderMap::from_iter([(
                    reqwest::header::HeaderName::from_static("sec-gpc"),
                    reqwest::header::HeaderValue::from_static("1"),
                )]))
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(12))
                .build()
                .map_err(|_| "Could not initialize HTTPS.".to_owned())
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn request_url(
    site: Site,
    tags: &str,
    limit: usize,
    gelbooru: &GelbooruLogin,
) -> Result<Url, String> {
    let url = match site {
        Site::Gelbooru => {
            if !gelbooru.complete()
                && (!gelbooru.user_id.is_empty() || !gelbooru.api_key.is_empty())
            {
                return Err(
                    "Enter the numeric user ID and API key from Gelbooru Account Options.".into(),
                );
            }
            let mut url = Url::parse("https://gelbooru.com/index.php").unwrap();
            url.query_pairs_mut().extend_pairs([
                ("page", "dapi"),
                ("s", "post"),
                ("q", "index"),
                ("json", "1"),
            ]);
            if gelbooru.complete() {
                url.query_pairs_mut()
                    .append_pair("user_id", gelbooru.user_id.trim())
                    .append_pair("api_key", gelbooru.api_key.trim());
            }
            url
        }
        Site::E621 => Url::parse("https://e621.net/posts.json").unwrap(),
    };
    let mut url = url;
    url.query_pairs_mut()
        .append_pair("tags", tags.trim())
        .append_pair("limit", &limit.clamp(1, 100).to_string());
    Ok(url)
}

pub(crate) fn read(response: Response, limit: usize) -> Result<Vec<u8>, String> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err("The response exceeds the file size limit.".into());
    }
    let mut bytes = Vec::new();
    response
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "The transfer was interrupted.".to_owned())?;
    if bytes.len() > limit {
        return Err("The response exceeds the file size limit.".into());
    }
    Ok(bytes)
}

pub const CREDENTIAL_ERROR: &str =
    "Gelbooru denied access. Check your API key and numeric user ID in Account Options.";

fn response_error(site: Site, status: StatusCode) -> String {
    match status.as_u16() {
        401 | 403 if site == Site::Gelbooru => CREDENTIAL_ERROR.into(),
        429 | 503 => format!(
            "{} is busy or rate-limiting requests. Try again in a moment.",
            site.label()
        ),
        _ => format!("{} returned HTTP {}.", site.label(), status.as_u16()),
    }
}

fn request_posts(
    site: Site,
    tags: &str,
    limit: usize,
    login: &GelbooruLogin,
    display_all: bool,
) -> Result<Value, String> {
    let url = request_url(site, tags, limit, login)?;
    let response =
        crate::guest::preference(client()?.get(url), site == Site::Gelbooru && display_all)
            .header("Accept", "application/json")
            .send()
            .map_err(|_| format!("Could not reach {}.", site.label()))?;
    if !response.status().is_success() {
        if site == Site::Gelbooru
            && !login.complete()
            && matches!(response.status().as_u16(), 401 | 403)
        {
            return Err("Gelbooru requires sign-in for the API. Use Search & auto-import for browser downloads.".into());
        }
        return Err(response_error(site, response.status()));
    }
    let bytes = read(response, SEARCH_LIMIT)?;
    let data: Value = serde_json::from_slice(&bytes)
        .map_err(|_| format!("{} returned an empty or unreadable response.", site.label()))?;
    if data["success"].as_bool() == Some(false) {
        return Err(format!(
            "{} rejected the request. Check your tags and account access.",
            site.label()
        ));
    }
    Ok(data)
}

fn records(site: Site, json: &Value) -> Result<&[Value], String> {
    if let Some(list) = json.as_array() {
        return Ok(list);
    }
    let key = if site == Site::Gelbooru {
        "post"
    } else {
        "posts"
    };
    if let Some(list) = json[key].as_array() {
        return Ok(list);
    }
    if site == Site::Gelbooru
        && (json["@attributes"]["count"].as_u64() == Some(0)
            || json["@attributes"]["count"].as_str() == Some("0"))
    {
        return Ok(&[]);
    }
    Err(format!(
        "{} returned an unexpected response format.",
        site.label()
    ))
}

pub fn sign_in(login: &GelbooruLogin) -> Result<(), String> {
    if !login.complete() {
        return Err(CREDENTIAL_ERROR.into());
    }
    let data = request_posts(Site::Gelbooru, "landscape", 1, login, false)?;
    records(Site::Gelbooru, &data).map(|_| ())
}

pub(crate) fn host_is(host: &str, root: &str) -> bool {
    host == root
        || host
            .strip_suffix(root)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn numbered_host(host: &str, prefix: &str) -> bool {
    host.strip_prefix(prefix).is_some_and(|number| {
        !number.is_empty() && number.len() <= 3 && number.bytes().all(|b| b.is_ascii_digit())
    })
}

fn site_host(site: Site, host: &str) -> bool {
    match site {
        Site::Gelbooru => {
            matches!(host, "gelbooru.com" | "www.gelbooru.com")
                || host.strip_suffix(".gelbooru.com").is_some_and(|label| {
                    numbered_host(label, "img") || numbered_host(label, "video-cdn")
                })
        }
        Site::E621 => {
            matches!(host, "e621.net" | "www.e621.net" | "static.e621.net")
                || host
                    .strip_suffix(".e621.net")
                    .is_some_and(|label| numbered_host(label, "static"))
        }
    }
}

pub(crate) fn allowed_host(host: &str) -> bool {
    site_host(Site::Gelbooru, host) || site_host(Site::E621, host)
}

pub(crate) fn media_url(value: &str, site: Site) -> Option<Url> {
    let url = if value.starts_with("//") {
        Url::parse(&format!("https:{value}"))
    } else {
        Url::parse(value)
    }
    .ok()?;
    let host = url.host_str()?;
    let extension = url.path().rsplit_once('.')?.1.to_ascii_lowercase();

    (url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && crate::library::EXTENSIONS.contains(&extension.as_str())
        && site_host(site, host))
    .then_some(url)
}

fn extract(site: Site, data: &Value, limit: usize) -> Result<Vec<String>, String> {
    let mut seen = BTreeSet::new();
    let list = records(site, data)?
        .iter()
        .filter_map(|row| {
            let get = |v: &Value| v.as_str().and_then(|s| media_url(s, site));
            let original = match site {
                Site::Gelbooru => get(&row["file_url"]),
                Site::E621 => get(&row["files"]["original"]["url"])
                    .or_else(|| get(&row["file"]["url"]))
                    .or_else(|| get(&row["files"]["video"]["original"]["url"])),
            };
            let video = &row["files"]["video"];
            let ext = original
                .as_ref()
                .and_then(|url| url.path().rsplit_once('.').map(|p| p.1))
                .or_else(|| row["files"]["meta"]["ext"].as_str())
                .or_else(|| row["file"]["ext"].as_str())
                .unwrap_or_default()
                .to_lowercase();
            let chosen = if ext == "gif" {
                original
            } else if matches!(ext.as_str(), "webm" | "mp4" | "m4v" | "mov") || video["has"] == true
            {
                get(&video["samples"]["720p"]["url"])
                    .or_else(|| get(&video["samples"]["480p"]["url"]))
                    .or_else(|| get(&video["variants"]["mp4"]["url"]))
                    .or(original)
            } else if site == Site::Gelbooru {
                get(&row["sample_url"]).or(original)
            } else {
                get(&row["files"]["sample"]["webp"])
                    .or_else(|| get(&row["sample"]["url"]))
                    .or(original)
            };
            chosen.map(Into::into)
        })
        .filter(|url: &String| seen.insert(url.clone()))
        .take(limit)
        .collect();
    Ok(list)
}

pub fn browser_search(tags: &str) -> String {
    let mut url = Url::parse("https://gelbooru.com/index.php?page=post&s=list").unwrap();
    url.query_pairs_mut().append_pair("tags", tags.trim());
    url.into()
}

pub fn e621_browser_search(tags: &str) -> String {
    let mut url = Url::parse("https://e621.net/posts").unwrap();
    url.query_pairs_mut().append_pair("tags", tags.trim());
    url.into()
}

pub fn direct_links(input: &str, site: Site) -> Result<Vec<String>, String> {
    let mut links = Vec::new();
    for item in input.split_whitespace() {
        let url = media_url(item,site).ok_or_else(|| format!("Paste direct HTTPS media links from {}. Open the original file and copy its address, not the post page.",site.label()))?;
        let link: String = url.into();
        if !links.contains(&link) {
            links.push(link);
        }
        if links.len() > 100 {
            return Err("Add up to 100 items at once.".into());
        }
    }
    Ok(links)
}

#[cfg(test)]
pub fn search(
    site: Site,
    tags: &str,
    limit: usize,
    login: &GelbooruLogin,
) -> Result<Vec<String>, String> {
    search_with_options(site, tags, limit, login, false)
}

pub fn search_with_options(
    site: Site,
    tags: &str,
    limit: usize,
    login: &GelbooruLogin,
    display_all: bool,
) -> Result<Vec<String>, String> {
    let data = request_posts(site, tags, limit, login, display_all)?;
    extract(site, &data, limit)
}

fn media_response(key: &str, post: Option<&str>) -> Result<Response, String> {
    let url = media_url(key, Site::E621)
        .or_else(|| media_url(key, Site::Gelbooru))
        .ok_or("Unsupported media address.")?;
    let mut request = client()?.get(url);
    // Use the actual parent document only for resources selected from that
    // page. Never include login URLs, browser cookies or search terms.
    if let Some(parent) = post.filter(|p| crate::guest::is_post(p))
        && media_url(key, Site::Gelbooru).is_some()
    {
        request = request.header(reqwest::header::REFERER, parent);
    }
    let response = request
        .timeout(Duration::from_secs(90))
        .send()
        .map_err(|_| "Could not reach the media server.".to_owned())?;
    if !response.status().is_success() {
        return Err(format!(
            "The media server returned HTTP {}.",
            response.status().as_u16()
        ));
    }
    Ok(response)
}

pub fn picture_bytes(key: &str, post: Option<&str>) -> Result<Vec<u8>, String> {
    read(media_response(key, post)?, IMAGE_LIMIT)
}

pub fn download_clip(
    key: &str,
    post: Option<&str>,
    out: &mut std::fs::File,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    let mut response = media_response(key, post)?;
    if response
        .content_length()
        .is_some_and(|n| n > CLIP_LIMIT as u64)
    {
        return Err("This clip exceeds 8 GiB.".into());
    }
    use std::io::Write;
    let mut buf = [0_u8; 65536];
    let mut count = 0;
    while !cancelled() {
        let n = response
            .read(&mut buf)
            .map_err(|_| "The media download was interrupted.")?;
        if n == 0 {
            return Ok(());
        }
        count += n;
        if count > CLIP_LIMIT {
            return Err("This clip exceeds 8 GiB.".into());
        }
        out.write_all(&buf[..n])
            .map_err(|_| "Temporary storage is full.")?;
    }
    Err("Playback closed.".into())
}

// Session media downloaded ahead of time. Files live in one private temporary
// folder until quit, or the next launch after a crash.
struct Cache {
    dir: Option<tempfile::TempDir>,
    files: BTreeMap<String, PathBuf>,
    posts: BTreeMap<String, String>,
    generation: u64,
}
static CACHE: Mutex<Cache> = Mutex::new(Cache {
    dir: None,
    files: BTreeMap::new(),
    posts: BTreeMap::new(),
    generation: 0,
});

pub fn cached(url: &str) -> Option<PathBuf> {
    CACHE.lock().unwrap().files.get(url).cloned()
}

pub fn resolved(post: &str) -> Option<String> {
    CACHE.lock().unwrap().posts.get(post).cloned()
}

/// Ends the running prefetch and keeps what it already downloaded.
pub fn stop_prefetch() {
    CACHE.lock().unwrap().generation += 1;
}

/// Removes cache folders left behind by a crash or force quit.
pub fn remove_stale_cache() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with("booru-cache-") {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub fn clear_cache() {
    let mut cache = CACHE.lock().unwrap();
    cache.generation += 1;
    cache.files.clear();
    cache.posts.clear();
    cache.dir = None;
}

/// Downloads every online item in order on a background thread, replacing any earlier prefetch.
pub fn prefetch(keys: Vec<String>, guest: crate::guest::Options) {
    let generation = {
        let mut cache = CACHE.lock().unwrap();
        cache.generation += 1;
        cache.generation
    };
    std::thread::spawn(move || {
        let mut total = 0;
        for key in keys.iter().filter(|k| k.starts_with("https://")) {
            if CACHE.lock().unwrap().generation != generation || total > PREFETCH_BUDGET {
                return;
            }
            // A failed item still loads on demand when shown.
            match fetch(key, guest, generation) {
                Ok(size) => total += size,
                Err(e) if e.contains("storage is full") => return,
                Err(_) => {}
            }
        }
    });
}

// Later items load on demand, so a long video list cannot fill the disk.
const PREFETCH_BUDGET: u64 = 20 * 1024 * 1024 * 1024;

/// Returns the bytes added to the cache.
fn fetch(key: &str, guest: crate::guest::Options, generation: u64) -> Result<u64, String> {
    let live = || CACHE.lock().unwrap().generation == generation;
    let post = crate::guest::is_post(key).then_some(key);
    let url = match post {
        Some(post) => match resolved(post) {
            Some(url) => url,
            None => {
                let url = crate::guest::resolve(post, guest)?;
                CACHE.lock().unwrap().posts.insert(post.into(), url.clone());
                url
            }
        },
        None => key.to_owned(),
    };
    if cached(&url).is_some() {
        return Ok(0);
    }
    let dir = {
        let mut cache = CACHE.lock().unwrap();
        if cache.dir.is_none() {
            cache.dir = Some(
                tempfile::Builder::new()
                    .prefix("booru-cache-")
                    .tempdir()
                    .map_err(|_| "Cannot allocate temporary media storage.")?,
            );
        }
        cache.dir.as_ref().unwrap().path().to_owned()
    };
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| "Cannot create a cache file.")?;
    download_clip(&url, post, file.as_file_mut(), || !live())?;
    let (file, path) = file.keep().map_err(|_| "Cannot keep the cache file.")?;
    let size = file.metadata().map_or(0, |m| m.len());
    let mut cache = CACHE.lock().unwrap();
    if cache.generation == generation {
        cache.files.insert(url, path);
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gelbooru_credentials_are_encoded_and_media_is_allowlisted() {
        let login = GelbooruLogin {
            user_id: "123".into(),
            api_key: "test+key&x".into(),
        };
        let url = request_url(Site::Gelbooru, "name rating:general", 5, &login).unwrap();
        assert_eq!(url.host_str(), Some("gelbooru.com"));
        assert!(
            url.query_pairs()
                .any(|(k, v)| k == "api_key" && v == "test+key&x")
        );
        assert!(
            !request_url(Site::Gelbooru, "", 5, &GelbooruLogin::default())
                .unwrap()
                .as_str()
                .contains("api_key")
        );
        assert_eq!(
            response_error(Site::Gelbooru, StatusCode::UNAUTHORIZED),
            CREDENTIAL_ERROR
        );
        let mut paste = GelbooruLogin {
            user_id: String::new(),
            api_key: "&api_key=sample&user_id=123".into(),
        };
        assert_eq!(paste.parse_paste(), None);
        assert_eq!(paste.user_id, "123");
        assert_eq!(paste.api_key, "sample");
        let values = json!({"post":[{"rating":"general","file_url":"https://img3.gelbooru.com/images/a.jpg"},
            {"rating":"general","file_url":"https://gelbooru.com.example/a.jpg"},
            {"rating":"explicit","file_url":"https://img3.gelbooru.com/images/b.jpg"},
            {"rating":"general","file_url":"https://img3.gelbooru.com/a.mp4"}]});
        assert_eq!(
            extract(Site::Gelbooru, &values, 5).unwrap(),
            [
                "https://img3.gelbooru.com/images/a.jpg",
                "https://img3.gelbooru.com/images/b.jpg",
                "https://img3.gelbooru.com/a.mp4"
            ]
        );
    }

    #[test]
    fn motion_uses_playable_files_and_guest_links_are_scoped() {
        let gif = "https://img3.gelbooru.com/images/demo.gif";
        let video = "https://video-cdn1.gelbooru.com/images/sample.webm";
        let posts = json!({"post":[{"file_url":gif,"sample_url":"https://img3.gelbooru.com/sample.jpg"},{"file_url":video}]});
        assert_eq!(extract(Site::Gelbooru, &posts, 5).unwrap(), [gif, video]);
        let hd = "https://static1.e621.net/data/sample/720p.mp4";
        let posts = json!([{"files":{"meta":{"ext":"webm"},"video":{"samples":{"720p":{"url":hd}}},"sample":{"webp":"https://static1.e621.net/preview.webp"}}}]);
        assert_eq!(extract(Site::E621, &posts, 4).unwrap(), [hd]);
        assert_eq!(
            direct_links(&format!("{gif} {video} {gif}"), Site::Gelbooru).unwrap(),
            [gif, video]
        );
        for bad in [
            "https://gelbooru.com.bad.example/x.mp4",
            "http://gelbooru.com/x.mp4",
            "https://gelbooru.com/x.mp4?api_key=foo",
            hd,
        ] {
            assert!(direct_links(bad, Site::Gelbooru).is_err());
        }
    }

    #[test]
    fn search_respects_only_explicit_rating_tags() {
        for tags in ["clouds -rain", "clouds rating:s", "clouds -rating:general"] {
            let browser = Url::parse(&browser_search(tags)).unwrap();
            for url in [
                browser,
                request_url(Site::E621, tags, 5, &GelbooruLogin::default()).unwrap(),
                request_url(Site::Gelbooru, tags, 5, &GelbooruLogin::default()).unwrap(),
            ] {
                assert!(
                    url.query_pairs()
                        .any(|(key, value)| key == "tags" && value == tags)
                );
            }
        }
    }
    #[test]
    fn e621_accepts_both_api_shapes() {
        let current = json!([{"rating":"s","files":{"meta":{"ext":"png"},"sample":{"webp":"https://static1.e621.net/data/a.webp"},"original":{"url":"https://static1.e621.net/data/a.png"}}}]);
        let legacy = json!({"posts":[{"rating":"s","file":{"ext":"png","url":"https://static1.e621.net/data/a.png"}}]});
        assert!(extract(Site::E621, &current, 4).unwrap()[0].ends_with(".webp"));
        assert!(extract(Site::E621, &legacy, 4).unwrap()[0].ends_with(".png"));
        assert!(
            !request_url(Site::E621, "", 8, &GelbooruLogin::default())
                .unwrap()
                .as_str()
                .contains("api_key")
        );
    }

    #[test]
    #[ignore = "uses the public e621 API and CDN"]
    fn live_e621_search_and_image() {
        let list = search(
            Site::E621,
            "landscape rating:s",
            3,
            &GelbooruLogin::default(),
        )
        .unwrap();
        assert!(!list.is_empty());
        let bytes = picture_bytes(&list[0], None).unwrap();
        assert!(image::load_from_memory(&bytes).is_ok());
    }
}
