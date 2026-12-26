use cd_da_reader::Toc as ReaderToc;
use cdtoc::Toc as Cdtoc;

use crate::core::error::{Result, RipError};
use crate::core::models::{DiscInfo, TrackInfo};

const MSF_LEADIN: u32 = 150;

/// Convert a `cd-da-reader` TOC into a `cdtoc::Toc` (absolute MSF sectors).
pub fn to_cdtoc(toc: &ReaderToc) -> Result<Cdtoc> {
    let mut audio = Vec::new();
    let mut data = None;

    let mut tracks = toc.tracks.iter().collect::<Vec<_>>();
    tracks.sort_by_key(|t| t.start_lba);

    for track in tracks {
        let absolute = track.start_lba.saturating_add(MSF_LEADIN);
        if track.is_audio {
            if audio.len() >= 99 {
                return Err(RipError::Toc("more than 99 audio tracks".into()));
            }
            audio.push(absolute);
        } else if data.is_none() {
            data = Some(absolute);
        }
    }

    if audio.is_empty() {
        return Err(RipError::Toc("disc contains no audio tracks".into()));
    }

    let leadout = toc.leadout_lba.saturating_add(MSF_LEADIN);
    Ok(Cdtoc::from_parts(audio, data, leadout)?)
}

/// MusicBrainz `toc=` query parameter: `first+count+leadout+track offsets...`.
pub fn musicbrainz_toc(toc: &Cdtoc) -> String {
    let mut parts = vec![
        1.to_string(),
        toc.audio_len().to_string(),
        toc.audio_leadout().to_string(),
    ];
    parts.extend(toc.audio_sectors().iter().map(u32::to_string));
    parts.join("+")
}

pub fn disc_info(drive_path: String, reader_toc: &ReaderToc, cdtoc: &Cdtoc) -> DiscInfo {
    let mut tracks = reader_toc
        .tracks
        .iter()
        .map(|t| TrackInfo {
            number: t.number,
            start_lba: t.start_lba,
            sectors: 0,
            is_audio: t.is_audio,
        })
        .collect::<Vec<_>>();

    let sorted = {
        let mut s = reader_toc.tracks.iter().collect::<Vec<_>>();
        s.sort_by_key(|t| t.start_lba);
        s
    };
    for (i, track) in sorted.iter().enumerate() {
        let end = sorted
            .get(i + 1)
            .map(|next| next.start_lba)
            .unwrap_or(reader_toc.leadout_lba);
        if let Some(info) = tracks.iter_mut().find(|t| t.number == track.number) {
            info.sectors = end.saturating_sub(track.start_lba);
        }
    }
    tracks.sort_by_key(|t| t.number);

    DiscInfo {
        drive_path,
        track_count: cdtoc.audio_len(),
        cdtoc: cdtoc.to_string(),
        musicbrainz_id: cdtoc.musicbrainz_id().to_string(),
        accuraterip_id: cdtoc.accuraterip_id().to_string(),
        ctdb_id: cdtoc.ctdb_id().to_string(),
        musicbrainz_toc: musicbrainz_toc(cdtoc),
        duration_seconds: cdtoc.duration().sectors() / 75,
        tracks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cdtoc_reference_conversion() {
        let toc = Cdtoc::from_cdtoc("4+96+2D2B+6256+B327+D84A").unwrap();
        assert_eq!(toc.musicbrainz_id().to_string(), "nljDXdC8B_pDwbdY1vZJvdrAZI4-");
        assert_eq!(toc.accuraterip_id().to_string(), "004-0002189a-00087f33-1f02e004");
        assert_eq!(toc.ctdb_id().to_string(), "VukMWWItblELRM.CEFpXxw0FlME-");
        assert_eq!(
            musicbrainz_toc(&toc),
            "1+4+55370+150+11563+25174+45863"
        );
    }
}
