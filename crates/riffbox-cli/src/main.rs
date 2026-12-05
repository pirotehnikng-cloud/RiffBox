use riffbox_core::Track;

#[tokio::main]
async fn main() {
    let sample = Track {
        mbid: None,
        title: "Init".to_string(),
        artist: "RiffBox".to_string(),
        album: None,
        duration_secs: None,
    };

    println!(
        "RiffBox v{} initialized ({} - {})",
        env!("CARGO_PKG_VERSION"),
        sample.artist,
        sample.title
    );
}
