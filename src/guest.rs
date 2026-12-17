// An on-demand, single-page viewer. No browser cookies, credentials, hidden
// tabs or speculative requests. Result entries are canonical public post links.
use crate::booru::{self, Post, SearchPage, Site};
use dom_query::Document;
use reqwest::{Url, blocking::RequestBuilder};
use std::collections::BTreeSet;

const POST: &str = "https://gelbooru.com/index.php?page=post&s=view&id=";
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Options {
    pub display_all: bool,
    pub animated: bool,
}
pub fn preference(request: RequestBuilder, enabled: bool) -> RequestBuilder {
    if enabled {
        request.header(reqwest::header::COOKIE, "fringeBenefits=yup")
    } else {
        request
    }
}

fn document(url: &str, display_all: bool) -> Result<Document, String> {
    let request = booru::client()?.get(url).header("Accept", "text/html");
    let response = preference(request, display_all)
        .send()
        .map_err(|_| "Could not reach the Gelbooru page.")?;
    if !response.status().is_success() {
        return Err(match response.status().as_u16(){
            401|403=>"Gelbooru declined guest access. Try the account option or view this page in your browser.".into(),
            429|503=>"Gelbooru is busy. Please wait before trying again.".into(),
            n=>format!("Gelbooru returned HTTP {n} for this page."),
        });
    }
    let bytes = booru::read(response, 3 * 1024 * 1024)?;
    let html = String::from_utf8(bytes).map_err(|_| "The page did not contain readable text.")?;
    Ok(Document::from(html))
}
pub fn is_post(value: &str) -> bool {
    value.strip_prefix(POST).is_some_and(|id| {
        !id.is_empty() && id.len() <= 18 && id.bytes().all(|b| b.is_ascii_digit())
    })
}
fn results(doc: &Document, opts: Options, limit: usize) -> Result<SearchPage, String> {
    let mut posts = Vec::new();
    let mut seen = BTreeSet::new();
    let links = doc.select("article.thumbnail-preview a[id^=p]");
    if !links.exists() && !doc.select("input#tags-search").exists() {
        return Err("This page is unavailable to the guest viewer. Open it in a browser or use API sign-in.".into());
    }
    for link in links.iter() {
        let Some(id) = link.attr("id") else { continue };
        let Some(id) = id.strip_prefix('p') else {
            continue;
        };
        let url = format!("{POST}{id}");
        if !is_post(&url) {
            continue;
        }
        let image = link.select("img");
        if !image.exists() {
            continue;
        }
        let title = image.attr_or("title", "");
        let tag = |word: &str| {
            title
                .split_whitespace()
                .any(|t| t.eq_ignore_ascii_case(word))
        };
        if opts.animated
            && !(tag("animated") || tag("animated_gif") || tag("video") || image.has_class("webm"))
        {
            continue;
        }
        if seen.insert(url.clone()) {
            let thumbnail = image
                .attr("src")
                .and_then(|src| booru::media_url(&src, Site::Gelbooru))
                .map(Into::into);
            posts.push(Post {
                key: url,
                thumbnail,
            });
        }
        if posts.len() == limit.clamp(1, 42) {
            break;
        }
    }
    let has_more = doc
        .select("#paginator a[alt='next'], #paginator a[rel='next'], a[rel='next']")
        .exists()
        || links.length() >= 42;
    Ok(SearchPage { posts, has_more })
}
pub fn page_url(tags: &str, page: usize) -> String {
    let mut url = Url::parse(&booru::browser_search(Site::Gelbooru, tags)).unwrap();
    if page > 1 {
        url.query_pairs_mut()
            .append_pair("pid", &((page.min(10000) - 1) * 42).to_string());
    }
    url.into()
}
pub fn search(tags: &str, opts: Options, page: usize, limit: usize) -> Result<SearchPage, String> {
    let doc = document(&page_url(tags, page), opts.display_all)?;
    results(&doc, opts, limit)
}
fn original(doc: &Document, opts: Options) -> Result<String, String> {
    // Prefer the playable video source over a poster, or the full GIF over a still sample.
    // The list can hold still posts from earlier searches, so fall back to the picture.
    let mut still = None;
    for (selector, attr) in [
        ("video#gelcomVideoPlayer source[type='video/webm']", "src"),
        (
            "video#gelcomVideoPlayer source,video#gelcomVideoPlayer",
            "src",
        ),
        (
            "meta[property='og:video'],meta[property='og:image']",
            "content",
        ),
        ("img#image", "src"),
    ] {
        for element in doc.select(selector).iter() {
            let Some(raw) = element.attr(attr) else {
                continue;
            };
            let Some(url) = booru::media_url(&raw, Site::Gelbooru) else {
                continue;
            };
            if opts.animated && crate::media::format(url.as_str()).is_none() {
                still.get_or_insert(url);
                continue;
            }
            return Ok(url.into());
        }
    }
    still.map(Into::into).ok_or_else(|| {
        "No playable public file on this post. Try Next or view the post in a browser.".into()
    })
}
pub fn resolve(post: &str, opts: Options) -> Result<String, String> {
    if !is_post(post) {
        return Err("Invalid Gelbooru post address.".into());
    }
    original(&document(post, opts.display_all)?, opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guest_filters_do_not_change_tags_or_allow_untrusted_links() {
        let doc = Document::from(
            r#"<article class="thumbnail-preview">
        <a id="p42"><img title="sky animated rating:general"></a>
        <a id="p43"><img title="sky rating:general"></a>
        <a id="p44"><img title="sky animated rating:sensitive"></a>
        <a id="p42"><img title="animated rating:general"></a>
        <a id="p42&amp;tag=bad"><img title="animated rating:general"></a></article>"#,
        );
        let mut opts = Options {
            animated: true,
            display_all: false,
        };
        let tags = "landscape -clouds animated";
        let url = page_url(tags, 2);
        assert!(url.contains("landscape+-clouds+animated&pid=42") && url.ends_with("pid=42"));
        for all in [true, false] {
            opts.display_all = all;
            assert_eq!(url, page_url(tags, 2));
            assert_eq!(
                results(&doc, opts, 42)
                    .unwrap()
                    .posts
                    .into_iter()
                    .map(|post| post.key)
                    .collect::<Vec<_>>(),
                [format!("{POST}42"), format!("{POST}44")]
            );
            let request = preference(booru::client().unwrap().get(&url), all)
                .build()
                .unwrap();
            assert_eq!(request.headers().contains_key("cookie"), all);
        }
        assert_eq!(results(&doc, opts, 42).unwrap().posts.len(), 2);
        assert!(!is_post(&format!("{POST}42&api_key=test")));
    }
    #[test]
    fn original_file_uses_video_and_needs_no_rating_metadata() {
        let doc = Document::from(
            r#"<meta name="rating" content="general">
        <meta property="og:image" content="https://img4.gelbooru.com/poster.jpg">
        <video id="gelcomVideoPlayer"><source src="https://example.org/fake.mp4">
        <source type="video/webm" src="https://img4.gelbooru.com/good.webm"></video>"#,
        );
        let opts = Options::default();
        assert_eq!(
            original(&doc, opts).unwrap(),
            "https://img4.gelbooru.com/good.webm"
        );
        let doc = Document::from(
            r#"<meta property="og:image" content="https://img4.gelbooru.com/test.gif">"#,
        );
        assert!(
            original(&doc, Options::default())
                .unwrap()
                .ends_with(".gif")
        );
        let animated = Options {
            animated: true,
            ..opts
        };
        for (image, want) in [("full.gif", "full.gif"), ("full.jpg", "sample.jpg")] {
            let doc = Document::from(format!(
                r#"<meta property="og:image" content="https://img4.gelbooru.com/sample.jpg">
                <img id="image" src="https://img4.gelbooru.com/{image}">"#
            ));
            assert!(original(&doc, animated).unwrap().ends_with(want));
        }
    }
    #[test]
    #[ignore = "visits the public guest preferences page"]
    fn live_guest_preference() {
        for enabled in [false, true] {
            let doc = document(
                "https://gelbooru.com/index.php?page=account&s=options",
                enabled,
            )
            .unwrap();
            let setting = doc.select("input[name=fringeBenefits]");
            assert!(setting.exists());
            assert_eq!(setting.attr("checked").is_some(), enabled);
        }
    }
}
