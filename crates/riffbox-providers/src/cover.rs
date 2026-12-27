use reqwest::{Client, Proxy};
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
struct DeezerCoverSearch {
    #[serde(default)]
    data: Vec<DeezerCoverItem>,
}

#[derive(Deserialize)]
struct DeezerCoverItem {
    album: Option<DeezerAlbumCover>,
}

#[derive(Deserialize)]
struct DeezerAlbumCover {
    cover_medium: Option<String>,
    cover: Option<String>,
}

/// Fetches album cover image bytes from Deezer public search API.
pub async fn fetch_album_cover(
    artist: &str,
    title: &str,
    proxy_url: Option<&str>,
) -> Option<Vec<u8>> {
    let q = format!("{} {}", artist.trim(), title.trim());
    let q = q.trim();
    if q.is_empty() || artist.eq_ignore_ascii_case("torrent") {
        return None;
    }

    let mut builder = Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("RiffBox/0.12");
    if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(proxy) = Proxy::all(url) {
            builder = builder.proxy(proxy);
        }
    }
    let client = builder.build().ok()?;

    let resp = client
        .get("https://api.deezer.com/search")
        .query(&[("q", q), ("limit", "1")])
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let parsed: DeezerCoverSearch = resp.json().await.ok()?;
    let album = parsed.data.into_iter().next()?.album?;
    let cover_url = album.cover_medium.or(album.cover)?;

    let img_resp = client.get(&cover_url).send().await.ok()?;
    if !img_resp.status().is_success() {
        return None;
    }
    let bytes = img_resp.bytes().await.ok()?;
    (bytes.len() > 128).then(|| bytes.to_vec())
}
