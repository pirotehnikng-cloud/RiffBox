use async_trait::async_trait;
use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, Session, SessionOptions};
use reqwest::{Client, Proxy};
use riffbox_core::{AudioProvider, AudioStream, QualityPreset, RiffBoxError, Track};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::OnceCell;

static TORRENT_SESSION: OnceCell<Arc<Session>> = OnceCell::const_new();

fn torrent_root_dir() -> PathBuf {
    std::env::temp_dir().join("riffbox_torrents")
}

async fn get_session() -> Result<Arc<Session>, RiffBoxError> {
    TORRENT_SESSION
        .get_or_try_init(|| async {
            let root = torrent_root_dir();
            let _ = std::fs::create_dir_all(&root);
            let opts = SessionOptions {
                persistence: None,
                ..Default::default()
            };
            tokio::time::timeout(Duration::from_secs(10), Session::new_with_opts(root, opts))
                .await
                .map_err(|_| RiffBoxError::Provider("librqbit init timed out".to_string()))?
                .map_err(|e| RiffBoxError::Provider(format!("librqbit init failed: {e}")))
        })
        .await
        .map(Arc::clone)
}

fn is_audio_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".flac", ".mp3", ".m4a", ".ogg", ".wav", ".aac"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn codec_from_name(name: &str) -> Option<String> {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
}

pub fn encode_torrent_mbid(file_idx: usize, source: &str) -> String {
    format!("torrent:{file_idx}:{source}")
}

pub fn parse_torrent_mbid(mbid: &str) -> Option<(usize, &str)> {
    let rest = mbid.strip_prefix("torrent:")?;
    let (idx_str, source) = rest.split_once(':')?;
    let idx = idx_str.parse::<usize>().ok()?;
    Some((idx, source))
}

#[derive(Debug, Clone)]
pub struct TorznabItem {
    pub title: String,
    pub link: String,
    pub seeders: u32,
    pub source: String,
}

/// BitTorrent audio provider powered by `librqbit` with optional Torznab search.
#[derive(Default)]
pub struct TorrentProvider {
    download_dir: Option<PathBuf>,
}

impl TorrentProvider {
    pub fn with_download_dir(dir: Option<&str>) -> Self {
        let download_dir = dir
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        Self { download_dir }
    }

    pub async fn list_audio_tracks(source: &str) -> Result<Vec<Track>, RiffBoxError> {
        let session = get_session().await?;
        let opts = AddTorrentOptions {
            list_only: true,
            ..Default::default()
        };

        let add = if Path::new(source).is_file() {
            let bytes = std::fs::read(source)
                .map_err(|e| RiffBoxError::Metadata(format!("failed to read .torrent: {e}")))?;
            AddTorrent::from_bytes(bytes)
        } else if let Some(cached) = fetch_itorrents_cached(source).await {
            AddTorrent::from_bytes(cached)
        } else {
            AddTorrent::from_url(source)
        };

        let resp = tokio::time::timeout(
            Duration::from_secs(30),
            session.add_torrent(add, Some(opts)),
        )
        .await
        .map_err(|_| {
            RiffBoxError::Metadata("torrent metadata timed out (no peers/DHT)".to_string())
        })?
        .map_err(|e| RiffBoxError::Metadata(format!("torrent metadata failed: {e}")))?;

        let AddTorrentResponse::ListOnly(list) = resp else {
            return Err(RiffBoxError::Metadata(
                "unexpected torrent response mode".to_string(),
            ));
        };

        let mut tracks = Vec::new();
        for (idx, file_details) in list.info.iter_file_details().enumerate() {
            let rel = file_details.filename.to_string();
            if !is_audio_file(&rel) {
                continue;
            }
            let (artist, title, album) = parse_torrent_track_meta(&rel);

            tracks.push(Track {
                mbid: Some(encode_torrent_mbid(idx, source)),
                title,
                artist,
                album,
                duration_secs: None,
            });
        }

        Ok(tracks)
    }

    pub async fn search_torznab(
        base_url: &str,
        api_key: &str,
        query: &str,
        proxy_url: Option<&str>,
    ) -> Result<Vec<TorznabItem>, RiffBoxError> {
        let client = build_http_client(proxy_url)?;

        let mut params = vec![("t", "search"), ("q", query), ("cat", "3000")];
        if !api_key.trim().is_empty() {
            params.push(("apikey", api_key.trim()));
        }

        let resp = client
            .get(base_url.trim())
            .query(&params)
            .send()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(RiffBoxError::Metadata(format!(
                "Torznab returned HTTP {}",
                resp.status()
            )));
        }

        let xml = resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        Ok(parse_torznab_xml(&xml))
    }

    /// Optional authenticated search on RuTracker (requires user's RuTracker login/password).
    pub async fn search_rutracker(
        query: &str,
        username: &str,
        password: &str,
        proxy_url: Option<&str>,
    ) -> Result<Vec<TorznabItem>, RiffBoxError> {
        let user = username.trim();
        let pass = password.trim();
        let trimmed = query.trim();
        if user.is_empty() || pass.is_empty() || trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let mut builder = Client::builder()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("Mozilla/5.0 RiffBox/0.11");
        if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
            let proxy = Proxy::all(url).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
            builder = builder.proxy(proxy);
        }
        let client = builder
            .build()
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

        let login_body = format!(
            "login_username={}&login_password={}&login=%C2%F5%EE%E4",
            win1251_encode(user),
            win1251_encode(pass)
        );
        let login_resp = client
            .post("https://rutracker.org/forum/login.php")
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(login_body)
            .send()
            .await
            .map_err(|e| RiffBoxError::Metadata(format!("RuTracker login failed: {e}")))?;

        let cookie_header = login_resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|s| s.split(';').next())
            .collect::<Vec<_>>()
            .join("; ");

        if cookie_header.is_empty() {
            return Err(RiffBoxError::Metadata(
                "RuTracker login rejected (check credentials or proxy)".to_string(),
            ));
        }

        let search_url = format!(
            "https://rutracker.org/forum/tracker.php?nm={}&o=10&s=2",
            win1251_encode(trimmed)
        );
        let search_resp = client
            .get(&search_url)
            .header(reqwest::header::COOKIE, &cookie_header)
            .send()
            .await
            .map_err(|e| RiffBoxError::Metadata(format!("RuTracker search failed: {e}")))?;

        if !search_resp.status().is_success() {
            return Err(RiffBoxError::Metadata(format!(
                "RuTracker returned HTTP {}",
                search_resp.status()
            )));
        }

        let raw_bytes = search_resp
            .bytes()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        let (html, _, _) = encoding_rs::WINDOWS_1251.decode(&raw_bytes);
        let topics = parse_rutracker_topics(&html);

        let mut items = Vec::new();
        for (topic_id, title, seeders) in topics.into_iter().take(6) {
            let topic_url = format!("https://rutracker.org/forum/viewtopic.php?t={topic_id}");
            if let Ok(resp) = client
                .get(&topic_url)
                .header(reqwest::header::COOKIE, &cookie_header)
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(bytes) = resp.bytes().await {
                        let (page, _, _) = encoding_rs::WINDOWS_1251.decode(&bytes);
                        if let Some(magnet) = extract_magnet_from_html(&page) {
                            items.push(TorznabItem {
                                title,
                                link: magnet,
                                seeders,
                                source: "RuTracker".to_string(),
                            });
                        }
                    }
                }
            }
        }
        items.sort_by_key(|a| std::cmp::Reverse(a.seeders));
        Ok(items)
    }

    /// Searches all built-in public audio torrent indexes (Knaben, Bitsearch, APIBay, Nyaa)
    /// concurrently and merges deduplicated results sorted by music relevance and seeders.
    pub async fn search_public(
        query: &str,
        proxy_url: Option<&str>,
    ) -> Result<Vec<TorznabItem>, RiffBoxError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let client = build_http_client(proxy_url)?;
        let (knaben_res, bitsearch_res, apibay_res, nyaa_res) = tokio::join!(
            search_knaben(&client, trimmed),
            search_bitsearch(&client, trimmed),
            search_apibay(&client, trimmed),
            search_nyaa(&client, trimmed),
        );

        let mut merged = Vec::new();
        let mut errors = Vec::new();
        let mut any_ok = false;
        for (name, res) in [
            ("Knaben", knaben_res),
            ("Bitsearch", bitsearch_res),
            ("APIBay", apibay_res),
            ("Nyaa", nyaa_res),
        ] {
            match res {
                Ok(items) => {
                    any_ok = true;
                    merged.extend(items);
                }
                Err(e) => errors.push(format!("{name}: {e}")),
            }
        }

        if !any_ok && merged.is_empty() && !errors.is_empty() {
            return Err(RiffBoxError::Metadata(format!(
                "Public torrent search failed ({})",
                errors.join("; ")
            )));
        }

        let mut seen = std::collections::HashSet::new();
        merged.retain(|item| {
            if looks_like_video_release(&item.title) {
                return false;
            }
            if let Some(hash) = extract_btih(&item.link) {
                seen.insert(hash)
            } else {
                true
            }
        });

        let q_lower = trimmed.to_lowercase();
        merged.sort_by_key(|item| {
            std::cmp::Reverse((music_relevance_score(&item.title, &q_lower), item.seeders))
        });
        merged.truncate(25);
        Ok(merged)
    }
}

fn build_http_client(proxy_url: Option<&str>) -> Result<Client, RiffBoxError> {
    let mut builder = Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("RiffBox/0.9");
    if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        let proxy = Proxy::all(url).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))
}

#[derive(Deserialize)]
struct KnabenResponse {
    #[serde(default)]
    hits: Vec<KnabenHit>,
}

#[derive(Deserialize)]
struct KnabenHit {
    #[serde(default)]
    title: String,
    #[serde(default)]
    hash: String,
    #[serde(rename = "magnetUrl", default)]
    magnet_url: String,
    #[serde(default)]
    seeders: u32,
}

#[derive(Deserialize)]
struct ApibayEntry {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    info_hash: String,
    #[serde(default)]
    seeders: String,
}

async fn search_knaben(client: &Client, query: &str) -> Result<Vec<TorznabItem>, RiffBoxError> {
    let body = serde_json::json!({
        "query": query,
        "categories": [1000000],
        "order_by": "seeders",
        "order_direction": "desc",
        "size": 10
    });
    let resp = client
        .post("https://api.knaben.org/v1")
        .json(&body)
        .send()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(RiffBoxError::Metadata(format!(
            "Knaben returned HTTP {}",
            resp.status()
        )));
    }

    let text = resp
        .text()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
    parse_knaben_json(&text)
}

async fn search_apibay(client: &Client, query: &str) -> Result<Vec<TorznabItem>, RiffBoxError> {
    let resp = client
        .get("https://apibay.org/q.php")
        .query(&[("q", query), ("cat", "100")])
        .send()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(RiffBoxError::Metadata(format!(
            "APIBay returned HTTP {}",
            resp.status()
        )));
    }

    let text = resp
        .text()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
    parse_apibay_json(&text)
}

async fn search_nyaa(client: &Client, query: &str) -> Result<Vec<TorznabItem>, RiffBoxError> {
    let resp = client
        .get("https://nyaa.si/")
        .query(&[("page", "rss"), ("c", "2_0"), ("q", query)])
        .send()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(RiffBoxError::Metadata(format!(
            "Nyaa returned HTTP {}",
            resp.status()
        )));
    }

    let xml = resp
        .text()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
    Ok(parse_nyaa_rss(&xml))
}

fn parse_nyaa_rss(xml: &str) -> Vec<TorznabItem> {
    let mut items = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<item>") {
        let after = &rest[start + 6..];
        let Some(end) = after.find("</item>") else {
            break;
        };
        let block = &after[..end];
        let title = extract_xml_tag(block, "title").unwrap_or_default();
        let hash = extract_xml_tag(block, "nyaa:infoHash").unwrap_or_default();
        let seeders = extract_xml_tag(block, "nyaa:seeders")
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        if !hash.trim().is_empty() {
            items.push(TorznabItem {
                link: build_magnet(hash.trim(), &title),
                title,
                seeders,
                source: "Nyaa".to_string(),
            });
        }
        rest = &after[end + 7..];
    }
    items.sort_by_key(|a| std::cmp::Reverse(a.seeders));
    items
}

fn extract_btih(magnet: &str) -> Option<String> {
    let lower = magnet.to_lowercase();
    let pos = lower.find("xt=urn:btih:")?;
    let rest = &lower[pos + 12..];
    let hash = rest.split('&').next().unwrap_or(rest).trim();
    (!hash.is_empty()).then(|| hash.to_string())
}

async fn fetch_itorrents_cached(magnet: &str) -> Option<Vec<u8>> {
    let hash = extract_btih(magnet)?.to_uppercase();
    let url = format!("https://itorrents.org/torrent/{hash}.torrent");
    let client = Client::builder()
        .timeout(Duration::from_secs(4))
        .user_agent("RiffBox/0.11")
        .build()
        .ok()?;
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    // Valid bencoded .torrent files always start with 'd'
    (bytes.len() > 32 && bytes[0] == b'd').then(|| bytes.to_vec())
}

fn parse_rutracker_topics(html: &str) -> Vec<(String, String, u32)> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("viewtopic.php?t=") {
        let after_id = &rest[pos + 16..];
        let id_end = after_id
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after_id.len());
        let topic_id = &after_id[..id_end];
        if topic_id.is_empty() {
            rest = after_id;
            continue;
        }
        let after = &after_id[id_end..];
        let title = if let Some(gt) = after.find('>') {
            let t_start = &after[gt + 1..];
            t_start
                .find("</a>")
                .map(|lt| t_start[..lt].trim().to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let seeders = after
            .find("seedmed")
            .and_then(|sp| {
                let s = &after[sp..];
                let gt = s.find('>')?;
                let inner = &s[gt + 1..];
                let end = inner.find('<')?;
                let num = inner[..end].trim().replace(',', "");
                num.parse::<u32>().ok()
            })
            .unwrap_or(0);
        if !title.is_empty() && !out.iter().any(|(id, _, _)| id == topic_id) {
            out.push((topic_id.to_string(), title, seeders));
        }
        rest = after;
    }
    out.sort_by_key(|(_, _, s)| std::cmp::Reverse(*s));
    out
}

fn extract_magnet_from_html(html: &str) -> Option<String> {
    let start = html.find("magnet:?xt=urn:btih:")?;
    let rest = &html[start..];
    let end = rest
        .find(['"', '\'', '<', ' ', '\n', '\r'])
        .unwrap_or(rest.len());
    let raw = &rest[..end];
    Some(raw.replace("&amp;", "&"))
}

fn win1251_encode(input: &str) -> String {
    let (bytes, _, _) = encoding_rs::WINDOWS_1251.encode(input);
    let mut out = String::with_capacity(bytes.len() * 3);
    for &b in bytes.as_ref() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn parse_knaben_json(json: &str) -> Result<Vec<TorznabItem>, RiffBoxError> {
    let parsed: KnabenResponse =
        serde_json::from_str(json).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
    let mut items: Vec<TorznabItem> = parsed
        .hits
        .into_iter()
        .filter_map(|hit| {
            let link = if !hit.magnet_url.trim().is_empty() {
                hit.magnet_url
            } else if !hit.hash.trim().is_empty() {
                build_magnet(hit.hash.trim(), &hit.title)
            } else {
                return None;
            };
            Some(TorznabItem {
                title: hit.title,
                link,
                seeders: hit.seeders,
                source: "Knaben".to_string(),
            })
        })
        .collect();
    items.sort_by_key(|a| std::cmp::Reverse(a.seeders));
    Ok(items)
}

#[derive(Deserialize)]
struct BitsearchResponse {
    #[serde(default)]
    results: Vec<BitsearchEntry>,
}

#[derive(Deserialize)]
struct BitsearchEntry {
    #[serde(default)]
    title: String,
    #[serde(default)]
    infohash: String,
    #[serde(default)]
    seeders: u32,
}

async fn search_bitsearch(client: &Client, query: &str) -> Result<Vec<TorznabItem>, RiffBoxError> {
    let resp = client
        .get("https://bitsearch.to/api/v1/search")
        .query(&[("q", query), ("category", "1"), ("sort", "seeders")])
        .send()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(RiffBoxError::Metadata(format!(
            "Bitsearch returned HTTP {}",
            resp.status()
        )));
    }

    let text = resp
        .text()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
    let mut items = parse_bitsearch_json(&text)?;
    let q_lower = query.trim().to_lowercase();
    items.sort_by_key(|item| {
        std::cmp::Reverse((music_relevance_score(&item.title, &q_lower), item.seeders))
    });
    Ok(items)
}

fn looks_like_video_release(title: &str) -> bool {
    let lower = title.to_lowercase();
    [
        ".mkv", ".avi", ".mp4", "web-dl", "webrip", "bdrip", "dvdrip", "hdtv", "1080p", "720p",
        "2160p",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn music_relevance_score(title: &str, query_lower: &str) -> u8 {
    let lower = title.to_lowercase();
    let mut score: u8 = 0;
    if !query_lower.is_empty() && lower.starts_with(query_lower) {
        score += 4;
    } else if !query_lower.is_empty() && lower.contains(&format!("{query_lower} -")) {
        score += 3;
    }
    if ["flac", "mp3", "320", "lossless", "alac", "ape", "wav"]
        .iter()
        .any(|kw| lower.contains(kw))
    {
        score += 2;
    }
    if ["аудиокнига", "читает", "audiobook"]
        .iter()
        .any(|kw| lower.contains(kw))
    {
        score = score.saturating_sub(2);
    }
    score
}

fn parse_bitsearch_json(json: &str) -> Result<Vec<TorznabItem>, RiffBoxError> {
    let parsed: BitsearchResponse =
        serde_json::from_str(json).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
    let mut items: Vec<TorznabItem> = parsed
        .results
        .into_iter()
        .filter_map(|e| {
            let hash = e.infohash.trim();
            if hash.is_empty() || looks_like_video_release(&e.title) {
                return None;
            }
            Some(TorznabItem {
                link: build_magnet(hash, &e.title),
                title: e.title,
                seeders: e.seeders,
                source: "Bitsearch".to_string(),
            })
        })
        .collect();
    items.sort_by_key(|a| std::cmp::Reverse(a.seeders));
    Ok(items)
}

fn parse_apibay_json(json: &str) -> Result<Vec<TorznabItem>, RiffBoxError> {
    let entries: Vec<ApibayEntry> =
        serde_json::from_str(json).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
    let mut items: Vec<TorznabItem> = entries
        .into_iter()
        .filter_map(|e| {
            let hash = e.info_hash.trim();
            if e.id == "0" || hash.is_empty() || hash.chars().all(|c| c == '0') {
                return None;
            }
            let seeders = e.seeders.trim().parse::<u32>().unwrap_or(0);
            Some(TorznabItem {
                link: build_magnet(hash, &e.name),
                title: e.name,
                seeders,
                source: "APIBay".to_string(),
            })
        })
        .collect();
    items.sort_by_key(|a| std::cmp::Reverse(a.seeders));
    Ok(items)
}

fn build_magnet(info_hash: &str, name: &str) -> String {
    let dn = percent_encode_component(name);
    format!(
        "magnet:?xt=urn:btih:{info_hash}&dn={dn}\
         &tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce\
         &tr=http%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce\
         &tr=udp%3A%2F%2Fopen.demonii.com%3A1337%2Fannounce\
         &tr=udp%3A%2F%2Fopen.stealth.si%3A80%2Fannounce\
         &tr=udp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce\
         &tr=udp%3A%2F%2Ftracker.openbittorrent.com%3A6969%2Fannounce\
         &tr=https%3A%2F%2Ftracker.tamersunion.org%3A443%2Fannounce"
    )
}

fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn parse_torznab_xml(xml: &str) -> Vec<TorznabItem> {
    let mut items = Vec::new();
    let mut rest = xml;

    while let Some(start) = rest.find("<item>") {
        let after = &rest[start + 6..];
        let Some(end) = after.find("</item>") else {
            break;
        };
        let block = &after[..end];
        let title = extract_xml_tag(block, "title").unwrap_or_default();
        let magnet = extract_attr_value(block, "magneturl")
            .or_else(|| extract_enclosure_url(block))
            .or_else(|| extract_xml_tag(block, "link"))
            .unwrap_or_default();
        let seeders = extract_attr_value(block, "seeders")
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);

        if !magnet.is_empty() {
            items.push(TorznabItem {
                title,
                link: magnet,
                seeders,
                source: "Torznab".to_string(),
            });
        }
        rest = &after[end + 7..];
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.seeders));
    items
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)?;
    let raw = block[start..start + end].trim();
    let clean = raw
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
        .unwrap_or(raw)
        .replace("&amp;", "&");
    Some(clean)
}

fn extract_attr_value(block: &str, attr_name: &str) -> Option<String> {
    let needle = format!("name=\"{attr_name}\"");
    let pos = block.find(&needle)?;
    let slice = &block[pos..];
    let val_key = "value=\"";
    let v_start = slice.find(val_key)? + val_key.len();
    let v_end = slice[v_start..].find('"')?;
    Some(slice[v_start..v_start + v_end].replace("&amp;", "&"))
}

fn extract_enclosure_url(block: &str) -> Option<String> {
    let pos = block.find("<enclosure")?;
    let slice = &block[pos..];
    let key = "url=\"";
    let start = slice.find(key)? + key.len();
    let end = slice[start..].find('"')?;
    Some(slice[start..start + end].replace("&amp;", "&"))
}

fn parse_torrent_track_meta(rel: &str) -> (String, String, Option<String>) {
    let path = Path::new(rel);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(rel)
        .trim();
    let dirs: Vec<&str> = path
        .parent()
        .into_iter()
        .flat_map(|p| p.components())
        .filter_map(|c| c.as_os_str().to_str())
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();

    if let Some((left, right)) = stem.split_once(" - ") {
        let left_clean = left.trim();
        let right_clean = right.trim();
        let is_track_num = !left_clean.is_empty()
            && left_clean.len() <= 4
            && left_clean.chars().all(|c| c.is_ascii_digit() || c == '.');
        if !is_track_num && !right_clean.is_empty() {
            let album = dirs.last().map(|s| (*s).to_string());
            return (left_clean.to_string(), right_clean.to_string(), album);
        }
        if is_track_num && !right_clean.is_empty() {
            let artist = dirs
                .first()
                .map(|s| (*s).to_string())
                .unwrap_or_else(|| "Torrent".to_string());
            let album = dirs.last().map(|s| (*s).to_string());
            return (artist, right_clean.to_string(), album);
        }
    }

    let artist = dirs
        .first()
        .map(|s| (*s).to_string())
        .unwrap_or_else(|| "Torrent".to_string());
    let album = dirs
        .last()
        .filter(|s| **s != artist)
        .map(|s| (*s).to_string());
    (artist, stem.to_string(), album)
}

fn fnv1a_64(input: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn find_first_audio_file(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_first_audio_file(&path) {
                return Some(found);
            }
        } else if path.to_str().is_some_and(is_audio_file)
            && std::fs::metadata(&path)
                .map(|m| m.len() > 1024)
                .unwrap_or(false)
        {
            return Some(path);
        }
    }
    None
}

fn find_audio_file_matching(dir: &Path, title: &str) -> Option<PathBuf> {
    let needle = title.trim().to_lowercase();
    if needle.is_empty() {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_audio_file_matching(&path, title) {
                return Some(found);
            }
        } else if path.to_str().is_some_and(is_audio_file)
            && std::fs::metadata(&path)
                .map(|m| m.len() > 1024)
                .unwrap_or(false)
        {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            if stem.contains(&needle) {
                return Some(path);
            }
        }
    }
    None
}

fn is_valid_audio_file(path: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    use std::io::Read;
    let mut head = [0u8; 4096];
    match f.read(&mut head) {
        Ok(n) if n > 0 => !head[..n].iter().all(|&b| b == 0),
        _ => false,
    }
}

#[async_trait]
impl AudioProvider for TorrentProvider {
    fn name(&self) -> &'static str {
        "librqbit"
    }

    async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
        self.resolve_with_quality(track, QualityPreset::Best).await
    }

    async fn resolve_with_quality(
        &self,
        track: &Track,
        _quality: QualityPreset,
    ) -> Result<Option<AudioStream>, RiffBoxError> {
        let Some((file_idx, source)) = track.mbid.as_deref().and_then(parse_torrent_mbid) else {
            return Ok(None);
        };

        let base_dir = self.download_dir.clone().unwrap_or_else(torrent_root_dir);
        let out_dir = base_dir.join(format!("t_{:016x}", fnv1a_64(source)));
        let _ = std::fs::create_dir_all(&out_dir);

        // Return immediately if this exact track file was already downloaded earlier.
        if let Some(cached_path) = find_audio_file_matching(&out_dir, &track.title) {
            if is_valid_audio_file(&cached_path) {
                let codec = codec_from_name(&cached_path.to_string_lossy());
                return Ok(Some(AudioStream {
                    provider: "librqbit".to_string(),
                    uri: format!("file://{}", cached_path.display()),
                    codec,
                    bitrate_kbps: None,
                }));
            }
        }

        // Reuse the shared DHT-enabled session (with persistence disabled) so peers stay warm
        // and switch the selected file via update_only_files when AlreadyManaged.
        let session = get_session().await?;

        let opts = AddTorrentOptions {
            overwrite: true,
            only_files: Some(vec![file_idx]),
            output_folder: Some(out_dir.to_string_lossy().into_owned()),
            ..Default::default()
        };

        let add = if Path::new(source).is_file() {
            let bytes = std::fs::read(source)
                .map_err(|e| RiffBoxError::Provider(format!("failed to read .torrent: {e}")))?;
            AddTorrent::from_bytes(bytes)
        } else if let Some(cached) = fetch_itorrents_cached(source).await {
            AddTorrent::from_bytes(cached)
        } else {
            AddTorrent::from_url(source)
        };

        let resp = tokio::time::timeout(
            Duration::from_secs(30),
            session.add_torrent(add, Some(opts)),
        )
        .await
        .map_err(|_| RiffBoxError::Provider("torrent add timed out (no peers/DHT)".to_string()))?
        .map_err(|e| RiffBoxError::Provider(format!("torrent add failed: {e}")))?;

        let handle = match resp {
            AddTorrentResponse::Added(_, h) => h,
            AddTorrentResponse::AlreadyManaged(_, h) => {
                let only = std::collections::HashSet::from([file_idx]);
                session.update_only_files(&h, &only).await.map_err(|e| {
                    RiffBoxError::Provider(format!("failed to select torrent file: {e}"))
                })?;
                h
            }
            AddTorrentResponse::ListOnly(_) => {
                return Err(RiffBoxError::Provider(
                    "torrent handle unavailable".to_string(),
                ));
            }
        };

        tokio::time::timeout(Duration::from_secs(90), handle.wait_until_completed())
            .await
            .map_err(|_| RiffBoxError::Provider("torrent download timed out".to_string()))?
            .map_err(|e| RiffBoxError::Provider(format!("torrent download failed: {e}")))?;

        let file_path = find_audio_file_matching(&out_dir, &track.title)
            .or_else(|| find_first_audio_file(&out_dir))
            .ok_or_else(|| {
                RiffBoxError::StreamNotFound("downloaded torrent audio file not found".to_string())
            })?;

        if !is_valid_audio_file(&file_path) {
            return Err(RiffBoxError::Provider(
                "downloaded torrent file is empty/sparse".to_string(),
            ));
        }

        let codec = codec_from_name(&file_path.to_string_lossy());
        Ok(Some(AudioStream {
            provider: "librqbit".to_string(),
            uri: format!("file://{}", file_path.display()),
            codec,
            bitrate_kbps: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_torrent_mbid() {
        let encoded = encode_torrent_mbid(4, "magnet:?xt=urn:btih:abc");
        let (idx, magnet) = parse_torrent_mbid(&encoded).unwrap();
        assert_eq!(idx, 4);
        assert_eq!(magnet, "magnet:?xt=urn:btih:abc");
    }

    #[test]
    fn parses_torznab_xml_and_sorts_by_seeders() {
        let xml = r#"
        <rss><channel>
            <item>
                <title>Album MP3</title>
                <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:111&amp;dn=mp3" />
                <torznab:attr name="seeders" value="5" />
            </item>
            <item>
                <title>Album FLAC</title>
                <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:222" />
                <torznab:attr name="seeders" value="42" />
            </item>
        </channel></rss>
        "#;
        let items = parse_torznab_xml(xml);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Album FLAC");
        assert_eq!(items[0].seeders, 42);
        assert_eq!(items[1].link, "magnet:?xt=urn:btih:111&dn=mp3");
    }

    #[test]
    fn parses_knaben_and_apibay_json() {
        let knaben = r#"{
            "hits": [
                {"title": "Low", "hash": "AAA", "magnetUrl": "", "seeders": 3},
                {"title": "High", "hash": "BBB", "magnetUrl": "magnet:?xt=urn:btih:BBB", "seeders": 99}
            ]
        }"#;
        let k_items = parse_knaben_json(knaben).unwrap();
        assert_eq!(k_items.len(), 2);
        assert_eq!(k_items[0].title, "High");
        assert!(k_items[1].link.starts_with("magnet:?xt=urn:btih:AAA"));

        let apibay = r#"[
            {"id": "0", "name": "No results returned", "info_hash": "0000000000000000000000000000000000000000", "seeders": "0"},
            {"id": "123", "name": "Daft Punk FLAC", "info_hash": "DEADBEEF", "seeders": "25"}
        ]"#;
        let a_items = parse_apibay_json(apibay).unwrap();
        assert_eq!(a_items.len(), 1);
        assert_eq!(a_items[0].title, "Daft Punk FLAC");
        assert_eq!(a_items[0].seeders, 25);
        assert!(a_items[0].link.contains("Daft+Punk+FLAC"));

        let bitsearch = r#"{
            "results": [
                {"title": "Алиса в стране чудес.mkv", "infohash": "11111111", "seeders": 99},
                {"title": "Алиса - Дудка (2022) FLAC", "infohash": "4EB0AE26", "seeders": 43}
            ]
        }"#;
        let b_items = parse_bitsearch_json(bitsearch).unwrap();
        assert_eq!(b_items.len(), 1);
        assert_eq!(b_items[0].seeders, 43);
        assert!(b_items[0].link.starts_with("magnet:?xt=urn:btih:4EB0AE26"));

        let (artist, title, album) =
            parse_torrent_track_meta("Алиса/1987 - БлокАда/04 - Воздух.mp3");
        assert_eq!(artist, "Алиса");
        assert_eq!(title, "Воздух");
        assert_eq!(album.as_deref(), Some("1987 - БлокАда"));
    }
}
