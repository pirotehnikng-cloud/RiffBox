pub mod archive;
pub mod audius;
pub mod bandcamp;
pub mod deezer;
pub mod listenbrainz;
pub mod local;
pub mod musicbrainz;
pub mod torrent;
pub mod ytdlp;

pub use archive::ArchiveProvider;
pub use audius::AudiusProvider;
pub use bandcamp::BandcampProvider;
pub use deezer::DeezerProvider;
pub use listenbrainz::ListenBrainzRecommender;
pub use local::LocalLibraryProvider;
pub use musicbrainz::MusicBrainzCatalog;
pub use torrent::TorrentProvider;
pub use ytdlp::{download_ytdlp, is_ytdlp_available, YtDlpProvider};
