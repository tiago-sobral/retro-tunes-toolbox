use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::core::error::{Result, RipError};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XmpProbeResult {
    pub path: String,
    pub format_name: String,
    pub title: Option<String>,
    pub duration_seconds: Option<u32>,
    pub channels: Option<u32>,
    pub instruments: Option<u32>,
    pub patterns: Option<u32>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XmpExtractRequest {
    pub source_path: String,
    pub destination_dir: String,
    pub format: String, // "mp3" | "flac" | "wav"
    pub bitrate_kbps: u32,
    /// Max render length in seconds (0 = no limit, but we cap to avoid runaway).
    pub max_duration_seconds: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XmpExtractResult {
    pub output_path: String,
    pub format_name: String,
    pub title: Option<String>,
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
        "module".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn parse_duration_to_seconds(s: &str) -> Option<u32> {
    // formats like "3min42s", "0min05s", "42s"
    let s = s.trim();
    let mut mins: u32 = 0;
    let mut secs: u32 = 0;
    if let Some((m, rest)) = s.split_once("min") {
        mins = m.trim().parse().ok()?;
        let rest = rest.trim().trim_end_matches('s');
        if !rest.is_empty() {
            secs = rest.parse().ok()?;
        }
    } else if let Some(num) = s.strip_suffix('s') {
        secs = num.trim().parse().ok()?;
    } else {
        return None;
    }
    Some(mins * 60 + secs)
}

fn parse_xmp_info(output: &str, path: &str) -> XmpProbeResult {
    let mut format_name = String::new();
    let mut title: Option<String> = None;
    let mut duration_seconds: Option<u32> = None;
    let mut channels: Option<u32> = None;
    let mut instruments: Option<u32> = None;
    let mut patterns: Option<u32> = None;

    for line in output.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("Module name") {
            let v = v.trim().trim_start_matches(':').trim();
            if !v.is_empty() && v != "-" {
                title = Some(v.to_string());
            }
        } else if let Some(v) = line.strip_prefix("Module type") {
            let v = v.trim().trim_start_matches(':').trim();
            if !v.is_empty() {
                format_name = v.to_string();
            }
        } else if let Some(v) = line.strip_prefix("Duration") {
            let v = v.trim().trim_start_matches(':').trim();
            duration_seconds = parse_duration_to_seconds(v);
        } else if let Some(v) = line.strip_prefix("Channels") {
            channels = v.trim().trim_start_matches(':').trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("Instruments") {
            instruments = v.trim().trim_start_matches(':').trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("Stored patterns") {
            patterns = v.trim().trim_start_matches(':').trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("Patterns") {
            // fallback if "Stored patterns" not present
            if patterns.is_none() {
                patterns = v.trim().trim_start_matches(':').trim().parse().ok();
            }
        }
    }

    XmpProbeResult {
        path: path.to_owned(),
        format_name: if format_name.is_empty() {
            "Module".to_owned()
        } else {
            format_name
        },
        title,
        duration_seconds,
        channels,
        instruments,
        patterns,
        note: None,
    }
}

pub fn probe_module(path: &str) -> Result<XmpProbeResult> {
    let source = Path::new(path);
    if !source.is_file() {
        return Err(RipError::Other(format!("File not found: {path}")));
    }
    let xmp = require_tool(
        "xmp",
        "Install xmp (Extended Module Player), e.g. `brew install xmp` on macOS.",
    )?;

    // --load-only loads and prints module info then exits; -q reduces noise.
    let output = Command::new(&xmp)
        .args(["--load-only", "-q"])
        .arg(source)
        .output()
        .map_err(|e| RipError::Other(format!("Failed to run xmp: {e}")))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}\n{stderr}");

    if !output.status.success() {
        // xmp sometimes still prints info; but if it truly failed, report.
        let lower = combined.to_lowercase();
        if lower.contains("error loading") || lower.contains("can't load") || lower.contains("not recognized") {
            let msg = stderr.trim().lines().last().unwrap_or("xmp could not load this module").trim();
            return Err(RipError::Other(msg.to_string()));
        }
    }

    let mut info = parse_xmp_info(&combined, path);
    if info.title.is_none() {
        info.title = source
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_owned());
    }
    Ok(info)
}

pub fn extract_module(request: &XmpExtractRequest) -> Result<XmpExtractResult> {
    let source = Path::new(&request.source_path);
    if !source.is_file() {
        return Err(RipError::Other(format!(
            "File not found: {}",
            request.source_path
        )));
    }
    let xmp = require_tool(
        "xmp",
        "Install xmp (Extended Module Player), e.g. `brew install xmp` on macOS.",
    )?;

    let format = request.format.to_ascii_lowercase();
    if !matches!(format.as_str(), "mp3" | "flac" | "wav") {
        return Err(RipError::Other("Format must be mp3, flac, or wav".into()));
    }

    let out_dir = PathBuf::from(&request.destination_dir);
    fs::create_dir_all(&out_dir)?;

    let probe = probe_module(&request.source_path)?;
    let base = sanitize_name(
        probe
            .title
            .as_deref()
            .or_else(|| source.file_stem().and_then(|s| s.to_str()))
            .unwrap_or("module"),
    );
    let out_path = out_dir.join(format!("{base}.{format}"));

    // Render to a temp WAV via xmp, then encode if needed.
    let temp = make_temp_dir("xmp-render")?;
    let temp_wav = temp.join("render.wav");

    let mut cmd = Command::new(&xmp);
    cmd.args(["-q", "--nocmd", "-d", "wav", "-o"]);
    cmd.arg(&temp_wav);
    // Cap duration to avoid infinite/very long modules hanging forever.
    let max_secs = if request.max_duration_seconds == 0 {
        600u32
    } else {
        request.max_duration_seconds.clamp(5, 3600)
    };
    cmd.args(["-t", &max_secs.to_string()]);
    cmd.arg(source);

    let output = cmd
        .output()
        .map_err(|e| RipError::Other(format!("Failed to run xmp: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let _ = fs::remove_dir_all(&temp);
        return Err(RipError::Other(if stderr.is_empty() {
            "xmp failed to render module".into()
        } else {
            format!("xmp failed to render module: {stderr}")
        }));
    }
    if !temp_wav.is_file() {
        let _ = fs::remove_dir_all(&temp);
        return Err(RipError::Other("xmp did not produce a WAV output".into()));
    }

    let result = if format == "wav" {
        fs::copy(&temp_wav, &out_path)?;
        Ok(())
    } else {
        encode_wav_to(&temp_wav, &out_path, &format, request.bitrate_kbps.clamp(64, 320))
    };

    let _ = fs::remove_dir_all(&temp);
    result?;

    Ok(XmpExtractResult {
        output_path: out_path.to_string_lossy().into_owned(),
        format_name: probe.format_name,
        title: probe.title,
    })
}

fn encode_wav_to(wav: &Path, out: &Path, format: &str, bitrate_kbps: u32) -> Result<()> {
    let ffmpeg = require_tool("ffmpeg", "Install FFmpeg (e.g. `brew install ffmpeg`).")?;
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
            format!("{bitrate_kbps}k"),
        ]);
    }
    args.push(out.to_string_lossy().into_owned());

    let output = Command::new(&ffmpeg)
        .args(&args)
        .output()
        .map_err(|e| RipError::Other(format!("Failed to run ffmpeg: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(RipError::Other(if stderr.is_empty() {
            "ffmpeg failed to encode rendered module".into()
        } else {
            format!("ffmpeg failed to encode rendered module: {stderr}")
        }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_duration() {
        assert_eq!(parse_duration_to_seconds("3min42s"), Some(222));
        assert_eq!(parse_duration_to_seconds("0min05s"), Some(5));
        assert_eq!(parse_duration_to_seconds("42s"), Some(42));
        assert_eq!(parse_duration_to_seconds("n/a"), None);
    }

    #[test]
    fn parses_info_block() {
        let text = r#"
Module name  : my song
Module type  : Protracker
Duration     : 3min42s
Channels     : 4
Instruments  : 12
Stored patterns: 20
"#;
        let info = parse_xmp_info(text, "/tmp/x.mod");
        assert_eq!(info.title.as_deref(), Some("my song"));
        assert_eq!(info.format_name, "Protracker");
        assert_eq!(info.duration_seconds, Some(222));
        assert_eq!(info.channels, Some(4));
        assert_eq!(info.instruments, Some(12));
        assert_eq!(info.patterns, Some(20));
    }
}
