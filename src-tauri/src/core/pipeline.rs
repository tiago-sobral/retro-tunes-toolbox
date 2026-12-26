use std::path::Path;
use std::time::Instant;

use cdtoc::Toc as Cdtoc;

use crate::core::drive::{SAMPLES_PER_SECTOR, SECTOR_BYTES, SectorSource};
use crate::core::encode::encode_pcm;
use crate::core::error::{Result, RipError};
use crate::core::models::{
    AudioFormat, ReleaseInfo, ReleaseTrack, RipOptions, RipProgress, RipResult, RipStage,
    TrackChecksums, VerificationReport,
};
use crate::core::naming::{expand_template, fallback_track_name};
use crate::core::tag::write_tags;
use crate::core::verify::{compute_checksums, verify_against_databases, verification_http_client};

const CHUNK_SECTORS: u32 = 300;
const MAX_SECTOR_RETRIES: u32 = 8;

#[derive(Debug, Default, Clone)]
pub struct ReadStats {
    pub sectors: u32,
    pub mismatched_sectors: u32,
    pub corrected_sectors: u32,
    pub uncorrectable_sectors: u32,
    pub overread_ok: bool,
}

/// Read a contiguous LBA range with read-twice-compare and subdividing retries.
/// Returns raw 2352-byte sectors plus read quality statistics.
pub fn secure_read(
    source: &dyn SectorSource,
    start_lba: u32,
    sectors: u32,
    secure: bool,
    on_chunk: impl Fn(usize, usize),
) -> Result<(Vec<u8>, ReadStats)> {
    let mut out = Vec::with_capacity(sectors as usize * SECTOR_BYTES);
    let mut stats = ReadStats {
        sectors,
        ..Default::default()
    };

    if sectors == 0 {
        return Ok((out, stats));
    }

    let mut lba = start_lba;
    while lba < start_lba + sectors {
        let count = (CHUNK_SECTORS).min(start_lba + sectors - lba);
        let first = read_exact(source, lba, count)?;
        let data = if secure {
            read_verified(source, lba, count, first, &mut stats)?
        } else {
            first
        };
        out.extend_from_slice(&data);
        debug_assert_eq!(out.len() % SECTOR_BYTES, 0);
        on_chunk((lba - start_lba + count) as usize, sectors as usize);
        lba += count;
    }
    Ok((out, stats))
}

fn read_exact(source: &dyn SectorSource, lba: u32, count: u32) -> Result<Vec<u8>> {
    let data = source.read_sectors(lba, count)?;
    let expected = count as usize * SECTOR_BYTES;
    if data.len() != expected {
        return Err(RipError::Drive(format!(
            "short read at LBA {lba}: got {} bytes, expected {expected}",
            data.len()
        )));
    }
    Ok(data)
}

fn read_verified(
    source: &dyn SectorSource,
    lba: u32,
    count: u32,
    first: Vec<u8>,
    stats: &mut ReadStats,
) -> Result<Vec<u8>> {
    let second = read_exact(source, lba, count)?;
    if first == second {
        return Ok(first);
    }
    if count == 1 {
        stats.mismatched_sectors += 1;
        let mut previous = second;
        for attempt in 1..=MAX_SECTOR_RETRIES {
            let next = read_exact(source, lba, 1)?;
            if next == previous {
                stats.corrected_sectors += 1;
                return Ok(next);
            }
            previous = next;
            let _ = attempt;
        }
        stats.uncorrectable_sectors += 1;
        // Last resort: keep the last read rather than aborting the entire disc.
        return Ok(previous);
    }

    // Subdivide to isolate the differing sector(s).
    let left = count / 2;
    let right = count - left;
    let a = read_verified(source, lba, left, first[..left as usize * SECTOR_BYTES].to_vec(), stats)?;
    let b = read_verified(
        source,
        lba + left,
        right,
        first[left as usize * SECTOR_BYTES..].to_vec(),
        stats,
    )?;
    let mut combined = a;
    combined.extend_from_slice(&b);
    Ok(combined)
}

/// Apply the drive's read offset correction and return exactly `leadout_lba`
/// sectors of aligned PCM.
///
/// `offset_samples` follows the AccurateRip convention: a positive value means
/// the drive delivers audio earlier than requested, so we skip that many
/// samples from the front of the read and overread into the lead-out.
pub fn apply_offset(raw: &[u8], leadout_sectors: u32, offset_samples: i32) -> Vec<u8> {
    let expected_samples = (leadout_sectors as usize) * SAMPLES_PER_SECTOR;
    let mut corrected = vec![0u8; expected_samples * 4];
    let skip_front = offset_samples.max(0) as usize;
    let pad_front = (-offset_samples).max(0) as usize;

    let available = raw.len() / 4;
    if available <= skip_front {
        return corrected;
    }
    let copy_samples = (available - skip_front).min(expected_samples.saturating_sub(pad_front));
    corrected[pad_front * 4..(pad_front + copy_samples) * 4]
        .copy_from_slice(&raw[skip_front * 4..(skip_front + copy_samples) * 4]);
    corrected
}

/// Split aligned full-disc PCM into per-track PCM slices using the TOC.
pub fn split_tracks(toc: &Cdtoc, aligned_pcm: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut tracks = Vec::with_capacity(toc.audio_len());
    for idx in 1..=toc.audio_len() {
        let track = toc.audio_track(idx).ok_or_else(|| RipError::Toc("missing track".into()))?;
        let range = track.sector_range_normalized();
        let from = range.start as usize * SECTOR_BYTES;
        let to = (range.end as usize * SECTOR_BYTES).min(aligned_pcm.len());
        if from > to {
            return Err(RipError::Toc(format!("invalid bounds for track {idx}")));
        }
        tracks.push(aligned_pcm[from..to].to_vec());
    }
    Ok(tracks)
}

/// Full rip: secure read → offset correction → checksums → DB verification →
/// encode → tag → CUE sheet + rip log.
pub async fn rip_disc(
    source: &dyn SectorSource,
    toc: &Cdtoc,
    options: &RipOptions,
    release: Option<ReleaseInfo>,
    cover: Option<Vec<u8>>,
    progress: impl Fn(RipProgress),
) -> Result<RipResult> {
    let started = Instant::now();
    if options.formats.is_empty() {
        return Err(RipError::Other("select at least one output format".into()));
    }

    let leadout = toc.audio_leadout_normalized();
    let offset = options.offset_samples;
    let overread = ((offset.max(0) as u32) + SAMPLES_PER_SECTOR as u32 - 1) / SAMPLES_PER_SECTOR as u32;
    let requested = leadout + overread;

    progress(RipProgress {
        stage: RipStage::Reading,
        percent: 0.0,
        message: "Reading disc (pass 1)".into(),
    });

    let pass_limit = if options.secure { 0.45 } else { 0.65 };
    let (mut raw, mut stats) =
        match secure_read(source, 0, requested, options.secure, |done, total| {
            progress(RipProgress {
                stage: RipStage::Reading,
                percent: (done as f32 / total as f32) * pass_limit,
                message: format!("Reading sectors {done}/{total}"),
            });
        }) {
            Ok((raw, mut stats)) => {
                stats.overread_ok = true;
                (raw, stats)
            }
            Err(_err) if overread > 0 => {
                // Overread into the lead-out may be unsupported; retry without it and pad.
                let (raw, stats) = secure_read(source, 0, leadout, options.secure, |done, total| {
                    progress(RipProgress {
                        stage: RipStage::Reading,
                        percent: (done as f32 / total as f32) * pass_limit,
                        message: format!("Reading sectors {done}/{total} (no lead-out overread)"),
                    });
                })?;
                (raw, stats)
            }
            Err(err) => return Err(err),
        };

    // Second full pass for a whole-disc comparison (in addition to per-chunk verify).
    if options.secure {
        progress(RipProgress {
            stage: RipStage::Reading,
            percent: 0.50,
            message: "Reading disc (pass 2)".into(),
        });
        let (second, _) = secure_read(source, 0, requested, false, |done, total| {
            progress(RipProgress {
                stage: RipStage::Reading,
                percent: 0.45 + (done as f32 / total as f32) * 0.20,
                message: format!("Verifying sectors {done}/{total}"),
            });
        })?;
        if second.len() == raw.len() {
            let mut offset_bytes = 0usize;
            let mut lba = 0u32;
            while offset_bytes < raw.len() {
                let count = CHUNK_SECTORS.min(requested - lba);
                let bytes = count as usize * SECTOR_BYTES;
                let end = offset_bytes + bytes;
                if raw[offset_bytes..end] != second[offset_bytes..end] {
                    let resolved = read_verified(
                        source,
                        lba,
                        count,
                        second[offset_bytes..end].to_vec(),
                        &mut stats,
                    )?;
                    raw[offset_bytes..end].copy_from_slice(&resolved);
                }
                offset_bytes = end;
                lba += count;
            }
        }
    }

    progress(RipProgress {
        stage: RipStage::Verifying,
        percent: 0.68,
        message: "Applying offset & computing checksums".into(),
    });
    let aligned = apply_offset(&raw, leadout, offset);
    let tracks_pcm = split_tracks(toc, &aligned)?;
    let checksums = compute_checksums(toc, &tracks_pcm);

    let verification: Option<VerificationReport> = if options.verify {
        progress(RipProgress {
            stage: RipStage::Verifying,
            percent: 0.72,
            message: "Checking AccurateRip & CTDB".into(),
        });
        let http = verification_http_client()?;
        Some(verify_against_databases(&http, toc, &checksums).await)
    } else {
        None
    };

    let release = release.unwrap_or_else(|| generic_release(toc.audio_len()));
    let disc_number = 1;
    let total_discs = 1;
    let first_track_meta = release.tracks.first().cloned().unwrap_or(ReleaseTrack {
        number: 1,
        position: "1".into(),
        title: fallback_track_name(1),
        artist: None,
        isrc: None,
        length_ms: None,
    });
    let relative_stem = expand_template(&options.naming_template, &release, &first_track_meta, disc_number);
    let album_dir = Path::new(&options.destination)
        .join(relative_stem)
        .parent()
        .unwrap_or(Path::new(&options.destination))
        .to_path_buf();
    std::fs::create_dir_all(&album_dir)?;

    let mut files = Vec::new();
    if let Some(bytes) = &cover {
        let name = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            "cover.png"
        } else {
            "cover.jpg"
        };
        let cover_path = album_dir.join(name);
        std::fs::write(&cover_path, bytes)?;
        files.push(cover_path.to_string_lossy().into_owned());
    }
    for (idx, pcm) in tracks_pcm.iter().enumerate() {
        let number = (idx + 1) as u8;
        let meta = release.tracks.get(idx).cloned().unwrap_or(ReleaseTrack {
            number: number as u16,
            position: number.to_string(),
            title: fallback_track_name(number),
            artist: None,
            isrc: None,
            length_ms: None,
        });
        let stem = expand_template(&options.naming_template, &release, &meta, disc_number);

        for &format in &options.formats {
            let ext = match format {
                AudioFormat::Flac => "flac",
                AudioFormat::Mp3 => "mp3",
            };
            let path = Path::new(&options.destination).join(format!("{stem}.{ext}"));
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            progress(RipProgress {
                stage: RipStage::Encoding,
                percent: 0.75 + (idx as f32 / tracks_pcm.len() as f32) * 0.20,
                message: format!("Encoding track {number}: {}", meta.title),
            });
            encode_pcm(pcm, format, &path, options.flac_compression, options.mp3_vbr_quality)?;
            progress(RipProgress {
                stage: RipStage::Tagging,
                percent: 0.75 + (idx as f32 / tracks_pcm.len() as f32) * 0.20,
                message: format!("Tagging track {number}"),
            });
            write_tags(
                &path,
                &release,
                &meta,
                cover.as_deref(),
                tracks_pcm.len() as u32,
                disc_number,
                total_discs,
            )?;
            files.push(path.to_string_lossy().into_owned());
        }
    }

    let base_name = album_base(&release);
    if options.write_cue {
        let cue_path = album_dir.join(format!("{base_name}.cue"));
        let cue_format = if options.formats.contains(&AudioFormat::Flac) {
            AudioFormat::Flac
        } else {
            options.formats[0]
        };
        let cue_ext = match cue_format {
            AudioFormat::Flac => "flac",
            AudioFormat::Mp3 => "mp3",
        };
        let cue_stem = expand_template(&options.naming_template, &release, &first_track_meta, disc_number);
        let file_name = format!(
            "{}.{cue_ext}",
            Path::new(&cue_stem).file_name().unwrap_or_default().to_string_lossy()
        );
        std::fs::write(&cue_path, build_cue(toc, &release, &file_name))?;
        files.push(cue_path.to_string_lossy().into_owned());
    }

    let log = build_log(
        toc,
        &options,
        &release,
        &stats,
        &checksums,
        verification.as_ref(),
        started.elapsed().as_secs(),
    );
    if options.write_log {
        let log_path = album_dir.join(format!("{base_name}.log"));
        std::fs::write(&log_path, &log)?;
        files.push(log_path.to_string_lossy().into_owned());
    }

    progress(RipProgress {
        stage: RipStage::Done,
        percent: 1.0,
        message: "Rip complete".into(),
    });

    Ok(RipResult {
        album_dir: album_dir.to_string_lossy().into_owned(),
        files,
        verification,
        release: Some(release),
        log,
    })
}

fn generic_release(track_count: usize) -> ReleaseInfo {
    ReleaseInfo {
        id: String::new(),
        title: "Unknown Album".into(),
        artist: "Unknown Artist".into(),
        date: None,
        country: None,
        label: None,
        catalogue_number: None,
        barcode: None,
        release_group_id: None,
        cover_url: None,
        tracks: (1..=track_count)
            .map(|n| ReleaseTrack {
                number: n as u16,
                position: n.to_string(),
                title: fallback_track_name(n as u8),
                artist: None,
                isrc: None,
                length_ms: None,
            })
            .collect(),
        format: None,
        score: 0,
    }
}

fn album_base(release: &ReleaseInfo) -> String {
    crate::core::naming::sanitize(&format!("{} - {}", release.artist, release.title))
}

fn cue_msf(lba: u32) -> String {
    let minutes = lba / (75 * 60);
    let seconds = (lba / 75) % 60;
    let frames = lba % 75;
    format!("{minutes:02}:{seconds:02}:{frames:02}")
}

pub fn build_cue(toc: &Cdtoc, release: &ReleaseInfo, file_name: &str) -> String {
    let mut out = String::new();
    if let Some(date) = &release.date {
        out.push_str(&format!("REM DATE {date}\n"));
    }
    if let Some(label) = &release.label {
        out.push_str(&format!("REM COMMENT \"Label: {label}\"\n"));
    }
    out.push_str(&format!("PERFORMER \"{}\"\n", escape_quotes(&release.artist)));
    out.push_str(&format!("TITLE \"{}\"\n", escape_quotes(&release.title)));
    out.push_str(&format!("FILE \"{file_name}\" WAVE\n"));

    for idx in 1..=toc.audio_len() {
        let track = toc.audio_track(idx).unwrap();
        let meta = release.tracks.get(idx - 1);
        let title = meta.map(|t| t.title.as_str()).unwrap_or("Unknown Track");
        let performer = meta
            .and_then(|t| t.artist.as_deref())
            .unwrap_or(&release.artist);
        let start = track.sector_range_normalized().start;
        out.push_str(&format!("  TRACK {:02} AUDIO\n", idx));
        out.push_str(&format!("    TITLE \"{}\"\n", escape_quotes(title)));
        out.push_str(&format!("    PERFORMER \"{}\"\n", escape_quotes(performer)));
        out.push_str(&format!("    INDEX 01 {}\n", cue_msf(start)));
    }
    out
}

fn escape_quotes(s: &str) -> String {
    s.replace('"', "\\\"")
}

#[allow(clippy::too_many_arguments)]
pub fn build_log(
    toc: &Cdtoc,
    options: &RipOptions,
    release: &ReleaseInfo,
    stats: &ReadStats,
    checksums: &[TrackChecksums],
    verification: Option<&VerificationReport>,
    elapsed_secs: u64,
) -> String {
    let mut log = String::new();
    log.push_str(&format!(
        "CD-DA Ripper v{} — Rip Log\n",
        env!("CARGO_PKG_VERSION")
    ));
    log.push_str(&format!("Date: {}\n", chrono_now()));
    log.push_str(&format!("Album: {} — {}\n", release.artist, release.title));
    log.push_str(&format!("CDTOC: {toc}\n"));
    log.push_str(&format!("MusicBrainz DiscID: {}\n", toc.musicbrainz_id()));
    log.push_str(&format!("AccurateRip ID: {}\n", toc.accuraterip_id()));
    log.push_str(&format!("CTDB ID: {}\n", toc.ctdb_id()));
    log.push_str(&format!("Offset correction: {} samples\n", options.offset_samples));
    log.push_str(&format!("Secure reading: {}\n", options.secure));
    log.push_str(&format!("Sectors read: {}\n", stats.sectors));
    log.push_str(&format!("Mismatched sectors: {}\n", stats.mismatched_sectors));
    log.push_str(&format!("Corrected sectors: {}\n", stats.corrected_sectors));
    log.push_str(&format!("Uncorrectable sectors: {}\n", stats.uncorrectable_sectors));
    if stats.overread_ok {
        log.push_str("Lead-out overread: supported\n");
    }
    if let Some(v) = verification {
        if let Some(ar) = &v.accuraterip {
            log.push_str(&format!("AccurateRip: {ar}\n"));
        }
        if let Some(ctdb) = &v.ctdb {
            log.push_str(&format!("CTDB: {ctdb}\n"));
        }
    }
    log.push_str(&format!("Elapsed: {elapsed_secs}s\n\n"));
    log.push_str("Track  AR v1       AR v2       CTDB CRC32\n");
    for c in checksums {
        log.push_str(&format!(
            "{:>5}  {:08X}   {:08X}   {:08X}\n",
            c.number, c.accuraterip_v1, c.accuraterip_v2, c.ctdb_crc32
        ));
    }
    log
}

fn chrono_now() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cd_da_reader::{AudioSectorReader, Toc as ReaderToc, Track as ReaderTrack};

    /// Synthetic disc: each sector holds 588 stereo frames encoding its LBA.
    struct SyntheticDisc {
        offset: i32,
        corrupt_lba: Option<u32>,
        reads: std::sync::atomic::AtomicU32,
    }

    impl AudioSectorReader for SyntheticDisc {
        type Error = std::io::Error;

        fn read_audio_sectors(
            &self,
            start_lba: u32,
            count: u32,
        ) -> std::result::Result<Vec<u8>, Self::Error> {
            let reads = self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut out = Vec::with_capacity(count as usize * SECTOR_BYTES);
            for lba in start_lba..start_lba + count {
                // True audio at physical position (lba*588 - offset).
                let true_start = (lba as i64 * SAMPLES_PER_SECTOR as i64) - self.offset as i64;
                let first_read = reads == 0 && self.corrupt_lba == Some(lba);
                for frame in 0..SAMPLES_PER_SECTOR {
                    let pos = true_start + frame as i64;
                    let value = if pos < 0 { 0u16 } else { (pos / 2) as u16 };
                    let v = if first_read { value.wrapping_add(1) } else { value };
                    out.extend_from_slice(&v.to_le_bytes());
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            Ok(out)
        }
    }

    fn reader_toc(track_lbas: &[u32], leadout: u32) -> ReaderToc {
        ReaderToc {
            first_track: 1,
            last_track: track_lbas.len() as u8,
            tracks: track_lbas
                .iter()
                .enumerate()
                .map(|(i, &start_lba)| ReaderTrack {
                    number: (i + 1) as u8,
                    start_lba,
                    start_msf: (0, 0, 0),
                    is_audio: true,
                })
                .collect(),
            leadout_lba: leadout,
        }
    }

    #[test]
    fn offset_correction_recovers_exact_pcm() {
        let reader_toc = reader_toc(&[0, 100, 250], 400);
        let toc = crate::core::toc::to_cdtoc(&reader_toc).unwrap();
        for offset in [-120, 0, 118, 600] {
            let disc = SyntheticDisc {
                offset,
                corrupt_lba: None,
                reads: std::sync::atomic::AtomicU32::new(0),
            };
            let source = crate::core::drive::ImageSectorSource::new(disc);
            let overread = ((offset.max(0) as u32) + 587) / 588;
            let (raw, _) = secure_read(&source, 0, 400 + overread, false, |_, _| {}).unwrap();
            let aligned = apply_offset(&raw, 400, offset);
            let tracks = split_tracks(&toc, &aligned).unwrap();
            assert_eq!(tracks.len(), 3);
            for (t_idx, pcm) in tracks.iter().enumerate() {
                let range = toc.audio_track(t_idx + 1).unwrap().sector_range_normalized();
                let expected_bytes = (range.end - range.start) as usize * SECTOR_BYTES;
                assert_eq!(pcm.len(), expected_bytes);
                for (frame_idx, chunk) in pcm.chunks_exact(4).enumerate() {
                        let absolute = range.start as usize * SAMPLES_PER_SECTOR + frame_idx;
                    // A negative correction pads the front with silence because the
                    // drive cannot overread into the lead-in.
                    let expected = if offset < 0 && absolute < (-offset) as usize {
                        0u16
                    } else {
                        (absolute / 2) as u16
                    };
                    assert_eq!(u16::from_le_bytes([chunk[0], chunk[1]]), expected);
                }
            }
        }
    }

    #[test]
    fn secure_read_corrects_single_transient_error() {
        let disc = SyntheticDisc {
            offset: 0,
            corrupt_lba: Some(17),
            reads: std::sync::atomic::AtomicU32::new(0),
        };
        let source = crate::core::drive::ImageSectorSource::new(disc);
        let (raw, stats) = secure_read(&source, 0, 50, true, |_, _| {}).unwrap();
        assert_eq!(raw.len(), 50 * SECTOR_BYTES);
        assert!(stats.mismatched_sectors >= 1);
        assert_eq!(stats.corrected_sectors, 1);
        assert_eq!(stats.uncorrectable_sectors, 0);
    }
}
