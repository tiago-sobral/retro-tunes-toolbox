use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lofty::config::WriteOptions;
use lofty::prelude::*;
use lofty::tag::{Tag, TagType};
use serde::{Deserialize, Serialize};

use crate::core::encode::encode_pcm;
use crate::core::error::{Result, RipError};
use crate::core::models::AudioFormat;

const SAMPLE_RATE: u32 = 44_100;
const BYTES_PER_FRAME: usize = 4; // s16le stereo
const TAIL_SECONDS: f64 = 1.5;
const DEFAULT_TEMPO_US: u32 = 500_000; // 120 BPM
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MidiProbeResult {
    pub path: String,
    pub format_name: String,
    pub title: Option<String>,
    pub duration_seconds: Option<u32>,
    pub tracks: u16,
    pub tempo_bpm: Option<u32>,
    /// SoundFont that will be used for rendering (auto-detected or selected).
    pub soundfont: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MidiExtractRequest {
    pub source_path: String,
    pub destination_dir: String,
    pub format: String, // "mp3" | "flac"
    pub soundfont_path: Option<String>,
    /// FluidSynth master gain (0.05–4.0).
    pub gain: f32,
    /// MP3 VBR quality (0 best–9) for LAME; ignored for FLAC.
    pub mp3_vbr_quality: u8,
    /// Max render length in seconds (0 = 600s safety cap).
    pub max_duration_seconds: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MidiExtractResult {
    pub output_path: String,
    pub format_name: String,
    pub title: Option<String>,
    pub soundfont: String,
}

#[derive(Debug, Clone, Copy)]
struct MidiHeader {
    format: u16,
    tracks: u16,
}

#[derive(Debug, Clone)]
struct MidiSummary {
    header: MidiHeader,
    title: Option<String>,
    duration_seconds: Option<f64>,
    tempo_bpm: Option<u32>,
}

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
        format!(r"C:\Program Files\FluidSynth\bin\{name}.exe"),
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

fn require_tool(name: &str, hint: &str) -> Result<PathBuf> {
    find_tool(name).ok_or_else(|| RipError::Other(format!("{name} was not found. {hint}")))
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
        "midi".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn is_soundfont_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    if !matches!(ext.as_str(), "sf2" | "sf3" | "dls") {
        return false;
    }
    // Skip the decorative symlinks shipped with some Homebrew SoundFont packages.
    !path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with('■'))
}

fn soundfont_priority(path: &Path) -> u8 {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("sf2") => 0,
        Some("sf3") => 1,
        Some("dls") => 2,
        _ => 3,
    }
}

/// Locate a usable SoundFont automatically. An explicit `FLUIDSYNTH_SOUNDFONT`
/// environment variable (file or directory) takes precedence.
pub fn default_soundfont() -> Option<PathBuf> {
    if let Some(env_path) = std::env::var_os("FLUIDSYNTH_SOUNDFONT") {
        let p = PathBuf::from(env_path);
        if is_soundfont_file(&p) {
            return Some(p);
        }
        if p.is_dir() {
            if let Some(found) = scan_soundfont_dir(&p) {
                return Some(found);
            }
        }
    }

    let mut dirs: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "macos")]
    {
        dirs.push("/opt/homebrew/share/fluid-synth/sf2".into());
        dirs.push("/usr/local/share/fluid-synth/sf2".into());
        dirs.push("/Library/Application Support/FluidSynth/sf2".into());
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(app_data) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(app_data).join("fluid-synth/sf2"));
        }
        dirs.push(r"C:\Program Files\FluidSynth\sf2".into());
    }
    #[cfg(target_os = "linux")]
    {
        dirs.push("/usr/share/soundfonts".into());
        dirs.push("/usr/share/sounds/sf2".into());
        dirs.push("/usr/local/share/soundfonts".into());
    }
    if let Some(data) = dirs::data_dir() {
        dirs.push(data.join("fluid-synth/sf2"));
        dirs.push(data.join("FluidSynth/sf2"));
    }
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join("Downloads"));
    }

    let mut candidates = Vec::new();
    for dir in dirs {
        if let Some(found) = scan_soundfont_dir(&dir) {
            candidates.push(found);
        }
    }
    candidates.sort_by(|a, b| {
        let a_link = fs::symlink_metadata(a).is_ok_and(|m| m.file_type().is_symlink());
        let b_link = fs::symlink_metadata(b).is_ok_and(|m| m.file_type().is_symlink());
        soundfont_priority(a)
            .cmp(&soundfont_priority(b))
            .then(a_link.cmp(&b_link))
            .then(a.cmp(b))
    });
    candidates.into_iter().next()
}

fn scan_soundfont_dir(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_soundfont_file(p))
        .collect();
    candidates.sort_by(|a, b| {
        let a_link = fs::symlink_metadata(a).is_ok_and(|m| m.file_type().is_symlink());
        let b_link = fs::symlink_metadata(b).is_ok_and(|m| m.file_type().is_symlink());
        soundfont_priority(a)
            .cmp(&soundfont_priority(b))
            .then(a_link.cmp(&b_link))
            .then(a.cmp(b))
    });
    candidates.into_iter().next()
}

fn resolve_soundfont(preferred: Option<&str>) -> Result<PathBuf> {
    if let Some(path) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(path);
        if !p.is_file() {
            return Err(RipError::Other(format!("SoundFont not found: {path}")));
        }
        return Ok(p);
    }
    default_soundfont().ok_or_else(|| {
        RipError::Other(
            "No SoundFont (.sf2/.sf3/.dls) found. Choose a SoundFont file, set FLUIDSYNTH_SOUNDFONT, or install fluid-synth (macOS: `brew install fluid-synth`, which includes VintageDreamsWaves-v2.sf2).".into(),
        )
    })
}

fn read_u16(data: &[u8], pos: usize) -> Result<u16> {
    let bytes = data
        .get(pos..pos + 2)
        .ok_or_else(|| RipError::Other("truncated MIDI header".into()))?;
    Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], pos: usize) -> Result<u32> {
    let bytes = data
        .get(pos..pos + 4)
        .ok_or_else(|| RipError::Other("truncated MIDI chunk header".into()))?;
    Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_vlv(data: &[u8], pos: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    for _ in 0..4 {
        let byte = *data
            .get(*pos)
            .ok_or_else(|| RipError::Other("truncated MIDI variable-length value".into()))?;
        *pos += 1;
        value = (value << 7) | (byte & 0x7f) as u64;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(RipError::Other("invalid MIDI variable-length value".into()))
}

fn parse_track(data: &[u8]) -> Result<(u64, Option<String>, Vec<(u64, u32)>)> {
    let mut pos = 0usize;
    let mut tick = 0u64;
    let mut running_status: Option<u8> = None;
    let mut title: Option<String> = None;
    let mut tempos = Vec::new();

    while pos < data.len() {
        let delta = read_vlv(data, &mut pos)?;
        tick = tick
            .checked_add(delta)
            .ok_or_else(|| RipError::Other("MIDI tick overflow".into()))?;
        let status = match data.get(pos) {
            Some(&b) if b & 0x80 != 0 => {
                pos += 1;
                running_status = Some(b);
                b
            }
            Some(_) => running_status.ok_or_else(|| {
                RipError::Other("MIDI running status without a status byte".into())
            })?,
            None => return Err(RipError::Other("truncated MIDI track".into())),
        };

        if status == 0xFF {
            let meta_type = *data
                .get(pos)
                .ok_or_else(|| RipError::Other("truncated MIDI meta event".into()))?;
            pos += 1;
            let len = read_vlv(data, &mut pos)? as usize;
            let end = pos
                .checked_add(len)
                .ok_or_else(|| RipError::Other("invalid MIDI meta event length".into()))?;
            let payload = data
                .get(pos..end)
                .ok_or_else(|| RipError::Other("truncated MIDI meta event".into()))?;
            pos = end;
            match meta_type {
                0x03 if title.is_none() => {
                    let s = String::from_utf8_lossy(payload).trim().to_owned();
                    if !s.is_empty() {
                        title = Some(s);
                    }
                }
                0x51 if payload.len() == 3 => {
                    let us = ((payload[0] as u32) << 16)
                        | ((payload[1] as u32) << 8)
                        | payload[2] as u32;
                    if us > 0 {
                        tempos.push((tick, us));
                    }
                }
                0x2F => break,
                _ => {}
            }
        } else if status == 0xF0 || status == 0xF7 {
            let len = read_vlv(data, &mut pos)? as usize;
            let end = pos
                .checked_add(len)
                .ok_or_else(|| RipError::Other("invalid MIDI sysex length".into()))?;
            if end > data.len() {
                return Err(RipError::Other("truncated MIDI sysex event".into()));
            }
            pos = end;
        } else {
            let length = match status & 0xF0 {
                0xC0 | 0xD0 => 1,
                0x80..=0xEF => 2,
                _ => {
                    return Err(RipError::Other(format!(
                        "unsupported MIDI status byte 0x{status:02x}"
                    )));
                }
            };
            let end = pos + length;
            if end > data.len() {
                return Err(RipError::Other("truncated MIDI channel event".into()));
            }
            pos = end;
        }
    }
    Ok((tick, title, tempos))
}

fn compute_duration(ticks: u64, division: u16, tempos: &[(u64, u32)]) -> Option<f64> {
    if ticks == 0 {
        return Some(0.0);
    }
    if division & 0x8000 != 0 {
        let fps = (-( (division as i16) >> 8 )) as u32;
        let ticks_per_frame = (division & 0xff) as u64;
        if fps == 0 || ticks_per_frame == 0 {
            return None;
        }
        return Some(ticks as f64 / (fps as f64 * ticks_per_frame as f64));
    }

    let tpq = division as u64;
    let mut micros = 0u128;
    let mut cursor = 0u64;
    let mut tempo = DEFAULT_TEMPO_US;
    for &(at, new_tempo) in tempos {
        if at > ticks {
            break;
        }
        if at > cursor {
            micros += (at - cursor) as u128 * tempo as u128;
            cursor = at;
        }
        tempo = new_tempo;
    }
    if cursor < ticks {
        micros += (ticks - cursor) as u128 * tempo as u128;
    }
    Some(micros as f64 / (tpq as f64 * 1_000_000.0))
}

fn parse_midi(data: &[u8]) -> Result<MidiSummary> {
    if data.len() < 14 || &data[..4] != b"MThd" {
        return Err(RipError::Other("Not a Standard MIDI File (missing MThd header)".into()));
    }
    let header_len = read_u32(data, 4)? as usize;
    let header_end = 8usize
        .checked_add(header_len)
        .ok_or_else(|| RipError::Other("invalid MIDI header length".into()))?;
    if header_len < 6 || header_end > data.len() {
        return Err(RipError::Other("invalid MIDI header length".into()));
    }
    let format = read_u16(data, 8)?;
    let tracks = read_u16(data, 10)?;
    let division = read_u16(data, 12)?;
    if format > 2 {
        return Err(RipError::Other(format!("unsupported MIDI format {format}")));
    }
    if tracks == 0 || division == 0 {
        return Err(RipError::Other("invalid MIDI track count or division".into()));
    }

    let mut pos = header_end;
    let mut total_ticks = 0u64;
    let mut title = None;
    let mut tempo_events = Vec::new();
    let mut found = 0u16;

    while found < tracks && pos + 8 <= data.len() {
        let tag = &data[pos..pos + 4];
        let len = read_u32(data, pos + 4)? as usize;
        pos += 8;
        let end = pos
            .checked_add(len)
            .ok_or_else(|| RipError::Other("invalid MIDI chunk length".into()))?;
        if end > data.len() {
            return Err(RipError::Other("truncated MIDI chunk".into()));
        }
        if tag == b"MTrk" {
            let (last_tick, track_title, mut tempos) = parse_track(&data[pos..end])?;
            total_ticks = total_ticks.max(last_tick);
            if title.is_none() {
                title = track_title;
            }
            tempo_events.append(&mut tempos);
            found += 1;
        }
        pos = end;
    }
    if found < tracks {
        return Err(RipError::Other(format!(
            "truncated MIDI file: expected {tracks} tracks, found {found}"
        )));
    }

    tempo_events.sort_by_key(|(tick, _)| *tick);
    let first_tempo = tempo_events
        .first()
        .map(|(_, us)| *us as f64)
        .unwrap_or(DEFAULT_TEMPO_US as f64);
    let tempo_bpm = (60_000_000.0 / first_tempo).round() as u32;
    let duration_seconds = compute_duration(total_ticks, division, &tempo_events);

    Ok(MidiSummary {
        header: MidiHeader { format, tracks },
        title,
        duration_seconds,
        tempo_bpm: Some(tempo_bpm),
    })
}

fn format_name_for(path: &Path, header: MidiHeader) -> String {
    let kind = if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("kar"))
    {
        "MIDI Karaoke"
    } else {
        "Standard MIDI File"
    };
    format!("{kind} (format {})", header.format)
}

/// Inspect a Standard MIDI File without rendering it.
pub fn probe_midi(path: &str, soundfont_path: Option<&str>) -> Result<MidiProbeResult> {
    let source = Path::new(path);
    if !source.is_file() {
        return Err(RipError::Other(format!("File not found: {path}")));
    }
    let data = fs::read(source)?;
    let summary = parse_midi(&data)?;
    let title = summary.title.or_else(|| {
        source
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_owned)
    });

    let note = if find_tool("fluidsynth").is_none() {
        Some(
            "fluidsynth was not found. Install it (`brew install fluid-synth` on macOS) before rendering.".into(),
        )
    } else {
        match resolve_soundfont(soundfont_path) {
            Ok(sf) => Some(format!(
                "SoundFont: {}",
                sf.file_name().and_then(|n| n.to_str()).unwrap_or("custom")
            )),
            Err(_) => Some(
                "No SoundFont selected. Choose a .sf2/.sf3 file or set FLUIDSYNTH_SOUNDFONT.".into(),
            ),
        }
    };

    Ok(MidiProbeResult {
        path: path.to_owned(),
        format_name: format_name_for(source, summary.header),
        title,
        duration_seconds: summary.duration_seconds.map(|s| s.round() as u32),
        tracks: summary.header.tracks,
        tempo_bpm: summary.tempo_bpm,
        soundfont: resolve_soundfont(soundfont_path)
            .ok()
            .map(|p| p.to_string_lossy().into_owned()),
        note,
    })
}

fn render_midi_to_pcm(
    source: &Path,
    soundfont: &Path,
    gain: f32,
    max_frames: usize,
    expected_seconds: Option<f64>,
) -> Result<Vec<u8>> {
    let fluidsynth = require_tool(
        "fluidsynth",
        "Install FluidSynth (macOS: `brew install fluid-synth`, Linux: `apt install fluidsynth`, Windows: https://www.fluidsynth.org/).",
    )?;

    let temp = make_temp_dir("midi-render")?;
    let raw_path = temp.join("render.raw");
    let gain_str = format!("{:.2}", gain.clamp(0.05, 4.0));

    let output = Command::new(&fluidsynth)
        .args(["-q", "-i", "-n", "-F"])
        .arg(&raw_path)
        .args([
            "-T",
            "raw",
            "-O",
            "s16",
            "-E",
            "little",
            "-r",
            &SAMPLE_RATE.to_string(),
            "-L",
            "1",
            "-g",
            &gain_str,
        ])
        .arg(soundfont)
        .arg(source)
        .output()
        .map_err(|e| RipError::Other(format!("Failed to run fluidsynth: {e}")))?;

    let result = (|| -> Result<Vec<u8>> {
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(RipError::Other(if stderr.is_empty() {
                "fluidsynth failed to render MIDI".into()
            } else {
                format!("fluidsynth failed to render MIDI: {stderr}")
            }));
        }
        let raw = fs::read(&raw_path)?;
        let mut frames = raw.len() / BYTES_PER_FRAME;
        // fluidsynth renders a reverb/decay tail after the last MIDI event;
        // trim to a short natural tail (and the configured safety cap).
        if let Some(secs) = expected_seconds {
            let target = ((secs + TAIL_SECONDS) * SAMPLE_RATE as f64).ceil() as usize;
            frames = frames.min(target);
        }
        frames = frames.min(max_frames);
        if frames == 0 {
            return Err(RipError::Other("fluidsynth rendered no audio".into()));
        }
        Ok(raw[..frames * BYTES_PER_FRAME].to_vec())
    })();

    let _ = fs::remove_dir_all(&temp);
    result
}

fn write_title_tag(path: &Path, title: &str) -> Result<()> {
    let tag_type = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("flac") => TagType::VorbisComments,
        Some("mp3") => TagType::Id3v2,
        _ => return Ok(()),
    };
    let mut tag = Tag::new(tag_type);
    tag.set_title(title.to_owned());
    tag.save_to_path(path, WriteOptions::default())?;
    Ok(())
}

/// Render a MIDI file with FluidSynth + a SoundFont and encode it as MP3 or FLAC.
pub fn extract_midi(request: &MidiExtractRequest) -> Result<MidiExtractResult> {
    let source = Path::new(&request.source_path);
    if !source.is_file() {
        return Err(RipError::Other(format!(
            "File not found: {}",
            request.source_path
        )));
    }
    let format = request.format.to_ascii_lowercase();
    let audio_format = match format.as_str() {
        "flac" => AudioFormat::Flac,
        "mp3" => AudioFormat::Mp3,
        _ => return Err(RipError::Other("Format must be mp3 or flac".into())),
    };
    let soundfont = resolve_soundfont(request.soundfont_path.as_deref())?;
    let data = fs::read(source)?;
    let summary = parse_midi(&data)?;
    let title = summary
        .title
        .or_else(|| source.file_stem().and_then(|s| s.to_str()).map(str::to_owned));

    let out_dir = PathBuf::from(&request.destination_dir);
    fs::create_dir_all(&out_dir)?;
    let base = sanitize_name(title.as_deref().unwrap_or("midi"));
    let out_path = out_dir.join(format!("{base}.{format}"));

    let max_secs = if request.max_duration_seconds == 0 {
        600
    } else {
        request.max_duration_seconds.clamp(5, 3600)
    };
    let pcm = render_midi_to_pcm(
        source,
        &soundfont,
        request.gain,
        (max_secs as u64 * SAMPLE_RATE as u64) as usize,
        summary.duration_seconds,
    )?;

    encode_pcm(&pcm, audio_format, &out_path, 5, request.mp3_vbr_quality)?;
    if let Some(t) = &title {
        let _ = write_title_tag(&out_path, t);
    }

    Ok(MidiExtractResult {
        output_path: out_path.to_string_lossy().into_owned(),
        format_name: format_name_for(source, summary.header),
        title,
        soundfont: soundfont.to_string_lossy().into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vlq(n: u64) -> Vec<u8> {
        let mut out = vec![(n & 0x7f) as u8];
        let mut v = n >> 7;
        while v > 0 {
            out.insert(0, 0x80 | (v & 0x7f) as u8);
            v >>= 7;
        }
        out
    }

    fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(data);
        out
    }

    fn sample_midi() -> Vec<u8> {
        let mut track = Vec::new();
        track.extend(vlq(0));
        track.extend([0xff, 0x51, 0x03, 0x07, 0xa1, 0x20]); // 120 BPM
        track.extend(vlq(0));
        track.extend([0xff, 0x03, 0x05]);
        track.extend(b"Hello");
        track.extend(vlq(0));
        track.extend([0x90, 0x3c, 0x64]);
        track.extend(vlq(96)); // 1 quarter = 0.5s at 120 BPM
        track.extend([0x80, 0x3c, 0x00]);
        track.extend(vlq(0));
        track.extend([0xff, 0x2f, 0x00]);

        let mut header = Vec::new();
        header.extend_from_slice(&0u16.to_be_bytes()); // format 0
        header.extend_from_slice(&1u16.to_be_bytes()); // 1 track
        header.extend_from_slice(&96u16.to_be_bytes()); // 96 ticks per quarter
        let mut mid = chunk(b"MThd", &header);
        mid.extend(chunk(b"MTrk", &track));
        mid
    }

    #[test]
    fn parses_midi_header_title_tempo_and_duration() {
        let summary = parse_midi(&sample_midi()).unwrap();
        assert_eq!(summary.header.format, 0);
        assert_eq!(summary.header.tracks, 1);
        assert_eq!(summary.title.as_deref(), Some("Hello"));
        assert_eq!(summary.tempo_bpm, Some(120));
        assert!((summary.duration_seconds.unwrap() - 0.5).abs() < 0.001);
    }

    #[test]
    fn parses_tempo_changes() {
        let mut track = Vec::new();
        track.extend(vlq(0));
        track.extend([0xff, 0x51, 0x03, 0x07, 0xa1, 0x20]); // 120 BPM: 500ms/quarter
        track.extend(vlq(96));
        track.extend([0xff, 0x51, 0x03, 0x03, 0xd0, 0x90]); // 240 BPM: 250ms/quarter
        track.extend(vlq(96));
        track.extend([0xff, 0x2f, 0x00]);
        let mut header = Vec::new();
        header.extend_from_slice(&0u16.to_be_bytes());
        header.extend_from_slice(&1u16.to_be_bytes());
        header.extend_from_slice(&96u16.to_be_bytes());
        let mut mid = chunk(b"MThd", &header);
        mid.extend(chunk(b"MTrk", &track));

        let summary = parse_midi(&mid).unwrap();
        assert!((summary.duration_seconds.unwrap() - 0.75).abs() < 0.001);
    }

    #[test]
    fn rejects_non_midi_data() {
        assert!(parse_midi(b"not a midi file at all").is_err());
    }

    #[test]
    fn computes_smpte_duration() {
        // 25 fps, 40 ticks per frame => 1 second per 1000 ticks
        assert!((compute_duration(1000, 0xe728, &[]).unwrap() - 1.0).abs() < 0.001);
    }

    #[test]
    fn renders_midi_to_flac_and_mp3_when_tools_available() {
        if find_tool("fluidsynth").is_none() || default_soundfont().is_none() {
            eprintln!("skipping MIDI render test: fluidsynth or SoundFont not installed");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let midi_path = dir.path().join("sample.mid");
        fs::write(&midi_path, sample_midi()).unwrap();

        for format in ["flac", "mp3"] {
            let res = extract_midi(&MidiExtractRequest {
                source_path: midi_path.to_string_lossy().into_owned(),
                destination_dir: dir.path().to_string_lossy().into_owned(),
                format: format.into(),
                soundfont_path: None,
                gain: 0.5,
                mp3_vbr_quality: 5,
                max_duration_seconds: 30,
            })
            .unwrap();
            let bytes = fs::read(&res.output_path).unwrap();
            assert!(bytes.len() > 100, "{format} output too small");
            if format == "flac" {
                assert_eq!(&bytes[..4], b"fLaC");
            } else {
                assert!(bytes.starts_with(b"ID3") || bytes.starts_with(&[0xff, 0xfb]));
            }
        }
    }
}
