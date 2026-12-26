use cd_da_ripper_lib::core::drive::{ImageSectorSource, SAMPLES_PER_SECTOR, SECTOR_BYTES};
use cd_da_ripper_lib::core::models::{
    AudioFormat, ReleaseInfo, ReleaseTrack, RipOptions,
};
use cd_da_ripper_lib::core::pipeline::rip_disc;
use cd_da_ripper_lib::core::toc::to_cdtoc;
use cd_da_reader::{AudioSectorReader, Toc as ReaderToc, Track as ReaderTrack};
use lofty::prelude::*;
use lofty::probe::read_from_path;

/// Synthetic disc with deterministic audio PCM based on absolute stereo frame.
struct SyntheticDisc;

impl AudioSectorReader for SyntheticDisc {
    type Error = std::io::Error;

    fn read_audio_sectors(
        &self,
        start_lba: u32,
        count: u32,
    ) -> std::result::Result<Vec<u8>, Self::Error> {
        let mut out = Vec::with_capacity(count as usize * SECTOR_BYTES);
        for lba in start_lba..start_lba + count {
            for frame in 0..SAMPLES_PER_SECTOR {
                let pos = (lba as usize * SAMPLES_PER_SECTOR + frame) as u16;
                let sample = (pos.wrapping_mul(37) % 12000) as i16;
                out.extend_from_slice(&sample.to_le_bytes());
                out.extend_from_slice(&sample.to_le_bytes());
            }
        }
        Ok(out)
    }
}

fn reader_toc() -> ReaderToc {
    ReaderToc {
        first_track: 1,
        last_track: 3,
        tracks: [0, 40, 95]
            .into_iter()
            .enumerate()
            .map(|(i, start_lba)| ReaderTrack {
                number: (i + 1) as u8,
                start_lba,
                start_msf: (0, 0, 0),
                is_audio: true,
            })
            .collect(),
        leadout_lba: 160,
    }
}

fn release() -> ReleaseInfo {
    ReleaseInfo {
        id: "94c82083-7b64-4ff2-b343-c912ea152a42".into(),
        title: "Nine Times That Same Song".into(),
        artist: "Love Is All".into(),
        date: Some("2005".into()),
        country: Some("SE".into()),
        label: Some("Tripsundet".into()),
        catalogue_number: None,
        barcode: None,
        release_group_id: None,
        cover_url: None,
        tracks: vec![
            ReleaseTrack {
                number: 1,
                position: "1".into(),
                title: "Talk Talk Talk Talk".into(),
                artist: None,
                isrc: None,
                length_ms: None,
            },
            ReleaseTrack {
                number: 2,
                position: "2".into(),
                title: "Ageing Had Never Been His Friend".into(),
                artist: None,
                isrc: None,
                length_ms: None,
            },
            ReleaseTrack {
                number: 3,
                position: "3".into(),
                title: "Turn the Radio Off".into(),
                artist: None,
                isrc: None,
                length_ms: None,
            },
        ],
        format: Some("CD".into()),
        score: 80,
    }
}

/// Minimal valid 1x1 transparent PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
    0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
    0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
    0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
    0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

#[tokio::test]
async fn full_synthetic_rip_produces_tagged_files_cue_and_log() {
    let dir = tempfile::tempdir().unwrap();
    let reader_toc = reader_toc();
    let toc = to_cdtoc(&reader_toc).unwrap();
    let source = ImageSectorSource::new(SyntheticDisc);
    let options = RipOptions {
        destination: dir.path().to_string_lossy().into_owned(),
        formats: vec![AudioFormat::Flac, AudioFormat::Mp3],
        drive_path: None,
        offset_samples: 0,
        secure: true,
        verify: false,
        flac_compression: 0,
        mp3_vbr_quality: 5,
        naming_template: "{artist}/{album} ({year})/{track:02} - {title}".into(),
        write_cue: true,
        write_log: true,
    };

    let result = rip_disc(
        &source,
        &toc,
        &options,
        Some(release()),
        Some(PNG.to_vec()),
        |_| {},
    )
    .await
    .unwrap();

    assert!(
        result.files.len() >= 9,
        "expected >= 9 files, got {:#?}",
        result.files
    ); // 3 tracks * 2 formats + cover + cue + log
    let flac_path = dir
        .path()
        .join("Love Is All/Nine Times That Same Song (2005)/01 - Talk Talk Talk Talk.flac");
    let mp3_path = flac_path.with_extension("mp3");
    assert!(flac_path.exists());
    assert!(mp3_path.exists());

    for path in [&flac_path, &mp3_path] {
        let tagged = read_from_path(path).unwrap();
        let tag = tagged.primary_tag().unwrap();
        assert_eq!(tag.title().as_deref(), Some("Talk Talk Talk Talk"));
        assert_eq!(tag.artist().as_deref(), Some("Love Is All"));
        assert_eq!(tag.album().as_deref(), Some("Nine Times That Same Song"));
        assert_eq!(tag.track(), Some(1));
        assert_eq!(tag.pictures().len(), 1, "missing embedded cover in {path:?}");
    }

    let cue = std::fs::read_to_string(
        dir.path()
            .join("Love Is All/Nine Times That Same Song (2005)/Love Is All - Nine Times That Same Song.cue"),
    )
    .unwrap();
    assert!(cue.contains("FILE \"01 - Talk Talk Talk Talk.flac\" WAVE"));
    assert!(cue.contains("INDEX 01 00:00:00"));
    assert!(cue.contains("TRACK 03 AUDIO"));

    let log = std::fs::read_to_string(
        dir.path()
            .join("Love Is All/Nine Times That Same Song (2005)/Love Is All - Nine Times That Same Song.log"),
    )
    .unwrap();
    assert!(log.contains("Offset correction: 0 samples"));
    assert!(log.contains("Track  AR v1"));
}
