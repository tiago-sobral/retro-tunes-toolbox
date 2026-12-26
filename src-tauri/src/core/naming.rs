use crate::core::models::{ReleaseInfo, ReleaseTrack};

pub const DEFAULT_TEMPLATE: &str = "{artist}/{album} ({year})/{track:02} - {title}";

/// Remove path separators and characters illegal on Windows/macOS/Linux filesystems.
pub fn sanitize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => out.push('_'),
            c if c.is_control() => out.push('_'),
            c => out.push(c),
        }
    }
    let trimmed = out.trim().trim_matches('.');
    if trimmed.is_empty() {
        "Unknown".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Expand a naming template into a relative path (without extension).
pub fn expand_template(
    template: &str,
    release: &ReleaseInfo,
    track: &ReleaseTrack,
    disc_number: u32,
) -> String {
    let year = release.date.as_deref().and_then(|d| d.get(..4)).unwrap_or("Unknown");
    let artist = sanitize(&release.artist);
    let album_artist = artist.clone();
    let album = sanitize(&release.title);
    let title = sanitize(&track.title);
    let track_artist = sanitize(track.artist.as_deref().unwrap_or(&release.artist));

    let mut out = String::with_capacity(template.len() + 64);
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '{' {
            out.push(c);
            continue;
        }
        let mut key = String::new();
        while let Some(&next) = chars.peek() {
            if next == '}' {
                chars.next();
                break;
            }
            key.push(chars.next().unwrap());
        }
        let value = match key.as_str() {
            "artist" => artist.clone(),
            "albumartist" => album_artist.clone(),
            "trackartist" => track_artist.clone(),
            "album" => album.clone(),
            "year" => year.to_owned(),
            "date" => release.date.clone().unwrap_or_else(|| "Unknown".into()),
            "title" => title.clone(),
            "track" => track.number.to_string(),
            "track:02" => format!("{:02}", track.number),
            "track:03" => format!("{:03}", track.number),
            "disc" => disc_number.to_string(),
            "disc:02" => format!("{disc_number:02}"),
            "label" => sanitize(release.label.as_deref().unwrap_or("Unknown")),
            _ => format!("{{{key}}}"),
        };
        out.push_str(&value);
    }

    out.split('/')
        .map(|segment| sanitize(segment))
        .collect::<Vec<_>>()
        .join(std::path::MAIN_SEPARATOR_STR)
}

pub fn fallback_track_name(number: u8) -> String {
    format!("Track {number:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (ReleaseInfo, ReleaseTrack) {
        let release = ReleaseInfo {
            id: "abc".into(),
            title: "Kind of Blue: Deluxe".into(),
            artist: "Miles Davis / Quintet".into(),
            date: Some("1959-08-17".into()),
            country: Some("US".into()),
            label: Some("Columbia".into()),
            catalogue_number: None,
            barcode: None,
            release_group_id: None,
            cover_url: None,
            tracks: vec![],
            format: None,
            score: 0,
        };
        let track = ReleaseTrack {
            number: 3,
            position: "3".into(),
            title: "Blue in Green".into(),
            artist: None,
            isrc: None,
            length_ms: None,
        };
        (release, track)
    }

    #[test]
    fn expands_and_sanitizes_path() {
        let (release, track) = sample();
        let path = expand_template(DEFAULT_TEMPLATE, &release, &track, 1);
        assert_eq!(path, "Miles Davis _ Quintet/Kind of Blue_ Deluxe (1959)/03 - Blue in Green");
    }

    #[test]
    fn rejects_traversal_segments() {
        let (release, track) = sample();
        let path = expand_template("../../{title}", &release, &track, 1);
        assert!(!path.contains(".."));
    }
}
