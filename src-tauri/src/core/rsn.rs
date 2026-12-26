use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use game_music_emu::GameMusicEmu;
use serde::{Deserialize, Serialize};

use crate::core::error::{Result, RipError};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RsnTrack {
    pub index: u32,
    pub name: String,
    pub duration_seconds: Option<u32>,
    /// SPC/track title from metadata when available.
    pub title: Option<String>,
    pub game: Option<String>,
    pub artist: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RsnProbeResult {
    pub path: String,
    pub format_name: String,
    pub tracks: Vec<RsnTrack>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RsnExtractRequest {
    pub source_path: String,
    pub track_indices: Vec<u32>,
    pub destination_dir: String,
    pub format: String, // "mp3" | "flac"
    pub bitrate_kbps: u32,
    /// Fallback render length when track length is unknown (seconds).
    pub default_duration_seconds: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RsnExtractedFile {
    pub track_index: u32,
    pub output_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RsnExtractResult {
    pub files: Vec<RsnExtractedFile>,
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn make_temp_dir(prefix: &str) -> Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("cd-da-ripper-{prefix}-{nanos}-{n}"));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn find_tool(name: &str) -> Option<PathBuf> {
    let candidates = [
        format!("/opt/homebrew/bin/{name}"),
        format!("/usr/local/bin/{name}"),
        format!("/usr/bin/{name}"),
        format!("/opt/local/bin/{name}"),
        format!(r"C:\Program Files\7-Zip\{name}.exe"),
        format!(r"C:\Program Files (x86)\7-Zip\{name}.exe"),
        format!(r"C:\Windows\System32\{name}.exe"),
    ];
    for candidate in candidates {
        let path = PathBuf::from(&candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let path = dir.join(name);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn require_tool(name: &str) -> Result<PathBuf> {
    find_tool(name).ok_or_else(|| {
        RipError::Other(format!(
            "{name} was not found. Install it and ensure it is on PATH (macOS: `brew install libarchive` for bsdtar, or `brew install p7zip`)."
        ))
    })
}

fn sanitize_name(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => out.push('_'),
            c if c.is_control() => out.push('_'),
            c => out.push(c),
        }
    }
    let trimmed = out.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        "track".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn is_rsn_archive(path: &Path) -> bool {
    // RSN is commonly a RAR archive (also sometimes 7z/zip) containing .spc files.
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    name.ends_with(".rsn") || name.ends_with(".rps") || name.ends_with(".rds")
}

fn extract_rsn_archive(source: &Path, dest: &Path) -> Result<()> {
    // Try bsdtar first (ships on macOS and Windows 10+). Then 7z/7zz.
    if let Some(bsdtar) = find_tool("bsdtar") {
        let output = Command::new(bsdtar)
            .arg("-xf")
            .arg(source)
            .arg("-C")
            .arg(dest)
            .output()
            .map_err(|e| RipError::Other(format!("Failed to run bsdtar: {e}")))?;
        if output.status.success() {
            return Ok(());
        }
        // Fall through to 7z if bsdtar can't handle this archive format (e.g. RAR5).
    }

    let seven_name = ["7zz", "7z", "7za"]
        .into_iter()
        .find_map(|n| find_tool(n).map(|p| (n, p)))
        .ok_or_else(|| {
            RipError::Other(
                "Could not extract this RSN archive. Install 7-Zip (`brew install p7zip` on macOS, or 7-Zip on Windows/Linux) and try again.".into(),
            )
        })?;
    let seven = seven_name.1;
    let out_arg = format!("-o{}", dest.to_string_lossy());
    let output = Command::new(seven)
        .arg("x")
        .arg("-y")
        .arg(out_arg)
        .arg(source)
        .output()
        .map_err(|e| RipError::Other(format!("Failed to run 7z: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(RipError::Other(if stderr.is_empty() {
            "Failed to extract RSN archive".into()
        } else {
            format!("Failed to extract RSN archive: {stderr}")
        }));
    }
    Ok(())
}

fn collect_spc_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    collect_spc_files_rec(dir, &mut files)?;
    // Ignore any entries that escaped the extraction directory (untrusted archive).
    let root = fs::canonicalize(dir)?;
    files.retain(|p| {
        fs::canonicalize(p)
            .map(|c| c.starts_with(&root))
            .unwrap_or(false)
    });
    files.sort_by(|a, b| {
        let an = a.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let bn = b.file_name().and_then(|s| s.to_str()).unwrap_or("");
        nat_cmp(an, bn)
    });
    Ok(files)
}

fn collect_spc_files_rec(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_spc_files_rec(&path, out)?;
        } else if path
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("spc"))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
    Ok(())
}

/// Simple natural-ish comparison for filenames like "01 Title.spc".
fn nat_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn key(s: &str) -> (Option<u64>, String) {
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i > 0 {
            let num = s[..i].parse::<u64>().ok();
            (num, s[i..].to_ascii_lowercase())
        } else {
            (None, s.to_ascii_lowercase())
        }
    }
    let (an, ar) = key(a);
    let (bn, br) = key(b);
    match (an, bn) {
        (Some(x), Some(y)) => x.cmp(&y).then(ar.cmp(&br)),
        _ => a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()),
    }
}

fn spc_track_info(path: &Path) -> (Option<String>, Option<String>, Option<String>, Option<u32>) {
    // Use game-music-emu to read track info/length when possible.
    let data = match fs::read(path) {
        Ok(d) => d,
        Err(_) => return (None, None, None, None),
    };
    let emu = match GameMusicEmu::from_data(&data, 44100) {
        Ok(e) => e,
        Err(_) => return (None, None, None, None),
    };
    let info = emu.track_info(0).ok();
    let title = info.as_ref().and_then(|i| {
        let s = i.song.trim();
        if s.is_empty() {
            None
        } else {
            Some(s.to_owned())
        }
    });
    let game = info.as_ref().and_then(|i| {
        let s = i.game.trim();
        if s.is_empty() {
            None
        } else {
            Some(s.to_owned())
        }
    });
    let artist = info.as_ref().and_then(|i| {
        let s = i.author.trim();
        if s.is_empty() {
            None
        } else {
            Some(s.to_owned())
        }
    });
    let duration = info.as_ref().and_then(|i| {
        if i.length > 0 {
            Some((i.length as u32 + 500) / 1000)
        } else if i.loop_length > 0 && i.intro_length > 0 {
            Some(((i.intro_length + i.loop_length) as u32 + 500) / 1000)
        } else {
            None
        }
    });
    (title, game, artist, duration)
}

pub fn probe_rsn(path: &str) -> Result<RsnProbeResult> {
    let source = Path::new(path);
    if !source.is_file() {
        return Err(RipError::Other(format!("File not found: {path}")));
    }

    // Accept either an RSN archive or a single SPC file.
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext == "spc" {
        let (title, game, artist, duration) = spc_track_info(source);
        let name = source
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("track")
            .to_owned();
        return Ok(RsnProbeResult {
            path: path.to_owned(),
            format_name: "SPC (SNES sound file)".into(),
            tracks: vec![RsnTrack {
                index: 0,
                name: name.clone(),
                duration_seconds: duration,
                title: title.or(Some(name)),
                game,
                artist,
            }],
            note: Some("SPC is a single SNES sound track. Select it to render to MP3/FLAC.".into()),
        });
    }

    if !is_rsn_archive(source) {
        return Err(RipError::Other(
            "Unsupported file type. Select an .rsn (or .spc) SNES music file.".into(),
        ));
    }

    let temp = make_temp_dir("rsn-probe")?;
    let result = (|| {
        extract_rsn_archive(source, &temp)?;
        let spcs = collect_spc_files(&temp)?;
        if spcs.is_empty() {
            return Err(RipError::Other(
                "No .spc tracks found inside this RSN archive.".into(),
            ));
        }

        let mut tracks = Vec::with_capacity(spcs.len());
        let mut common_game: Option<String> = None;
        let mut common_artist: Option<String> = None;
        for (i, spc_path) in spcs.iter().enumerate() {
            let (title, game, artist, duration) = spc_track_info(spc_path);
            if common_game.is_none() {
                common_game = game.clone();
            } else if common_game.as_deref() != game.as_deref() {
                common_game = Some(String::new()); // mixed
            }
            if common_artist.is_none() {
                common_artist = artist.clone();
            } else if common_artist.as_deref() != artist.as_deref() {
                common_artist = Some(String::new());
            }
            let fallback = spc_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("track")
                .to_owned();
            tracks.push(RsnTrack {
                index: i as u32,
                name: fallback.clone(),
                duration_seconds: duration,
                title: title.or(Some(fallback)),
                game,
                artist,
            });
        }

        let mut note_parts = vec![format!(
            "{} SPC track(s) found in RSN archive.",
            tracks.len()
        )];
        if let Some(g) = common_game.filter(|s| !s.is_empty()) {
            note_parts.push(format!("Game: {g}."));
        }
        if let Some(a) = common_artist.filter(|s| !s.is_empty()) {
            note_parts.push(format!("Artist: {a}."));
        }
        note_parts.push("Tracks with unknown length render using the default duration.".into());

        Ok(RsnProbeResult {
            path: path.to_owned(),
            format_name: "RSN (SNES SPC archive)".into(),
            tracks,
            note: Some(note_parts.join(" ")),
        })
    })();

    let _ = fs::remove_dir_all(&temp);
    result
}

fn render_spc_to_wav(spc_path: &Path, wav_path: &Path, default_secs: u32) -> Result<()> {
    let data = fs::read(spc_path)?;
    let mut emu = GameMusicEmu::from_data(&data, 44100)
        .map_err(|e| RipError::Other(format!("Failed to load SPC: {e}")))?;
    // Control duration/fade ourselves so GME's default 50 ms end-fade doesn't cut tracks short.
    emu.set_autoload_playback_limit(false);
    emu.start_track(0)
        .map_err(|e| RipError::Other(format!("Failed to start SPC track: {e}")))?;

    let info = emu.track_info(0).ok();
    let length_ms: i32 = info
        .as_ref()
        .and_then(|i| {
            if i.length > 0 {
                Some(i.length as i32)
            } else if i.intro_length > 0 && i.loop_length > 0 {
                Some((i.intro_length + i.loop_length * 2) as i32) // intro + 2 loops
            } else {
                None
            }
        })
        .unwrap_or((default_secs.max(5) as i32) * 1000);

    // Fade out last 8 seconds (or half the track for short ones).
    let fade_ms = (length_ms / 2).min(8000).max(1500);
    let fade_start = (length_ms - fade_ms).max(0);
    emu.set_fade(fade_start, fade_ms);

    let total_samples = ((length_ms as u64) * 44100 / 1000) as usize;
    let channels: usize = 2;
    let mut all: Vec<i16> = Vec::with_capacity(total_samples * channels);
    let mut buf = vec![0i16; 44100 / 10 * channels]; // 100ms chunks

    while all.len() < total_samples * channels && !emu.track_ended() {
        let remaining = total_samples * channels - all.len();
        let to_read = remaining.min(buf.len());
        // ensure whole frames
        let to_read = to_read - (to_read % channels);
        if to_read == 0 {
            break;
        }
        let slice = &mut buf[..to_read];
        emu.play(slice)
            .map_err(|e| RipError::Other(format!("SPC render error: {e}")))?;
        all.extend_from_slice(slice);
    }

    write_wav_i16_stereo(wav_path, 44100, &all)?;
    Ok(())
}

fn write_wav_i16_stereo(path: &Path, sample_rate: u32, samples: &[i16]) -> Result<()> {
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let byte_rate = sample_rate * channels as u32 * (bits_per_sample as u32 / 8);
    let block_align = channels * (bits_per_sample / 8);
    let data_len = (samples.len() * 2) as u32;
    let riff_size = 36 + data_len;

    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // pcm fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    fs::write(path, out)?;
    Ok(())
}

pub fn extract_rsn(request: &RsnExtractRequest) -> Result<RsnExtractResult> {
    if request.track_indices.is_empty() {
        return Err(RipError::Other("No tracks selected".into()));
    }
    let source = Path::new(&request.source_path);
    if !source.is_file() {
        return Err(RipError::Other(format!(
            "File not found: {}",
            request.source_path
        )));
    }

    let format = request.format.to_ascii_lowercase();
    if format != "mp3" && format != "flac" {
        return Err(RipError::Other("Format must be mp3 or flac".into()));
    }

    let out_dir = PathBuf::from(&request.destination_dir);
    fs::create_dir_all(&out_dir)?;
    let bitrate = request.bitrate_kbps.clamp(64, 320);
    let default_secs = request.default_duration_seconds.clamp(10, 900);

    // Resolve SPC files: either the file itself (single SPC) or extract RSN archive.
    let temp = make_temp_dir("rsn-extract")?;
    let (spc_files, base_name) = if source
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| e.eq_ignore_ascii_case("spc"))
        .unwrap_or(false)
    {
        (
            vec![source.to_path_buf()],
            source
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("track")
                .to_owned(),
        )
    } else {
        extract_rsn_archive(source, &temp)?;
        let files = collect_spc_files(&temp)?;
        if files.is_empty() {
            let _ = fs::remove_dir_all(&temp);
            return Err(RipError::Other(
                "No .spc tracks found inside this RSN archive.".into(),
            ));
        }
        let base = source
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("rsn")
            .to_owned();
        (files, base)
    };

    let mut result_files = Vec::new();
    let work = make_temp_dir("rsn-render")?;

    let res = (|| -> Result<RsnExtractResult> {
        for &idx in &request.track_indices {
            let spc_path = spc_files
                .get(idx as usize)
                .ok_or_else(|| RipError::Other(format!("Track index {idx} out of range")))?;
            let (title, game, _artist, _dur) = spc_track_info(spc_path);
            let fallback = spc_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("track");
            let name_part = title.unwrap_or_else(|| fallback.to_owned());
            let safe = sanitize_name(&name_part);
            let file_stem = format!("{} - {:02} - {}", sanitize_name(&base_name), idx + 1, safe);

            let wav_path = work.join(format!("{file_stem}.wav"));
            render_spc_to_wav(spc_path, &wav_path, default_secs)?;

            let out_path = out_dir.join(format!(
                "{file_stem}.{}",
                if format == "flac" { "flac" } else { "mp3" }
            ));
            encode_wav_to(&wav_path, &out_path, &format, bitrate, game.as_deref())?;
            let _ = fs::remove_file(&wav_path);

            result_files.push(RsnExtractedFile {
                track_index: idx,
                output_path: out_path.to_string_lossy().into_owned(),
            });
        }
        Ok(RsnExtractResult {
            files: result_files,
        })
    })();

    let _ = fs::remove_dir_all(&temp);
    let _ = fs::remove_dir_all(&work);
    res
}

fn encode_wav_to(
    wav: &Path,
    out: &Path,
    format: &str,
    bitrate_kbps: u32,
    album: Option<&str>,
) -> Result<()> {
    let ffmpeg = require_tool("ffmpeg")?;
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        wav.to_string_lossy().into_owned(),
        "-vn".into(),
    ];
    if format == "flac" {
        args.extend(["-c:a".into(), "flac".into()]);
    } else {
        args.extend([
            "-c:a".into(),
            "libmp3lame".into(),
            "-b:a".into(),
            format!("{}k", bitrate_kbps),
        ]);
    }
    // light metadata
    if let Some(game) = album {
        args.extend(["-metadata".into(), format!("album={game}")]);
    }
    args.push(out.to_string_lossy().into_owned());

    let output = Command::new(&ffmpeg)
        .args(&args)
        .output()
        .map_err(|e| RipError::Other(format!("Failed to run ffmpeg: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(RipError::Other(if stderr.is_empty() {
            "ffmpeg failed to encode rendered track".into()
        } else {
            format!("ffmpeg failed to encode rendered track: {stderr}")
        }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nat_orders_numeric_prefixes() {
        let mut names = vec!["10 b.spc", "2 a.spc", "1 z.spc"];
        names.sort_by(|a, b| nat_cmp(a, b));
        assert_eq!(names, vec!["1 z.spc", "2 a.spc", "10 b.spc"]);
    }
}
