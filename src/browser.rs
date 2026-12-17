//! A temporary Chromium window with a localhost HTTPS CONNECT proxy.
use crate::booru;
use serde_json::json;
use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream, lookup_host},
    sync::{Semaphore, oneshot},
    time::timeout,
};

const BROWSERS: &[&str] = &[
    "Chromium.app/Contents/MacOS/Chromium",
    "Google Chrome.app/Contents/MacOS/Google Chrome",
];

pub struct Browser {
    child: Child,
    _profile: TempDir,
    _proxy_stop: oneshot::Sender<()>,
}

impl Browser {
    pub fn open(url: &str, downloads: &Path) -> Result<Self, String> {
        let url = reqwest::Url::parse(url)
            .ok()
            .filter(|url| {
                url.scheme() == "https"
                    && url.port().is_none()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.host_str().is_some_and(booru::allowed_host)
            })
            .ok_or("Private browser accepts approved Booru HTTPS addresses only.")?;
        let home_apps =
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Applications"));
        let executable = std::iter::once(PathBuf::from("/Applications"))
            .chain(home_apps)
            .flat_map(|dir| BROWSERS.iter().map(move |browser| dir.join(browser)))
            .find(|path| path.is_file())
            .ok_or("Install Chromium or Google Chrome to open a private Booru window.")?;
        Self::start(&executable, url.as_str(), downloads)
            .map_err(|e| format!("Could not start the private browser: {e}"))
    }

    fn start(executable: &Path, url: &str, downloads: &Path) -> io::Result<Self> {
        let profile = tempfile::Builder::new()
            .prefix("booru-profile-")
            .tempdir()?;
        let prefs_dir = profile.path().join("Default");
        fs::create_dir(&prefs_dir)?;
        fs::write(
            prefs_dir.join("Preferences"),
            serde_json::to_vec(&preferences(downloads))?,
        )?;
        let (proxy, stop) = start_proxy()?;
        let child = Command::new(executable)
            .process_group(0)
            .args(browser_args(profile.path(), proxy))
            .arg(format!("--app={url}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            child,
            _profile: profile,
            _proxy_stop: stop,
        })
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if self.is_running() {
            // The browser and its helpers have a private process group.
            unsafe { libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = self.child.wait();
        }
    }
}

fn preferences(downloads: &Path) -> serde_json::Value {
    json!({
        "safebrowsing": { "enabled": false, "enhanced": false },
        "browser": { "enable_spellchecking": false },
        "enable_referrers": false,
        "enable_do_not_track": true,
        "profile": { "cookie_controls_mode": 1, "password_manager_enabled": false },
        "credentials_enable_service": false,
        "download": { "default_directory": downloads, "prompt_for_download": false },
        "webrtc": { "ip_handling_policy": "disable_non_proxied_udp" }
    })
}

fn browser_args(profile: &Path, proxy: SocketAddr) -> Vec<String> {
    let mut args = [
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-mode",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-default-apps",
        "--disable-extensions",
        "--disable-sync",
        "--disable-quic",
        "--dns-prefetch-disable",
        "--disable-features=MediaRouter,OptimizationHints,Translate",
        "--disable-breakpad",
        "--disable-domain-reliability",
        "--disable-client-side-phishing-detection",
        "--no-pings",
        "--no-referrers",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--proxy-bypass-list=<-loopback>",
        "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
    ]
    .map(str::to_owned)
    .to_vec();
    args.push(format!("--user-data-dir={}", profile.display()));
    args.push(format!("--proxy-server=http://{proxy}"));
    args
}

fn start_proxy() -> io::Result<(SocketAddr, oneshot::Sender<()>)> {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (stop, mut shutdown) = oneshot::channel();
    std::thread::Builder::new()
        .name("booru-proxy".into())
        .spawn(move || {
            runtime.block_on(async move {
                let Ok(listener) = TcpListener::from_std(listener) else {
                    return;
                };
                let slots = Arc::new(Semaphore::new(48));
                loop {
                    tokio::select! {
                        _ = &mut shutdown => break,
                        result = listener.accept() => {
                            let Ok((stream, _)) = result else { break };
                            if let Ok(slot) = slots.clone().try_acquire_owned() {
                                tokio::spawn(async move {
                                    let _slot = slot;
                                    let _ = serve(stream).await;
                                });
                            }
                        }
                    }
                }
            });
            runtime.shutdown_background();
        })?;
    Ok((addr, stop))
}

async fn read_host(stream: &mut TcpStream) -> io::Result<Option<String>> {
    let mut request = [0; 8192];
    let mut len = 0;
    while len < request.len() {
        let count = stream.read(&mut request[len..]).await?;
        if count == 0 {
            break;
        }
        len += count;
        if request[..len].ends_with(b"\r\n\r\n") {
            return Ok(connect_host(&request[..len]));
        }
    }
    Ok(None)
}

fn connect_host(request: &[u8]) -> Option<String> {
    let head = std::str::from_utf8(request).ok()?.split_once("\r\n")?.0;
    let mut fields = head.split(' ');
    if fields.next()? != "CONNECT" {
        return None;
    }
    let host = fields.next()?.strip_suffix(":443")?.to_ascii_lowercase();
    let version = fields.next()?;
    (matches!(version, "HTTP/1.1" | "HTTP/1.0")
        && fields.next().is_none()
        && booru::allowed_host(&host))
    .then_some(host)
}

async fn serve(mut browser: TcpStream) -> io::Result<()> {
    let Some(host) = timeout(Duration::from_secs(5), read_host(&mut browser)).await?? else {
        return browser
            .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
            .await;
    };
    let connected = timeout(Duration::from_secs(10), connect_public(&host)).await;
    let Ok(Ok(mut site)) = connected else {
        return browser
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            )
            .await;
    };
    browser
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    copy_bidirectional(&mut browser, &mut site).await?;
    Ok(())
}

async fn connect_public(host: &str) -> io::Result<TcpStream> {
    for address in lookup_host((host, 443))
        .await?
        .filter(|address| public_ip(address.ip()))
    {
        if let Ok(Ok(stream)) = timeout(Duration::from_secs(3), TcpStream::connect(address)).await {
            return Ok(stream);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrNotAvailable,
        "no reachable public address",
    ))
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            a != 0
                && a < 224
                && !(a == 100 && (64..=127).contains(&b))
                && !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
        }
        IpAddr::V6(ip) => (ip.segments()[0] & 0xe000) == 0x2000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn allowlist_matches_site_and_media_hosts_only() {
        for host in [
            "gelbooru.com",
            "img4.gelbooru.com",
            "video-cdn1.gelbooru.com",
            "e621.net",
            "static1.e621.net",
        ] {
            assert_eq!(
                connect_host(format!("CONNECT {host}:443 HTTP/1.1\r\n\r\n").as_bytes()).as_deref(),
                Some(host)
            );
        }
        for target in [
            "example.com:443",
            "gelbooru.com.example:443",
            "random.gelbooru.com:443",
            "a.img4.gelbooru.com:443",
            "gelbooru.com:80",
            "127.0.0.1:443",
            "[::1]:443",
            "gelbooru.com@localhost:443",
            "static1.e621.net.:443",
        ] {
            assert!(
                connect_host(format!("CONNECT {target} HTTP/1.1\r\n\r\n").as_bytes()).is_none(),
                "{target}"
            );
        }
        for addr in [
            "127.0.0.1",
            "169.254.169.254",
            "192.168.1.1",
            "100.64.0.1",
            "::ffff:127.0.0.1",
            "fe80::1",
        ] {
            assert!(!public_ip(addr.parse().unwrap()), "{addr}");
        }
    }

    #[test]
    fn loopback_proxy_denies_other_hosts_and_plain_http() {
        let (addr, _stop) = start_proxy().unwrap();
        for request in [
            "CONNECT tracker.example:443 HTTP/1.1\r\n\r\n",
            "CONNECT 127.0.0.1:443 HTTP/1.1\r\n\r\n",
            "GET http://e621.net/ HTTP/1.1\r\n\r\n",
        ] {
            let mut client = std::net::TcpStream::connect(addr).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            client.write_all(request.as_bytes()).unwrap();
            let mut response = String::new();
            client.read_to_string(&mut response).unwrap();
            assert!(response.starts_with("HTTP/1.1 403 "));
        }
    }
}
