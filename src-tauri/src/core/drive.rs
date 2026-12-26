use std::collections::BTreeMap;
use std::sync::Mutex;

use cd_da_reader::{AudioSectorReader, CdReader, DriveInfo as RawDriveInfo, ReadOptions, ReadSpeed, RetryConfig, SectorReadFormat};
use cdtoc::AccurateRip;

use crate::core::error::{Result, RipError};
use crate::core::models::{DiscInfo, DriveInfo};
use crate::core::toc::{disc_info, to_cdtoc};

pub const SECTOR_BYTES: usize = 2352;
pub const SAMPLES_PER_SECTOR: usize = 588;

/// A source of raw 2352-byte CD-DA sectors, addressable by LBA.
///
/// Implemented both for physical drives (`CdReader`) and file/BIN-CUE backends,
/// which lets the entire rip pipeline be tested without optical media.
pub trait SectorSource: Send + Sync {
    fn read_sectors(&self, start_lba: u32, count: u32) -> Result<Vec<u8>>;
}

/// Thread-safe wrapper around a physical `CdReader`.
pub struct DriveSectorSource {
    reader: Mutex<CdReader>,
}

impl DriveSectorSource {
    pub fn open(path: Option<&str>) -> Result<Self> {
        let reader = match path {
            Some(p) => CdReader::open_path(p).map_err(|e| RipError::Drive(e.to_string()))?,
            None => CdReader::open_default().map_err(|e| RipError::Drive(e.to_string()))?,
        };
        Ok(Self {
            reader: Mutex::new(reader),
        })
    }

    pub fn read_toc(&self) -> Result<cd_da_reader::Toc> {
        let reader = self.reader.lock().unwrap();
        reader.read_toc().map_err(|e| RipError::Drive(e.to_string()))
    }

}

impl SectorSource for DriveSectorSource {
    fn read_sectors(&self, start_lba: u32, count: u32) -> Result<Vec<u8>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let reader = self.reader.lock().unwrap();
        let options = ReadOptions::default()
            .with_format(SectorReadFormat::Audio)
            .with_retry(RetryConfig::default().with_max_attempts(8))
            .with_read_speed(ReadSpeed::Unchanged);
        reader
            .read_sector_range(start_lba, count, &options)
            .map_err(|e| RipError::Drive(e.to_string()))
    }
}

/// Adapter for any `AudioSectorReader` (BIN/CUE images, synthetic test sources).
pub struct ImageSectorSource<T: AudioSectorReader> {
    inner: T,
}

impl<T: AudioSectorReader> ImageSectorSource<T> {
    pub fn new(inner: T) -> Self {
        Self { inner }
    }
}

impl<T: AudioSectorReader + Send + Sync> SectorSource for ImageSectorSource<T> {
    fn read_sectors(&self, start_lba: u32, count: u32) -> Result<Vec<u8>> {
        self.inner
            .read_audio_sectors(start_lba, count)
            .map_err(|e| RipError::Drive(e.to_string()))
    }
}

pub fn list_drives() -> Result<Vec<DriveInfo>> {
    let drives = CdReader::list_drives().map_err(|e| RipError::Drive(e.to_string()))?;
    Ok(drives
        .into_iter()
        .map(|d: RawDriveInfo| DriveInfo {
            path: d.path,
            has_audio_cd: d.has_audio_cd,
        })
        .collect())
}

/// Discover the selected drive (or the first with an audio CD) and read its TOC.
pub fn inspect_disc(drive_path: Option<String>) -> Result<(DriveSectorSource, DiscInfo, cdtoc::Toc)> {
    let path = match drive_path {
        Some(p) => p,
        None => list_drives()?
            .into_iter()
            .find(|d| d.has_audio_cd)
            .map(|d| d.path)
            .ok_or(RipError::NoDisc)?,
    };
    let source = DriveSectorSource::open(Some(&path))?;
    let reader_toc = source.read_toc()?;
    let cdtoc = to_cdtoc(&reader_toc)?;
    let info = disc_info(path, &reader_toc, &cdtoc);
    Ok((source, info, cdtoc))
}

/// Look up a drive's read offset correction (in stereo samples) in the
/// AccurateRip DriveOffsets.bin database.
pub async fn lookup_drive_offset(http: &reqwest::Client, vendor: &str, model: &str) -> Result<Option<i32>> {
    let response = http
        .get(AccurateRip::DRIVE_OFFSET_URL)
        .send()
        .await?;
    if !response.status().is_success() {
        return Ok(None);
    }
    let raw = response.bytes().await?;
    Ok(find_drive_offset(&raw, vendor, model))
}

pub fn find_drive_offset(raw: &[u8], vendor: &str, model: &str) -> Option<i32> {
    let parsed = AccurateRip::parse_drive_offsets(raw).ok()?;
    let map: BTreeMap<(String, String), i16> = parsed
        .into_iter()
        .map(|((v, m), offset)| ((v.to_owned(), m.to_owned()), offset))
        .collect();
    let v = vendor.trim().to_lowercase();
    let m = model.trim().to_lowercase();
    map.iter()
        .find(|((ev, em), _)| {
            (ev.eq_ignore_ascii_case(&v) || ev.is_empty()) && em.eq_ignore_ascii_case(&m)
        })
        .map(|(_, offset)| i32::from(*offset))
}
