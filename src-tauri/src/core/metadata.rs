use std::sync::Mutex;
use std::time::{Duration, Instant};

use cdtoc::Toc as Cdtoc;
use serde::Deserialize;

use crate::core::error::{Result, RipError};
use crate::core::models::{ReleaseInfo, ReleaseTrack};
use crate::core::toc::musicbrainz_toc;

const USER_AGENT: &str = concat!(
    "CD-DA-Ripper/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/tiagosobral/cd-da-ripper)"
);
const MB_API: &str = "https://musicbrainz.org/ws/2";
const CAA: &str = "https://coverartarchive.org";
const MIN_REQUEST_INTERVAL: Duration = Duration::from_millis(1100);

static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

/// Enforce MusicBrainz's 1 request/second limit across all clients.
async fn throttle() {
    let wait = {
        let mut guard = LAST_REQUEST.lock().unwrap();
        let now = Instant::now();
        let wait = guard
            .map(|last| last + MIN_REQUEST_INTERVAL)
            .map(|deadline| deadline.saturating_duration_since(now))
            .unwrap_or(Duration::ZERO);
        *guard = Some(now + wait);
        wait
    };
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

#[derive(Debug, Deserialize)]
struct DiscIdResponse {
    #[serde(default)]
    releases: Vec<MbRelease>,
}

#[derive(Debug, Deserialize)]
struct MbRelease {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    barcode: Option<String>,
    #[serde(default, rename = "label-info")]
    label_info: Vec<MbLabelInfo>,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<MbArtistCredit>,
    #[serde(default)]
    media: Vec<MbMedium>,
    #[serde(default, rename = "release-group")]
    release_group: Option<MbReleaseGroup>,
}

#[derive(Debug, Deserialize)]
struct MbLabelInfo {
    #[serde(default)]
    label: Option<MbLabel>,
    #[serde(default, rename = "catalog-number")]
    catalogue_number: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MbLabel {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct MbArtistCredit {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct MbReleaseGroup {
    id: String,
    #[serde(default, rename = "secondary-types")]
    secondary_types: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct MbMedium {
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    tracks: Vec<MbTrack>,
}

#[derive(Debug, Deserialize)]
struct MbTrack {
    #[serde(default)]
    number: String,
    #[serde(default)]
    position: u16,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<MbArtistCredit>,
    #[serde(default)]
    isrcs: Vec<String>,
    #[serde(default)]
    length: Option<u64>,
}

fn artist_credit(credits: &[MbArtistCredit]) -> String {
    credits
        .iter()
        .map(|c| c.name.as_str())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" & ")
}

fn into_release_info(release: MbRelease, track_count: usize) -> Option<ReleaseInfo> {
    // Prefer the medium whose track count matches the disc.
    let medium = release
        .media
        .iter()
        .find(|m| m.tracks.len() == track_count)
        .or_else(|| release.media.first())?;

    if medium.tracks.is_empty() {
        return None;
    }

    let score = score_release(&release, medium.tracks.len() == track_count);
    let label = release
        .label_info
        .first()
        .and_then(|li| li.label.as_ref())
        .map(|l| l.name.clone());
    let catalogue_number = release
        .label_info
        .first()
        .and_then(|li| li.catalogue_number.clone());

    Some(ReleaseInfo {
        id: release.id.clone(),
        title: if release.title.is_empty() {
            "Unknown Album".into()
        } else {
            release.title
        },
        artist: {
            let a = artist_credit(&release.artist_credit);
            if a.is_empty() {
                "Unknown Artist".into()
            } else {
                a
            }
        },
        date: release.date,
        country: release.country,
        label,
        catalogue_number,
        barcode: release.barcode,
        release_group_id: release.release_group.map(|rg| rg.id),
        cover_url: Some(format!("{CAA}/release/{}/front", release.id)),
        format: medium.format.clone(),
        score,
        tracks: medium
            .tracks
            .iter()
            .map(|t| ReleaseTrack {
                number: t.position,
                position: t.number.clone(),
                title: if t.title.is_empty() {
                    format!("Track {}", t.position)
                } else {
                    t.title.clone()
                },
                artist: {
                    let a = artist_credit(&t.artist_credit);
                    (!a.is_empty()).then_some(a)
                },
                isrc: t.isrcs.first().cloned(),
                length_ms: t.length,
            })
            .collect(),
    })
}

fn score_release(release: &MbRelease, exact_track_count: bool) -> i32 {
    let mut score = 0;
    if release.status.as_deref() == Some("Official") {
        score += 40;
    }
    if exact_track_count {
        score += 30;
    }
    if release.country.as_deref() == Some("US") || release.country.as_deref() == Some("GB") {
        score += 5;
    }
    if release.date.is_some() {
        score += 5;
    }
    if let Some(rg) = &release.release_group {
        for secondary in &rg.secondary_types {
            match secondary.as_str() {
                "Live" | "Compilation" | "Remix" | "Demo" => score -= 15,
                _ => {}
            }
        }
    }
    score
}

pub struct MetadataClient {
    http: reqwest::Client,
}

impl MetadataClient {
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self { http })
    }

    /// GET with the retries recommended by MusicBrainz on HTTP 503/429.
    async fn get_retry(&self, url: &str) -> Result<reqwest::Response> {
        let mut backoff = Duration::from_secs(1);
        for attempt in 0..4 {
            throttle().await;
            let response = self.http.get(url).send().await?;
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .map(Duration::from_secs);
            let retryable =
                response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE
                    || response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS;
            if !retryable || attempt == 3 {
                return Ok(response);
            }
            tokio::time::sleep(retry_after.unwrap_or(backoff)).await;
            backoff *= 2;
        }
        unreachable!()
    }

    /// Look up releases by MusicBrainz DiscID, falling back to fuzzy TOC search.
    pub async fn lookup(&self, toc: &Cdtoc) -> Result<Vec<ReleaseInfo>> {
        let disc_id = toc.musicbrainz_id().to_string();
        let toc_param = musicbrainz_toc(toc);
        let url = format!(
            "{MB_API}/discid/{disc_id}?inc=recordings+artist-credits+isrcs+labels+release-groups&fmt=json&toc={toc_param}"
        );
        let response = self.get_retry(&url).await?;
        if !response.status().is_success() {
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                return Err(RipError::MetadataNotFound);
            }
            return Err(RipError::Other(format!(
                "MusicBrainz returned HTTP {}",
                response.status()
            )));
        }
        let body: DiscIdResponse = response.json().await?;
        let mut releases: Vec<ReleaseInfo> = body
            .releases
            .into_iter()
            .filter_map(|r| into_release_info(r, toc.audio_len()))
            .collect();
        releases.sort_by(|a, b| b.score.cmp(&a.score));
        if releases.is_empty() {
            return Err(RipError::MetadataNotFound);
        }
        Ok(releases)
    }

    /// Fetch front cover art from Cover Art Archive, with release-group and iTunes fallbacks.
    pub async fn fetch_cover(&self, release: &ReleaseInfo) -> Result<Option<Vec<u8>>> {
        let url = format!("{CAA}/release/{}/front", release.id);
        if let Some(bytes) = self.get_image(&url).await? {
            return Ok(Some(bytes));
        }
        if let Some(rg) = &release.release_group_id {
            let url = format!("{CAA}/release-group/{rg}/front");
            if let Some(bytes) = self.get_image(&url).await? {
                return Ok(Some(bytes));
            }
        }
        self.fetch_itunes_cover(release).await
    }

    async fn get_image(&self, url: &str) -> Result<Option<Vec<u8>>> {
        throttle().await;
        let response = match self.http.get(url).send().await {
            Ok(r) => r,
            Err(e) if e.is_timeout() || e.is_connect() => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        match response.status() {
            reqwest::StatusCode::OK => Ok(Some(response.bytes().await?.to_vec())),
            reqwest::StatusCode::NOT_FOUND => Ok(None),
            status => Err(RipError::Other(format!("cover art HTTP {status}"))),
        }
    }

    async fn fetch_itunes_cover(&self, release: &ReleaseInfo) -> Result<Option<Vec<u8>>> {
        #[derive(Deserialize)]
        struct ItunesResponse {
            results: Vec<ItunesAlbum>,
        }
        #[derive(Deserialize)]
        struct ItunesAlbum {
            #[serde(default)]
            collection_name: String,
            #[serde(default)]
            artist_name: String,
            #[serde(default)]
            artwork_url_100: Option<String>,
        }

        let term = format!("{} {}", release.artist, release.title);
        let url = format!(
            "https://itunes.apple.com/search?term={}&entity=album&limit=10",
            urlencoding(&term)
        );
        let Some(response) = self.get_json_optional::<ItunesResponse>(&url).await? else {
            return Ok(None);
        };
        let needle = release.title.to_lowercase();
        let artist = release.artist.to_lowercase();
        let best = response.results.into_iter().find(|r| {
            r.collection_name.to_lowercase().contains(&needle)
                && r.artist_name.to_lowercase().contains(&artist)
        });
        let Some(artwork) = best.and_then(|r| r.artwork_url_100) else {
            return Ok(None);
        };
        let full = artwork.replace("100x100bb", "100000x100000-999");
        self.get_image(&full).await
    }

    async fn get_json_optional<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
    ) -> Result<Option<T>> {
        let response = match self.http.get(url).send().await {
            Ok(r) => r,
            Err(e) if e.is_timeout() || e.is_connect() => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(response.json().await?))
    }
}

fn urlencoding(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}
