use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveInfo {
    pub path: String,
    pub has_audio_cd: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscInfo {
    pub drive_path: String,
    pub track_count: usize,
    pub cdtoc: String,
    pub musicbrainz_id: String,
    pub accuraterip_id: String,
    pub ctdb_id: String,
    pub musicbrainz_toc: String,
    pub duration_seconds: u64,
    pub tracks: Vec<TrackInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackInfo {
    pub number: u8,
    pub start_lba: u32,
    pub sectors: u32,
    pub is_audio: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub date: Option<String>,
    pub country: Option<String>,
    pub label: Option<String>,
    pub catalogue_number: Option<String>,
    pub barcode: Option<String>,
    pub release_group_id: Option<String>,
    pub cover_url: Option<String>,
    pub tracks: Vec<ReleaseTrack>,
    pub format: Option<String>,
    pub score: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseTrack {
    pub number: u16,
    pub position: String,
    pub title: String,
    pub artist: Option<String>,
    pub isrc: Option<String>,
    pub length_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    Flac,
    Mp3,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RipOptions {
    pub destination: String,
    pub formats: Vec<AudioFormat>,
    pub drive_path: Option<String>,
    /// Drive read offset correction in stereo samples (AccurateRip convention).
    pub offset_samples: i32,
    pub secure: bool,
    pub verify: bool,
    pub flac_compression: u32,
    pub mp3_vbr_quality: u8,
    pub naming_template: String,
    pub write_cue: bool,
    pub write_log: bool,
}

impl Default for RipOptions {
    fn default() -> Self {
        Self {
            destination: dirs::audio_dir()
                .or_else(dirs::home_dir)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| ".".into()),
            formats: vec![AudioFormat::Flac],
            drive_path: None,
            offset_samples: 0,
            secure: true,
            verify: true,
            flac_compression: 5,
            mp3_vbr_quality: 2,
            naming_template: "{artist}/{album} ({year})/{track:02} - {title}".into(),
            write_cue: true,
            write_log: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RipStage {
    Reading,
    Verifying,
    Metadata,
    Encoding,
    Tagging,
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RipProgress {
    pub stage: RipStage,
    pub percent: f32,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationReport {
    pub accuraterip: Option<String>,
    pub ctdb: Option<String>,
    pub track_checksums: Vec<TrackChecksums>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackChecksums {
    pub number: u8,
    pub accuraterip_v1: u32,
    pub accuraterip_v2: u32,
    pub ctdb_crc32: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RipResult {
    pub album_dir: String,
    pub files: Vec<String>,
    pub verification: Option<VerificationReport>,
    pub release: Option<ReleaseInfo>,
    pub log: String,
}
