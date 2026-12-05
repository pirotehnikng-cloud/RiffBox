use clap::{Parser, Subcommand};
use riffbox_core::{MetadataCatalog, ProviderChain, Recommender, Track};
use riffbox_providers::{ListenBrainzRecommender, MusicBrainzCatalog, YtDlpProvider};
use std::io::{self, BufRead, Write};

#[derive(Parser)]
#[command(
    name = "riffbox",
    version,
    about = "RiffBox modular music streamer CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Search tracks in MusicBrainz metadata catalog
    Search {
        /// Search query (artist, track, or both)
        query: String,
        /// Maximum number of results
        #[arg(short, long, default_value_t = 5)]
        limit: usize,
    },
    /// Get track recommendations seeded by an artist via ListenBrainz
    Recommend {
        /// Seed artist name
        artist: String,
        /// Maximum number of recommendations
        #[arg(short, long, default_value_t = 10)]
        limit: usize,
    },
    /// Search MusicBrainz and resolve an audio stream URL via configured providers
    Resolve {
        /// Search query (artist and track title)
        query: String,
    },
}

fn format_duration(secs: Option<u32>) -> String {
    match secs {
        Some(s) => format!("{}:{:02}", s / 60, s % 60),
        None => "--:--".to_string(),
    }
}

fn print_tracks(tracks: &[Track]) {
    if tracks.is_empty() {
        println!("No tracks found.");
        return;
    }

    for (idx, track) in tracks.iter().enumerate() {
        let album = track.album.as_deref().unwrap_or("Single/Unknown");
        println!(
            "{:>2}. {} — {} [{}] ({})",
            idx + 1,
            track.artist,
            track.title,
            album,
            format_duration(track.duration_secs)
        );
    }
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    match cli.command {
        Some(cmd) => {
            if let Err(err) = run_command(cmd).await {
                eprintln!("Error: {err}");
                std::process::exit(1);
            }
        }
        None => {
            run_interactive().await;
        }
    }
}

async fn run_interactive() {
    println!("RiffBox v{} — Interactive Mode", env!("CARGO_PKG_VERSION"));
    println!("Commands:");
    println!("  search <query>       Search tracks on MusicBrainz");
    println!("  recommend <artist>   Get ListenBrainz recommendations");
    println!("  resolve <query>      Find audio stream URL (requires yt-dlp)");
    println!("  exit                 Close RiffBox");
    println!();

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    loop {
        print!("riffbox> ");
        let _ = stdout.flush();

        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(err) => {
                eprintln!("Input error: {err}");
                break;
            }
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if matches!(trimmed, "exit" | "quit" | "q") {
            break;
        }
        if trimmed == "help" {
            println!("Commands: search <query> | recommend <artist> | resolve <query> | exit");
            continue;
        }

        let (cmd_name, arg) = match trimmed.split_once(char::is_whitespace) {
            Some((c, rest)) => (c, rest.trim()),
            None => (trimmed, ""),
        };

        if arg.is_empty() {
            println!("Please provide an argument, e.g.: {cmd_name} Dire Straits");
            continue;
        }

        let cmd = match cmd_name {
            "search" => Commands::Search {
                query: arg.to_string(),
                limit: 5,
            },
            "recommend" => Commands::Recommend {
                artist: arg.to_string(),
                limit: 10,
            },
            "resolve" => Commands::Resolve {
                query: arg.to_string(),
            },
            _ => {
                println!("Unknown command '{cmd_name}'. Try: search, recommend, resolve, exit");
                continue;
            }
        };

        if let Err(err) = run_command(cmd).await {
            eprintln!("Error: {err}");
        }
        println!();
    }
}

async fn run_command(cmd: Commands) -> Result<(), Box<dyn std::error::Error>> {
    match cmd {
        Commands::Search { query, limit } => {
            let catalog = MusicBrainzCatalog::new()?;
            let tracks = catalog.search_tracks(&query, limit).await?;
            print_tracks(&tracks);
        }
        Commands::Recommend { artist, limit } => {
            let recommender = ListenBrainzRecommender::new()?;
            let seed = Track {
                mbid: None,
                title: String::new(),
                artist,
                album: None,
                duration_secs: None,
            };
            let tracks = recommender.recommend(&[seed], limit).await?;
            print_tracks(&tracks);
        }
        Commands::Resolve { query } => {
            let catalog = MusicBrainzCatalog::new()?;
            let tracks = catalog.search_tracks(&query, 1).await?;
            let Some(track) = tracks.into_iter().next() else {
                println!("No matching track found in MusicBrainz for '{query}'.");
                return Ok(());
            };

            println!(
                "Matched: {} — {} ({})",
                track.artist,
                track.title,
                format_duration(track.duration_secs)
            );

            let chain = ProviderChain::new(vec![Box::new(YtDlpProvider::default())]);
            let stream = chain.resolve(&track).await?;
            println!("Provider: {}", stream.provider);
            println!(
                "Codec: {} | Bitrate: {} kbps",
                stream.codec.as_deref().unwrap_or("unknown"),
                stream
                    .bitrate_kbps
                    .map(|b| b.to_string())
                    .unwrap_or_else(|| "?".to_string())
            );
            println!("Stream URI: {}", stream.uri);
        }
    }

    Ok(())
}
