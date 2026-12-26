use std::path::PathBuf;

use cd_da_ripper_lib::core::drive::{inspect_disc, list_drives, lookup_drive_offset};
use cd_da_ripper_lib::core::metadata::MetadataClient;
use cd_da_ripper_lib::core::models::{AudioFormat, RipOptions, RipProgress, RipStage};
use cd_da_ripper_lib::core::pipeline::rip_disc;
use cd_da_ripper_lib::core::verify::verification_http_client;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "cd-ripper-cli", version, about = "Headless CD-DA ripper with bit-perfect verification")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// List optical drives and whether they hold an audio CD
    Drives,
    /// Inspect the inserted disc and print its DiscIDs and TOC
    Inspect {
        #[arg(long)]
        drive: Option<String>,
    },
    /// Look up MusicBrainz releases for a CDTOC string
    Metadata { cdtoc: String },
    /// Look up a drive's read offset in the AccurateRip database
    Offset { vendor: String, model: String },
    /// Rip a disc to FLAC/MP3 with metadata, cover art, CUE sheet and log
    Rip {
        #[arg(long)]
        drive: Option<String>,
        #[arg(long, short = 'd')]
        dest: Option<String>,
        #[arg(long, value_enum, default_values_t = [FormatArg::Flac])]
        format: Vec<FormatArg>,
        /// Drive read offset correction in stereo samples (AccurateRip convention)
        #[arg(long, default_value_t = 0)]
        offset: i32,
        #[arg(long, default_value_t = true)]
        secure: bool,
        #[arg(long, default_value_t = true)]
        verify: bool,
        #[arg(long)]
        name: Option<String>,
    },
}

#[derive(clap::ValueEnum, Clone, Copy)]
enum FormatArg {
    Flac,
    Mp3,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Drives => {
            for drive in list_drives()? {
                println!("{}\taudio_cd={}", drive.path, drive.has_audio_cd);
            }
        }
        Commands::Inspect { drive } => {
            let (_, info, _) = inspect_disc(drive)?;
            println!("CDTOC: {}", info.cdtoc);
            println!("MusicBrainz DiscID: {}", info.musicbrainz_id);
            println!("AccurateRip ID: {}", info.accuraterip_id);
            println!("CTDB ID: {}", info.ctdb_id);
            println!("Tracks: {}", info.track_count);
        }
        Commands::Metadata { cdtoc } => {
            let toc = cdtoc::Toc::from_cdtoc(&cdtoc)?;
            let client = MetadataClient::new()?;
            let releases = client.lookup(&toc).await?;
            for r in releases {
                println!("{}\t{}\t{}\t(score {})", r.id, r.artist, r.title, r.score);
            }
        }
        Commands::Offset { vendor, model } => {
            let http = verification_http_client()?;
            match lookup_drive_offset(&http, &vendor, &model).await? {
                Some(offset) => println!("{offset}"),
                None => println!("not found"),
            }
        }
        Commands::Rip {
            drive,
            dest,
            format,
            offset,
            secure,
            verify,
            name,
        } => {
            let (source, info, toc) = inspect_disc(drive.clone())?;
            println!("CDTOC: {}", info.cdtoc);
            println!("MusicBrainz DiscID: {}", info.musicbrainz_id);
            println!("AccurateRip ID: {}", info.accuraterip_id);
            println!("CTDB ID: {}", info.ctdb_id);

            let client = MetadataClient::new()?;
            let (release, cover) = match client.lookup(&toc).await {
                Ok(mut releases) => {
                    let chosen = releases.remove(0);
                    let cover = client.fetch_cover(&chosen).await?;
                    println!("Release: {} — {}", chosen.artist, chosen.title);
                    (Some(chosen), cover)
                }
                Err(e) => {
                    eprintln!("Metadata lookup failed ({e}); ripping with generic track names");
                    (None, None)
                }
            };

            let mut options = RipOptions {
                offset_samples: offset,
                secure,
                verify,
                drive_path: drive.or(Some(info.drive_path)),
                ..Default::default()
            };
            if let Some(d) = dest {
                options.destination = PathBuf::from(d).to_string_lossy().into_owned();
            }
            if let Some(t) = name {
                options.naming_template = t;
            }
            options.formats = format
                .into_iter()
                .map(|f| match f {
                    FormatArg::Flac => AudioFormat::Flac,
                    FormatArg::Mp3 => AudioFormat::Mp3,
                })
                .collect();

            let result = rip_disc(&source, &toc, &options, release, cover, |p: RipProgress| {
                if p.stage != RipStage::Done {
                    eprint!("\r[{:>5.1}%] {}                    ", p.percent, p.message);
                }
            })
            .await?;
            eprintln!();
            println!("{}", result.log);
            println!("Output directory: {}", result.album_dir);
            for file in &result.files {
                println!("  {file}");
            }
        }
    }
    Ok(())
}
