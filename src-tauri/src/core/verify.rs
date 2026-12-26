use std::time::Duration;

use cdtoc::Toc as Cdtoc;

use crate::core::error::Result;
use crate::core::models::{TrackChecksums, VerificationReport};

const BYTES_PER_SAMPLE: usize = 4; // 16-bit stereo frame

/// AccurateRip v1/v2 checksum over raw CD-DA PCM (44.1 kHz, 16-bit stereo).
///
/// `skip_front_samples` and `skip_back_samples` are the leading/trailing stereo
/// frames excluded for the first and last track respectively (from
/// `cdtoc::Track::accuraterip_skip_len`). The 1-based position multiplier runs
/// over the *entire* track, including the skipped frames.
pub fn accuraterip_checksum(
    pcm: &[u8],
    skip_front_samples: usize,
    skip_back_samples: usize,
    v2: bool,
) -> u32 {
    let words = pcm.len() / BYTES_PER_SAMPLE;
    let from = skip_front_samples.min(words);
    let to = words.saturating_sub(skip_back_samples);
    if to <= from {
        return 0;
    }

    let mut crc: u32 = 0;
    for i in from..to {
        let off = i * BYTES_PER_SAMPLE;
        let value = u32::from_le_bytes([pcm[off], pcm[off + 1], pcm[off + 2], pcm[off + 3]]);
        let multiplier = (i + 1) as u32;
        if v2 {
            let product = (value as u64) * (multiplier as u64);
            crc = crc.wrapping_add(product as u32);
            crc = crc.wrapping_add((product >> 32) as u32);
        } else {
            crc = crc.wrapping_add(value.wrapping_mul(multiplier));
        }
    }
    crc
}

/// CTDB track CRC32 (IEEE CRC32 over raw PCM, with the edge samples excluded).
pub fn ctdb_track_crc32(
    pcm: &[u8],
    skip_front_samples: usize,
    skip_back_samples: usize,
) -> u32 {
    let from = (skip_front_samples * BYTES_PER_SAMPLE).min(pcm.len());
    let to = pcm.len().saturating_sub(skip_back_samples * BYTES_PER_SAMPLE);
    if to <= from {
        return 0;
    }
    crc32fast::hash(&pcm[from..to])
}

pub fn compute_checksums(toc: &Cdtoc, tracks: &[Vec<u8>]) -> Vec<TrackChecksums> {
    tracks
        .iter()
        .enumerate()
        .map(|(idx, pcm)| {
            let number = (idx + 1) as u8;
            let (ar_skip_front, ar_skip_back) = toc
                .audio_track(idx + 1)
                .and_then(|t| t.accuraterip_skip_len())
                .unwrap_or((0, 0));
            let (ctdb_skip_front, ctdb_skip_back) = toc
                .audio_track(idx + 1)
                .and_then(|t| t.ctdb_skip_len())
                .unwrap_or((0, 0));
            TrackChecksums {
                number,
                accuraterip_v1: accuraterip_checksum(
                    pcm,
                    ar_skip_front as usize,
                    ar_skip_back as usize,
                    false,
                ),
                accuraterip_v2: accuraterip_checksum(
                    pcm,
                    ar_skip_front as usize,
                    ar_skip_back as usize,
                    true,
                ),
                ctdb_crc32: ctdb_track_crc32(
                    pcm,
                    ctdb_skip_front as usize,
                    ctdb_skip_back as usize,
                ),
            }
        })
        .collect()
}

/// Look up reference checksums and compare against the local rip.
pub async fn verify_against_databases(
    http: &reqwest::Client,
    toc: &Cdtoc,
    checksums: &[TrackChecksums],
) -> VerificationReport {
    let accuraterip = verify_accuraterip(http, toc, checksums).await;
    let ctdb = verify_ctdb(http, toc, checksums).await;
    VerificationReport {
        accuraterip,
        ctdb,
        track_checksums: checksums.to_vec(),
    }
}

async fn verify_accuraterip(
    http: &reqwest::Client,
    toc: &Cdtoc,
    checksums: &[TrackChecksums],
) -> Option<String> {
    let url = toc.accuraterip_checksum_url();
    let response = http.get(&url).send().await.ok()?;
    if !response.status().is_success() {
        return Some("AccurateRip: disc not in database".into());
    }
    let bin = response.bytes().await.ok()?;
    let references = toc.accuraterip_parse_checksums(&bin).ok()?;
    if references.len() != checksums.len() {
        return None;
    }

    let mut matched_v2 = 0usize;
    let mut matched_v1 = 0usize;
    let mut total_confidence = 0u32;
    for (local, refs) in checksums.iter().zip(references.iter()) {
        if let Some(confidence) = refs.get(&local.accuraterip_v2) {
            matched_v2 += 1;
            total_confidence += u32::from(confidence.get());
        } else if let Some(confidence) = refs.get(&local.accuraterip_v1) {
            matched_v1 += 1;
            total_confidence += u32::from(confidence.get());
        }
    }
    if matched_v2 == checksums.len() {
        Some(format!("AccurateRip v2: Confirmed (confidence {total_confidence})"))
    } else if matched_v1 == checksums.len() {
        Some(format!("AccurateRip v1: Confirmed (confidence {total_confidence})"))
    } else if matched_v2 + matched_v1 > 0 {
        Some(format!(
            "AccurateRip: Partial match ({}/{} tracks) — check drive offset",
            matched_v2 + matched_v1,
            checksums.len()
        ))
    } else {
        Some("AccurateRip: No match — check drive offset or pressing".into())
    }
}

async fn verify_ctdb(
    http: &reqwest::Client,
    toc: &Cdtoc,
    checksums: &[TrackChecksums],
) -> Option<String> {
    let url = toc.ctdb_checksum_url();
    let response = http.get(&url).send().await.ok()?;
    if !response.status().is_success() {
        return Some("CTDB: disc not in database".into());
    }
    let xml = response.text().await.ok()?;
    let references = toc.ctdb_parse_checksums(&xml).ok()?;
    if references.len() != checksums.len() {
        return None;
    }

    let mut matched = 0usize;
    let mut confidence = 0u32;
    for (local, refs) in checksums.iter().zip(references.iter()) {
        if let Some(c) = refs.get(&local.ctdb_crc32) {
            matched += 1;
            confidence += u32::from(c.get());
        }
    }
    if matched == checksums.len() && confidence >= 2 {
        Some(format!("CTDB: Verified (confidence {confidence})"))
    } else if matched > 0 {
        Some(format!("CTDB: Partial match ({}/{} tracks)", matched, checksums.len()))
    } else {
        Some("CTDB: No match".into())
    }
}

pub fn verification_http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("CD-DA-Ripper/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accuraterip_v1_matches_reference_loop() {
        // Reference implementation from accuraterip-checksum.c, middle track.
        let pcm: Vec<u8> = (0..4000u32).flat_map(|i| i.to_le_bytes()).collect();
        let mut expected: u32 = 0;
        for (i, chunk) in pcm.chunks_exact(4).enumerate() {
            let value = u32::from_le_bytes(chunk.try_into().unwrap());
            expected = expected.wrapping_add(value.wrapping_mul((i + 1) as u32));
        }
        assert_eq!(accuraterip_checksum(&pcm, 0, 0, false), expected);
    }

    #[test]
    fn accuraterip_v2_matches_reference_loop() {
        let pcm: Vec<u8> = (0..4000u32).flat_map(|i| i.to_le_bytes()).collect();
        let mut expected: u32 = 0;
        for (i, chunk) in pcm.chunks_exact(4).enumerate() {
            let value = u32::from_le_bytes(chunk.try_into().unwrap());
            let product = (value as u64) * ((i + 1) as u64);
            expected = expected.wrapping_add(product as u32);
            expected = expected.wrapping_add((product >> 32) as u32);
        }
        assert_eq!(accuraterip_checksum(&pcm, 0, 0, true), expected);
    }

    #[test]
    fn skip_uses_absolute_multiplier() {
        let pcm: Vec<u8> = (0..4000u32).flat_map(|i| i.to_le_bytes()).collect();
        let from = 2939usize;
        let mut expected: u32 = 0;
        for (i, chunk) in pcm.chunks_exact(4).enumerate().skip(from) {
            let value = u32::from_le_bytes(chunk.try_into().unwrap());
            expected = expected.wrapping_add(value.wrapping_mul((i + 1) as u32));
        }
        assert_eq!(accuraterip_checksum(&pcm, from, 0, false), expected);
    }

    #[test]
    fn ctdb_crc32_skips_edges() {
        let pcm = vec![0xABu8; 100 * 4];
        assert_eq!(ctdb_track_crc32(&pcm, 0, 0), crc32fast::hash(&pcm));
        assert_eq!(
            ctdb_track_crc32(&pcm, 10, 10),
            crc32fast::hash(&pcm[40..360])
        );
    }
}
