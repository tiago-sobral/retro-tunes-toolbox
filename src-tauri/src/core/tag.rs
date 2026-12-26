use std::path::Path;

use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::*;
use lofty::tag::{ItemKey, Tag, TagType};

use crate::core::error::Result;
use crate::core::models::{ReleaseInfo, ReleaseTrack};

/// Write ID3v2.4 (MP3) or Vorbis Comments + METADATA_BLOCK_PICTURE (FLAC)
/// after encoding, so the FLAC STREAMINFO MD5 stays intact.
pub fn write_tags(
    path: &Path,
    release: &ReleaseInfo,
    track: &ReleaseTrack,
    cover: Option<&[u8]>,
    total_tracks: u32,
    disc_number: u32,
    total_discs: u32,
) -> Result<()> {
    let tag_type = match path.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
        Some("flac") => TagType::VorbisComments,
        Some("mp3") => TagType::Id3v2,
        _ => return Err(crate::core::error::RipError::Tag("unsupported audio extension".into())),
    };

    let mut tag = Tag::new(tag_type);
    let track_artist = track.artist.as_deref().unwrap_or(&release.artist);

    tag.set_title(track.title.clone());
    tag.set_artist(track_artist.to_owned());
    tag.set_album(release.title.clone());
    tag.insert_text(ItemKey::AlbumArtist, release.artist.clone());
    tag.set_track(track.number as u32);
    tag.set_track_total(total_tracks);
    tag.set_disk(disc_number);
    tag.set_disk_total(total_discs);

    if let Some(date) = &release.date {
        tag.insert_text(ItemKey::Year, date.clone());
    }
    if let Some(label) = &release.label {
        tag.insert_text(ItemKey::Label, label.clone());
    }
    if let Some(cat) = &release.catalogue_number {
        tag.insert_text(ItemKey::CatalogNumber, cat.clone());
    }
    if let Some(isrc) = &track.isrc {
        tag.insert_text(ItemKey::Isrc, isrc.clone());
    }
    tag.insert_text(ItemKey::MusicBrainzReleaseId, release.id.clone());
    if let Some(rg) = &release.release_group_id {
        tag.insert_text(ItemKey::MusicBrainzReleaseGroupId, rg.clone());
    }

    if let Some(bytes) = cover {
        if let Some(picture) = build_picture(bytes) {
            tag.push_picture(picture);
        }
    }

    tag.save_to_path(path, WriteOptions::default())?;
    Ok(())
}

fn build_picture(bytes: &[u8]) -> Option<Picture> {
    let mime = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        MimeType::Png
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        MimeType::Jpeg
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        MimeType::Gif
    } else if bytes.starts_with(b"BM") {
        MimeType::Bmp
    } else {
        return None;
    };
    Some(
        Picture::unchecked(bytes.to_vec())
            .pic_type(PictureType::CoverFront)
            .mime_type(mime)
            .description("Cover")
            .build(),
    )
}
