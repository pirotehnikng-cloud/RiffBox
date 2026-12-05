pub mod deezer;
pub mod listenbrainz;
pub mod musicbrainz;
pub mod ytdlp;

pub use deezer::DeezerProvider;
pub use listenbrainz::ListenBrainzRecommender;
pub use musicbrainz::MusicBrainzCatalog;
pub use ytdlp::YtDlpProvider;
