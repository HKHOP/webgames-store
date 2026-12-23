use crate::util;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

/// How long fetched link preview metadata is trusted before refetching.
pub const CACHE_TTL_SECS: u64 = 7 * 24 * 60 * 60;

const MAX_HTML_BYTES: usize = 768 * 1024;
const FETCH_TIMEOUT_SECS: u64 = 8;
const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkMetadata {
    pub title: String,
    pub description: String,
    pub image: String,
    pub favicon: String,
    /// True when the page declared an icon; false when `favicon` is only the
    /// conventional `/favicon.ico` fallback.
    pub favicon_explicit: bool,
    pub manifest: String,
    pub pwa_icon: String,
}

impl LinkMetadata {
    pub fn is_empty(&self) -> bool {
        self.title.is_empty()
            && self.description.is_empty()
            && self.image.is_empty()
            && self.favicon.is_empty()
            && self.pwa_icon.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CachedLink {
    #[serde(default)]
    pub fetched_at: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub favicon: String,
    #[serde(default)]
    pub favicon_explicit: bool,
    #[serde(default)]
    pub pwa_icon: String,
    /// Whether this entry was fetched by a version that looks for a web app
    /// manifest icon. Older cache entries are refetched once.
    #[serde(default)]
    pub manifest_checked: bool,
}

impl CachedLink {
    pub fn metadata(&self) -> LinkMetadata {
        LinkMetadata {
            title: self.title.clone(),
            description: self.description.clone(),
            image: self.image.clone(),
            favicon: self.favicon.clone(),
            favicon_explicit: self.favicon_explicit,
            manifest: String::new(),
            pwa_icon: self.pwa_icon.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CacheFile {
    #[serde(default)]
    entries: HashMap<String, CachedLink>,
}

fn cache_path() -> Result<std::path::PathBuf, String> {
    Ok(util::app_data_dir()?.join("link-preview-cache.json"))
}

pub fn load_cache() -> HashMap<String, CachedLink> {
    let Ok(path) = cache_path() else {
        return HashMap::new();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    serde_json::from_str::<CacheFile>(&text)
        .map(|file| file.entries)
        .unwrap_or_default()
}

pub fn save_cache(entries: &HashMap<String, CachedLink>) -> Result<(), String> {
    let path = cache_path()?;
    let file = CacheFile {
        entries: entries.clone(),
    };
    let data = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    std::fs::write(&path, data).map_err(|e| format!("Could not save link preview cache: {e}"))
}

pub fn is_fresh(entry: &CachedLink, now: u64) -> bool {
    entry.fetched_at > 0 && now.saturating_sub(entry.fetched_at) < CACHE_TTL_SECS
}

/// Fetch a game page and extract its link preview (Open Graph / Twitter Card /
/// meta description / image). This mirrors what chat apps show for a pasted link.
pub async fn fetch(client: &reqwest::Client, url: &str) -> Result<LinkMetadata, String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("Invalid game URL '{url}': {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("Unsupported game URL scheme: {}", parsed.scheme()));
    }

    let response = client
        .get(parsed)
        .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8",
        )
        .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("Could not fetch page preview for {url}: {e}"))?;

    let final_url = response.url().clone();
    if !response.status().is_success() {
        return Err(format!(
            "Game page returned HTTP {} while loading its preview",
            response.status()
        ));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !content_type.is_empty() && !content_type.contains("html") && !content_type.contains("xml") {
        return Err(format!("Game page is not HTML ({content_type})"));
    }

    let mut body = Vec::with_capacity(64 * 1024);
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Could not read game page HTML: {e}"))?;
        let remaining = MAX_HTML_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        body.extend_from_slice(&chunk[..take]);
        if take < chunk.len() {
            break;
        }
    }
    if body.is_empty() {
        return Err("Game page returned an empty response".to_string());
    }
    let html = String::from_utf8_lossy(&body);
    let mut metadata = parse_metadata(&html, final_url.as_str());
    if !metadata.manifest.is_empty() {
        metadata.pwa_icon = fetch_manifest_icon(client, &metadata.manifest).await;
    }
    Ok(metadata)
}

/// Fetch a web app manifest and return its best icon URL.
async fn fetch_manifest_icon(client: &reqwest::Client, manifest_url: &str) -> String {
    let response = match client
        .get(manifest_url)
        .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
        .header(
            reqwest::header::ACCEPT,
            "application/manifest+json,application/json,*/*;q=0.8",
        )
        .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
        .send()
        .await
    {
        Ok(response) => response,
        Err(_) => return String::new(),
    };
    if !response.status().is_success() {
        return String::new();
    }
    let final_url = response.url().clone();
    let bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(_) => return String::new(),
    };
    if bytes.is_empty() || bytes.len() > 1024 * 1024 {
        return String::new();
    }
    let manifest: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(manifest) => manifest,
        Err(_) => return String::new(),
    };
    parse_manifest_icon(&manifest, final_url.as_str())
}

fn parse_manifest_icon(manifest: &serde_json::Value, manifest_url: &str) -> String {
    let Some(icons) = manifest.get("icons").and_then(|icons| icons.as_array()) else {
        return String::new();
    };
    let mut best: Option<(i32, String)> = None;
    for icon in icons {
        let Some(src) = icon.get("src").and_then(|src| src.as_str()) else {
            continue;
        };
        let resolved = resolve_url(manifest_url, src);
        if resolved.is_empty() {
            continue;
        }
        let kind = icon
            .get("type")
            .and_then(|kind| kind.as_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let purpose = icon
            .get("purpose")
            .and_then(|purpose| purpose.as_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if purpose.contains("monochrome") {
            continue;
        }
        let sizes = icon
            .get("sizes")
            .and_then(|sizes| sizes.as_str())
            .unwrap_or_default();
        let score = manifest_icon_score(&kind, &purpose, sizes);
        if best.as_ref().map(|(best_score, _)| score > *best_score).unwrap_or(true) {
            best = Some((score, resolved));
        }
    }
    best.map(|(_, url)| url).unwrap_or_default()
}

fn manifest_icon_score(kind: &str, purpose: &str, sizes: &str) -> i32 {
    let mut score = 0;
    if kind.contains("png") {
        score += 40;
    } else if kind.contains("svg") {
        score -= 20;
    } else if kind.contains("webp") {
        score += 10;
    }
    if purpose.contains("any") {
        score += 30;
    } else if purpose.contains("maskable") {
        score += 10;
    }
    let max_size = sizes
        .split_whitespace()
        .filter_map(|size| size.split(['x', 'X']).next())
        .filter_map(|width| width.parse::<i32>().ok())
        .max()
        .unwrap_or(0);
    // Prefer launcher-sized icons: large enough to look sharp, small enough
    // for Windows shortcut ICO conversion.
    score += if (192..=256).contains(&max_size) {
        300
    } else {
        max_size.min(256)
    };
    score
}

fn find_tag_end(lower: &str, from: usize) -> Option<usize> {
    let bytes = lower.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = from;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

fn find_tag(lower: &str, from: usize, name: &str) -> Option<usize> {
    let needle = format!("<{name}");
    let bytes = lower.as_bytes();
    let mut search = from;
    while let Some(rel) = lower.get(search..)?.find(&needle) {
        let start = search + rel;
        let after = start + needle.len();
        match bytes.get(after) {
            Some(b) if b.is_ascii_whitespace() || *b == b'/' || *b == b'>' => return Some(start),
            None => return Some(start),
            _ => search = after,
        }
    }
    None
}

fn parse_attrs(input: &str) -> HashMap<String, String> {
    let bytes = input.as_bytes();
    let mut attrs = HashMap::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
            && bytes[i] != b'>'
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = input[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let value_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = decode_entities(&input[value_start..i]);
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let value_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                value = decode_entities(&input[value_start..i]);
            }
        }
        if !name.is_empty() {
            attrs.entry(name).or_insert(value);
        }
    }
    attrs
}

fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        rest = &rest[idx..];
        let Some(end) = rest.find(';') else {
            out.push_str(rest);
            return out;
        };
        let entity = &rest[1..end];
        let decoded = if let Some(hex) = entity
            .strip_prefix("#x")
            .or_else(|| entity.strip_prefix("#X"))
        {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = entity.strip_prefix('#') {
            dec.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => None,
            }
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn normalize_text(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    let mut out: String = input.chars().take(max_chars.saturating_sub(1)).collect();
    out = out.trim_end().to_string();
    out.push('…');
    out
}

fn resolve_url(base: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(url) = reqwest::Url::parse(base) {
        if let Ok(joined) = url.join(trimmed) {
            if matches!(joined.scheme(), "http" | "https") {
                return joined.to_string();
            }
        }
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        trimmed.to_string()
    } else {
        String::new()
    }
}

/// Rank a page's icon links. Raster icons beat SVG (Windows shortcuts need an
/// ICO), larger declared sizes beat smaller, and a plain `rel=icon` beats an
/// Apple touch icon of the same size.
fn icon_score(attrs: &HashMap<String, String>, is_apple_icon: bool) -> i32 {
    let kind = attrs
        .get("type")
        .map(|v| v.to_ascii_lowercase())
        .unwrap_or_default();
    let mut score = if is_apple_icon { 0 } else { 200 };
    if kind.contains("svg") {
        score -= 150;
    } else if kind.contains("png") {
        score += 40;
    } else if kind.contains("icon") {
        score += 10;
    }
    if let Some(sizes) = attrs.get("sizes") {
        for token in sizes.split_whitespace() {
            if token.eq_ignore_ascii_case("any") {
                continue;
            }
            let width = token
                .split(['x', 'X'])
                .next()
                .and_then(|w| w.parse::<i32>().ok())
                .unwrap_or(0);
            score += width.min(256);
        }
    }
    score
}

/// Parse link preview metadata out of an HTML document.
pub fn parse_metadata(html: &str, base_url: &str) -> LinkMetadata {
    let lower = html.to_ascii_lowercase();
    let mut og_image = String::new();
    let mut og_image_secure = String::new();
    let mut twitter_image = String::new();
    let mut item_image = String::new();
    let mut link_image = String::new();
    let mut og_description = String::new();
    let mut twitter_description = String::new();
    let mut meta_description = String::new();
    let mut item_description = String::new();
    let mut og_title = String::new();
    let mut twitter_title = String::new();
    let mut title_tag = String::new();
    let mut icon_candidates: Vec<(i32, String)> = Vec::new();
    let mut favicon_explicit = false;
    let mut manifest = String::new();

    let mut pos = 0;
    while let Some(start) = find_tag(&lower, pos, "meta") {
        let Some(end) = find_tag_end(&lower, start + 5) else {
            break;
        };
        let attrs = parse_attrs(&html[start + 5..end]);
        pos = end + 1;
        let Some(content) = attrs.get("content") else {
            continue;
        };
        let content = content.trim();
        if content.is_empty() {
            continue;
        }
        let keys: Vec<&str> = ["property", "name", "itemprop"]
            .iter()
            .filter_map(|k| attrs.get(*k))
            .map(|v| v.trim())
            .collect();
        for key in keys {
            match key {
                "og:image" | "og:image:url" => {
                    if og_image.is_empty() {
                        og_image = content.to_string();
                    }
                }
                "og:image:secure_url" => {
                    if og_image_secure.is_empty() {
                        og_image_secure = content.to_string();
                    }
                }
                "twitter:image" | "twitter:image:src" => {
                    if twitter_image.is_empty() {
                        twitter_image = content.to_string();
                    }
                }
                "image" => {
                    if item_image.is_empty() {
                        item_image = content.to_string();
                    }
                }
                "og:description" => {
                    if og_description.is_empty() {
                        og_description = content.to_string();
                    }
                }
                "twitter:description" => {
                    if twitter_description.is_empty() {
                        twitter_description = content.to_string();
                    }
                }
                "description" => {
                    if meta_description.is_empty() {
                        meta_description = content.to_string();
                    }
                }
                "og:title" => {
                    if og_title.is_empty() {
                        og_title = content.to_string();
                    }
                }
                "twitter:title" => {
                    if twitter_title.is_empty() {
                        twitter_title = content.to_string();
                    }
                }
                _ => {}
            }
        }
        if let Some(itemprop) = attrs.get("itemprop") {
            let itemprop = itemprop.trim();
            if itemprop.eq_ignore_ascii_case("description") && item_description.is_empty() {
                item_description = content.to_string();
            }
        }
    }

    pos = 0;
    while let Some(start) = find_tag(&lower, pos, "link") {
        let Some(end) = find_tag_end(&lower, start + 5) else {
            break;
        };
        let attrs = parse_attrs(&html[start + 5..end]);
        pos = end + 1;
        if let (Some(rel), Some(href)) = (attrs.get("rel"), attrs.get("href")) {
            let rel_tokens: Vec<String> = rel
                .split_whitespace()
                .map(|token| token.to_ascii_lowercase())
                .collect();
            let is_image_src = rel_tokens.iter().any(|token| token == "image_src");
            if is_image_src && link_image.is_empty() {
                link_image = href.trim().to_string();
            }
            let is_icon = rel_tokens.iter().any(|token| token == "icon");
            let is_apple_icon = rel_tokens
                .iter()
                .any(|token| token.starts_with("apple-touch-icon"));
            let is_manifest = rel_tokens.iter().any(|token| token == "manifest");
            if is_manifest && manifest.is_empty() {
                manifest = resolve_url(base_url, href);
            }
            if is_icon || is_apple_icon {
                let resolved = resolve_url(base_url, href);
                if !resolved.is_empty() {
                    let score = icon_score(&attrs, is_apple_icon);
                    icon_candidates.push((score, resolved));
                    favicon_explicit = true;
                }
            }
        }
    }

    if let Some(start) = find_tag(&lower, 0, "title") {
        if let Some(open_end) = find_tag_end(&lower, start + 6) {
            if let Some(close_rel) = lower[open_end + 1..].find("</title") {
                let close = open_end + 1 + close_rel;
                title_tag = normalize_text(&decode_entities(&html[open_end + 1..close]));
            }
        }
    }

    let image_raw = [
        og_image.as_str(),
        og_image_secure.as_str(),
        twitter_image.as_str(),
        link_image.as_str(),
        item_image.as_str(),
    ]
    .into_iter()
    .find(|s| !s.trim().is_empty())
    .unwrap_or("");
    let image = resolve_url(base_url, image_raw);

    let description_raw = [
        og_description.as_str(),
        twitter_description.as_str(),
        meta_description.as_str(),
        item_description.as_str(),
    ]
    .into_iter()
    .find(|s| !s.trim().is_empty())
    .unwrap_or("");
    let description = truncate_chars(&normalize_text(&description_raw), 600);

    let title_raw = [
        og_title.as_str(),
        twitter_title.as_str(),
        title_tag.as_str(),
    ]
    .into_iter()
    .find(|s| !s.trim().is_empty())
    .unwrap_or("");
    let title = truncate_chars(&normalize_text(&title_raw), 160);

    let favicon = icon_candidates
        .into_iter()
        .max_by_key(|(score, _)| *score)
        .map(|(_, url)| url)
        .unwrap_or_else(|| resolve_url(base_url, "/favicon.ico"));

    LinkMetadata {
        title,
        description,
        image,
        favicon,
        favicon_explicit,
        manifest,
        pwa_icon: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_open_graph_and_resolves_relative_images() {
        let html = r#"
            <html><head>
            <title> Fallback &amp; Title </title>
            <meta content="https://cdn.example.com/og.jpg?x=1&amp;y=2" property="og:image" />
            <meta name="twitter:image" content="https://cdn.example.com/twitter.jpg" />
            <meta property="og:description" content="Short &amp; sweet description" />
            <meta name="description" content="Longer meta description" />
            </head></html>
        "#;
        let meta = parse_metadata(html, "https://games.example.com/play/index.html");
        assert_eq!(meta.image, "https://cdn.example.com/og.jpg?x=1&y=2");
        assert_eq!(meta.description, "Short & sweet description");
        assert_eq!(meta.title, "Fallback & Title");
    }

    #[test]
    fn resolves_relative_and_quoted_attributes() {
        let html = r#"
            <meta property='og:image' content='img/adr.png'>
            <meta name='description' content='A minimalist text adventure'>
            <link rel="image_src" href="/fallback.png">
        "#;
        let meta = parse_metadata(html, "https://adarkroom.doublespeakgames.com/");
        assert_eq!(
            meta.image,
            "https://adarkroom.doublespeakgames.com/img/adr.png"
        );
        assert_eq!(meta.description, "A minimalist text adventure");
    }

    #[test]
    fn falls_back_to_twitter_and_meta_description() {
        let html = r#"
            <head>
              <title>HexGL by BKcore</title>
              <meta name="description" content="HexGL is a futuristic racing game.">
              <meta name="twitter:image" content="https://example.com/tw.png">
            </head>
        "#;
        let meta = parse_metadata(html, "https://example.com/play/");
        assert_eq!(meta.image, "https://example.com/tw.png");
        assert_eq!(meta.description, "HexGL is a futuristic racing game.");
        assert_eq!(meta.title, "HexGL by BKcore");
    }

    #[test]
    fn handles_itemprop_image_and_missing_metadata() {
        let html = r#"
            <head>
              <title>A Dark Room</title>
              <meta itemprop="description" name="description" property="og:description" content="A minimalist text adventure">
              <meta itemprop="image" property="og:image" content="img/adr.png" />
            </head>
        "#;
        let meta = parse_metadata(html, "https://adarkroom.doublespeakgames.com/");
        assert_eq!(
            meta.image,
            "https://adarkroom.doublespeakgames.com/img/adr.png"
        );
        assert_eq!(meta.description, "A minimalist text adventure");

        let empty = parse_metadata(
            "<html><body>Nothing here</body></html>",
            "https://example.com/",
        );
        assert_eq!(empty.title, "");
        assert_eq!(empty.description, "");
        assert_eq!(empty.image, "");
        // Without an icon link, the conventional /favicon.ico is used.
        assert_eq!(empty.favicon, "https://example.com/favicon.ico");
    }

    #[test]
    fn picks_the_best_favicon_and_resolves_relative_urls() {
        let html = r#"
            <head>
              <link rel="icon" href="favicon.svg" type="image/svg+xml" sizes="any">
              <link rel="icon" href="/icons/16.png" type="image/png" sizes="16x16">
              <link rel="icon" href="/icons/192.png" type="image/png" sizes="192x192">
              <link rel="apple-touch-icon" href="/apple.png" sizes="180x180">
            </head>
        "#;
        let meta = parse_metadata(html, "https://games.example.com/play/");
        assert_eq!(meta.favicon, "https://games.example.com/icons/192.png");
        assert!(meta.favicon_explicit);
    }

    #[test]
    fn resolves_manifest_links() {
        let html = r#"
            <head>
              <link rel="manifest" href="/app/site.webmanifest">
              <link rel="icon" href="/favicon.png">
            </head>
        "#;
        let meta = parse_metadata(html, "https://game.example.com/play/");
        assert_eq!(meta.manifest, "https://game.example.com/app/site.webmanifest");
        assert_eq!(meta.favicon, "https://game.example.com/favicon.png");
    }

    #[test]
    fn picks_the_best_manifest_icon() {
        let manifest: serde_json::Value = serde_json::from_str(
            r#"{
              "icons": [
                {"src": "icons/48.png", "sizes": "48x48", "type": "image/png"},
                {"src": "icons/maskable.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable"},
                {"src": "icons/app.png", "sizes": "192x192", "type": "image/png", "purpose": "any"},
                {"src": "icons/mono.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "monochrome"}
              ]
            }"#,
        )
        .unwrap();
        assert_eq!(
            parse_manifest_icon(&manifest, "https://game.example.com/manifest.json"),
            "https://game.example.com/icons/app.png"
        );
    }

    #[test]
    fn falls_back_to_the_site_favicon() {
        let meta = parse_metadata(
            "<head><title>Game</title></head>",
            "https://game.example.org/sub/page",
        );
        assert_eq!(meta.favicon, "https://game.example.org/favicon.ico");
        assert!(!meta.favicon_explicit);
    }

    #[test]
    fn decodes_html_entities() {
        assert_eq!(
            decode_entities("Tom &amp; Jerry &#39;quoted&#x27;"),
            "Tom & Jerry 'quoted'"
        );
        assert_eq!(decode_entities("A &unknown; B"), "A &unknown; B");
    }

    #[test]
    #[ignore = "fetches live game pages from the sample catalog"]
    fn fetches_live_preview_metadata() {
        let urls = [
            "https://play2048.co/",
            "https://hexgl.bkcore.com/play/",
            "https://krunker.io/",
            "https://slither.io/",
            "https://adarkroom.doublespeakgames.com/",
            "https://paveldogreat.github.io/WebGL-Fluid-Simulation/",
        ];
        let client = crate::util::http_client();
        tauri::async_runtime::block_on(async {
            for url in urls {
                let meta = fetch(&client, url).await.unwrap();
                println!(
                    "{url}\n  image: {}\n  favicon: {}\n  desc: {}\n  title: {}",
                    meta.image, meta.favicon, meta.description, meta.title
                );
                assert!(!meta.image.is_empty(), "no preview image for {url}");
                assert!(!meta.favicon.is_empty(), "no favicon for {url}");
                assert!(!meta.description.is_empty(), "no description for {url}");
            }
        });
    }
}
