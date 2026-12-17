use reqwest::{
    StatusCode, Url,
    blocking::{Client, RequestBuilder, Response},
    header::REFERER,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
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
    Rule34,
    Yandere,
}

impl Site {
    pub const ALL: [Self; 4] = [Self::Gelbooru, Self::E621, Self::Rule34, Self::Yandere];

    pub fn label(self) -> &'static str {
        match self {
            Self::Gelbooru => "Gelbooru",
            Self::E621 => "e621",
            Self::Rule34 => "Rule34.xxx",
            Self::Yandere => "Yande.re",
        }
    }

    pub fn account_options(self) -> Option<&'static str> {
        match self {
            Self::Gelbooru => Some("https://gelbooru.com/index.php?page=account&s=options"),
            Self::Rule34 => Some("https://rule34.xxx/index.php?page=account&s=options"),
            _ => None,
        }
    }
}

pub struct Post {
    pub key: String,
    pub thumbnail: Option<String>,
}

pub struct SearchPage {
    pub posts: Vec<Post>,
    pub has_more: bool,
}

#[derive(Clone, Default)]
pub struct ApiLogin {
    pub user_id: String,
    pub api_key: String,
}

impl ApiLogin {
    // Account Options shows a ready-to-copy query fragment.
    pub fn parse_paste(&mut self) -> Option<&'static str> {
        let input = self.api_key.trim().trim_start_matches(['?', '&']);
        if !input.starts_with("api_key=") && !input.starts_with("user_id=") {
            return None;
        }
        let mut parsed = ApiLogin::default();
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
            return Some("The API key is blank. Generate one in Account Options.");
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

fn request_url(site: Site, tags: &str, limit: usize, login: &ApiLogin) -> Result<Url, String> {
    let mut url = match site {
        Site::Gelbooru | Site::Rule34 => {
            if !login.complete()
                && (site == Site::Rule34 || !login.user_id.is_empty() || !login.api_key.is_empty())
            {
                return Err(format!(
                    "Enter the numeric user ID and API key from {} Account Options.",
                    site.label()
                ));
            }
            let endpoint = if site == Site::Rule34 {
                "https://api.rule34.xxx/index.php"
            } else {
                "https://gelbooru.com/index.php"
            };
            let mut url = Url::parse(endpoint).unwrap();
            url.query_pairs_mut().extend_pairs([
                ("page", "dapi"),
                ("s", "post"),
                ("q", "index"),
                ("json", "1"),
            ]);
            if login.complete() {
                url.query_pairs_mut()
                    .append_pair("user_id", login.user_id.trim())
                    .append_pair("api_key", login.api_key.trim());
            }
            url
        }
        Site::E621 => Url::parse("https://e621.net/posts.json").unwrap(),
        Site::Yandere => Url::parse("https://yande.re/post.json").unwrap(),
    };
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
pub const RULE34_CREDENTIAL_ERROR: &str =
    "Rule34.xxx denied access. Check your API key and numeric user ID in Account Options.";

fn response_error(site: Site, status: StatusCode) -> String {
    match status.as_u16() {
        401 | 403 if site == Site::Gelbooru => CREDENTIAL_ERROR.into(),
        401 | 403 if site == Site::Rule34 => RULE34_CREDENTIAL_ERROR.into(),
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
    page: usize,
    limit: usize,
    login: &ApiLogin,
    display_all: bool,
) -> Result<Value, String> {
    let mut url = request_url(site, tags, limit, login)?;
    if page > 1 {
        let (parameter, number) = match site {
            Site::Gelbooru | Site::Rule34 => ("pid", page - 1),
            Site::E621 | Site::Yandere => ("page", page),
        };
        url.query_pairs_mut()
            .append_pair(parameter, &number.to_string());
    }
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
    decode_posts(site, &read(response, SEARCH_LIMIT)?)
}

fn decode_posts(site: Site, bytes: &[u8]) -> Result<Value, String> {
    // Rule34 can return an authentication error with a successful HTTP status.
    let auth_error = |text: &str| {
        let text = text.trim().trim_start_matches('"').to_ascii_lowercase();
        text.starts_with("missing authentication") || text.starts_with("invalid authentication")
    };
    if site == Site::Rule34 && std::str::from_utf8(bytes).is_ok_and(auth_error) {
        return Err(RULE34_CREDENTIAL_ERROR.into());
    }
    let data: Value = serde_json::from_slice(bytes)
        .map_err(|_| format!("{} returned an empty or unreadable response.", site.label()))?;
    if data["success"].as_bool() == Some(false) {
        if site == Site::Rule34 && data["message"].as_str().is_some_and(auth_error) {
            return Err(RULE34_CREDENTIAL_ERROR.into());
        }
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

pub fn sign_in(site: Site, login: &ApiLogin) -> Result<(), String> {
    if !login.complete() {
        return Err(response_error(site, StatusCode::UNAUTHORIZED));
    }
    let data = request_posts(site, "landscape", 1, 1, login, false)?;
    records(site, &data).map(|_| ())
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
        Site::Rule34 => matches!(
            host,
            "rule34.xxx"
                | "www.rule34.xxx"
                | "api.rule34.xxx"
                | "api-cdn.rule34.xxx"
                | "api-cdn-mp4.rule34.xxx"
                | "wimg.rule34.xxx"
                | "us.rule34.xxx"
        ),
        Site::Yandere => matches!(
            host,
            "yande.re" | "www.yande.re" | "files.yande.re" | "yuno.yande.re"
        ),
    }
}

pub(crate) fn allowed_host(host: &str) -> bool {
    Site::ALL.iter().any(|&site| site_host(site, host))
}

pub(crate) fn plain_https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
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

    (plain_https(&url)
        && url.query().is_none()
        && url.fragment().is_none()
        && crate::library::EXTENSIONS.contains(&extension.as_str())
        && site_host(site, host))
    .then_some(url)
}

fn extract_page(site: Site, data: &Value, limit: usize) -> Result<SearchPage, String> {
    let records = records(site, data)?;
    let mut seen = BTreeSet::new();
    let posts = records
        .iter()
        .filter_map(|row| {
            let get = |v: &Value| {
                v.as_str().and_then(|s| {
                    if site == Site::Rule34
                        && (s.starts_with("api-cdn.rule34.xxx/")
                            || s.starts_with("api-cdn-mp4.rule34.xxx/"))
                    {
                        media_url(&format!("https://{s}"), site)
                    } else {
                        media_url(s, site)
                    }
                })
            };
            let original = match site {
                Site::Gelbooru | Site::Yandere | Site::Rule34 => get(&row["file_url"]),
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
            } else if site != Site::E621 {
                get(&row["sample_url"]).or(original)
            } else {
                get(&row["files"]["sample"]["webp"])
                    .or_else(|| get(&row["sample"]["url"]))
                    .or(original)
            };
            let thumbnail = match site {
                Site::E621 => get(&row["files"]["preview"]["webp"])
                    .or_else(|| get(&row["files"]["preview"]["url"]))
                    .or_else(|| get(&row["preview"]["url"])),
                _ => get(&row["preview_url"]),
            }
            .map(Into::into);
            chosen.map(|url| Post {
                key: url.into(),
                thumbnail,
            })
        })
        .filter(|post| seen.insert(post.key.clone()))
        .take(limit)
        .collect();
    Ok(SearchPage {
        posts,
        has_more: records.len() >= limit,
    })
}

#[cfg(test)]
fn extract(site: Site, data: &Value, limit: usize) -> Result<Vec<String>, String> {
    Ok(extract_page(site, data, limit)?
        .posts
        .into_iter()
        .map(|post| post.key)
        .collect())
}

pub fn browser_search(site: Site, tags: &str) -> String {
    let base = match site {
        Site::Gelbooru => "https://gelbooru.com/index.php?page=post&s=list",
        Site::Rule34 => "https://rule34.xxx/index.php?page=post&s=list",
        Site::E621 => "https://e621.net/posts",
        Site::Yandere => "https://yande.re/post",
    };
    let mut url = Url::parse(base).unwrap();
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
    login: &ApiLogin,
) -> Result<Vec<String>, String> {
    extract(
        site,
        &request_posts(site, tags, 1, limit, login, false)?,
        limit,
    )
}

pub fn search_with_options(
    site: Site,
    tags: &str,
    page: usize,
    limit: usize,
    login: &ApiLogin,
    display_all: bool,
) -> Result<SearchPage, String> {
    let data = request_posts(site, tags, page, limit, login, display_all)?;
    extract_page(site, &data, limit)
}

fn media_request(key: &str, post: Option<&str>) -> Result<RequestBuilder, String> {
    let url = Site::ALL
        .iter()
        .find_map(|&site| media_url(key, site))
        .ok_or("Unsupported media address.")?;
    let request = client()?.get(url);
    if media_url(key, Site::Gelbooru).is_none() {
        return Ok(request);
    }
    // Gelbooru refuses media without a referring page. Send the parent post or the
    // site root, never login URLs, browser cookies or search terms.
    let parent = post.filter(|p| crate::guest::is_post(p));
    Ok(request.header(REFERER, parent.unwrap_or("https://gelbooru.com/")))
}

fn media_response(key: &str, post: Option<&str>) -> Result<Response, String> {
    let response = media_request(key, post)?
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
}
static CACHE: Mutex<Cache> = Mutex::new(Cache {
    dir: None,
    files: BTreeMap::new(),
    posts: BTreeMap::new(),
});

pub fn cached(url: &str) -> Option<PathBuf> {
    CACHE.lock().unwrap().files.get(url).cloned()
}

pub fn resolved(post: &str) -> Option<String> {
    CACHE.lock().unwrap().posts.get(post).cloned()
}

/// Removes media and private browser folders left behind by a crash or force quit.
pub fn remove_stale_folders(temp: &Path) {
    let Ok(entries) = std::fs::read_dir(temp) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if ["booru-cache-", "booru-profile-", "booru-downloads-"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub fn clear_cache() {
    let mut cache = CACHE.lock().unwrap();
    cache.files.clear();
    cache.posts.clear();
    cache.dir = None;
}

/// Resolve guest posts and cache the complete file before session playback.
pub fn preload_file(
    key: &str,
    guest: crate::guest::Options,
    cancelled: impl Fn() -> bool,
) -> Result<(String, PathBuf), String> {
    if !key.starts_with("https://") {
        return Ok((key.to_owned(), key.into()));
    }
    let post = crate::guest::is_post(key).then_some(key);
    let url = match post {
        Some(post) => match resolved(post) {
            Some(url) => url,
            None => {
                let url = crate::guest::resolve(post, guest)?;
                let mut cache = CACHE.lock().unwrap();
                if cancelled() {
                    return Err("Preparation canceled.".into());
                }
                cache.posts.insert(post.into(), url.clone());
                url
            }
        },
        None => key.to_owned(),
    };
    if let Some(file) = cached(&url) {
        return Ok((url, file));
    }
    let dir = {
        let mut cache = CACHE.lock().unwrap();
        if cancelled() {
            return Err("Preparation canceled.".into());
        }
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
    download_clip(&url, post, file.as_file_mut(), &cancelled)?;
    let mut cache = CACHE.lock().unwrap();
    if cancelled() {
        return Err("Preparation canceled.".into());
    }
    let (file, path) = file.keep().map_err(|_| "Cannot keep the cache file.")?;
    drop(file);
    cache.files.insert(url.clone(), path.clone());
    Ok((url, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_sources_route_credentials_and_accept_only_site_media() {
        let login = ApiLogin {
            user_id: "42".into(),
            api_key: "example-key".into(),
        };
        let url = request_url(Site::Rule34, "animated", 24, &login).unwrap();
        assert_eq!(url.host_str(), Some("api.rule34.xxx"));
        assert_eq!(
            url.query_pairs().find(|(k, _)| k == "api_key").unwrap().1,
            "example-key"
        );
        assert!(request_url(Site::Rule34, "", 24, &ApiLogin::default()).is_err());
        assert_eq!(
            decode_posts(
                Site::Rule34,
                br#""Missing authentication. Go to api.rule34.xxx for more information.""#
            )
            .unwrap_err(),
            RULE34_CREDENTIAL_ERROR
        );
        let url = request_url(Site::Yandere, "landscape", 24, &login).unwrap();
        assert_eq!(
            (url.host_str(), url.path()),
            (Some("yande.re"), "/post.json")
        );
        assert!(
            !url.query_pairs()
                .any(|(k, _)| matches!(k.as_ref(), "api_key" | "user_id"))
        );

        let clip = "api-cdn-mp4.rule34.xxx/images/test.mp4";
        let posts = json!([{"file_url":clip}, {"file_url":"https://api-cdn.rule34.xxx.example.org/clip.mp4"}]);
        assert_eq!(
            extract(Site::Rule34, &posts, 10).unwrap(),
            [format!("https://{clip}")]
        );
        let sample = "https://files.yande.re/sample/test.jpg";
        let posts =
            json!([{"file_url":"https://files.yande.re/image/test.png", "sample_url":sample}]);
        assert_eq!(extract(Site::Yandere, &posts, 10).unwrap(), [sample]);
        assert!(direct_links(sample, Site::Yandere).is_ok());
        assert!(direct_links(sample, Site::Rule34).is_err());
    }

    #[test]
    fn gelbooru_credentials_are_encoded_and_media_is_allowlisted() {
        let login = ApiLogin {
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
            !request_url(Site::Gelbooru, "", 5, &ApiLogin::default())
                .unwrap()
                .as_str()
                .contains("api_key")
        );
        assert_eq!(
            response_error(Site::Gelbooru, StatusCode::UNAUTHORIZED),
            CREDENTIAL_ERROR
        );
        let mut paste = ApiLogin {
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
    fn gelbooru_media_always_names_a_referring_page() {
        let referer = |key: &str, post: Option<&str>| {
            let request = media_request(key, post).unwrap().build().unwrap();
            request
                .headers()
                .get(REFERER)
                .map(|value| value.to_str().unwrap().to_owned())
        };
        let gelbooru = "https://img3.gelbooru.com/thumbnails/a.jpg";
        let post = "https://gelbooru.com/index.php?page=post&s=view&id=42";
        assert_eq!(referer(gelbooru, Some(post)).as_deref(), Some(post));
        for other in [None, Some("https://gelbooru.com/index.php?api_key=x")] {
            assert_eq!(
                referer(gelbooru, other).as_deref(),
                Some("https://gelbooru.com/")
            );
        }
        assert_eq!(referer("https://static1.e621.net/a.jpg", None), None);
    }

    #[test]
    fn folders_left_by_a_crash_are_removed() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["booru-cache-1", "booru-profile-1", "booru-downloads-1", "other"] {
            std::fs::create_dir(temp.path().join(name)).unwrap();
        }
        remove_stale_folders(temp.path());
        let left: Vec<_> = std::fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["other"]);
    }

    #[test]
    fn search_respects_only_explicit_rating_tags() {
        for tags in ["clouds -rain", "clouds rating:s", "clouds -rating:general"] {
            let browser = Url::parse(&browser_search(Site::Gelbooru, tags)).unwrap();
            for url in [
                browser,
                request_url(Site::E621, tags, 5, &ApiLogin::default()).unwrap(),
                request_url(Site::Gelbooru, tags, 5, &ApiLogin::default()).unwrap(),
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
            !request_url(Site::E621, "", 8, &ApiLogin::default())
                .unwrap()
                .as_str()
                .contains("api_key")
        );
    }

    #[test]
    #[ignore = "uses the public e621 API and CDN"]
    fn live_e621_search_and_image() {
        let list = search(Site::E621, "landscape rating:s", 3, &ApiLogin::default()).unwrap();
        assert!(!list.is_empty());
        let bytes = picture_bytes(&list[0], None).unwrap();
        assert!(image::load_from_memory(&bytes).is_ok());
    }
}
