use std::ffi::c_void;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use libflac_sys as flac;
use mp3lame_encoder::{Bitrate, Builder, FlushGap, InterleavedPcm, Quality, VbrMode};

use crate::core::error::{Result, RipError};
use crate::core::models::AudioFormat;

const SAMPLE_RATE: u32 = 44_100;
const CHANNELS: u32 = 2;
const BITS_PER_SAMPLE: u32 = 16;
const CHUNK_FRAMES: usize = 4096;

/// Encode raw CD-DA PCM (interleaved signed 16-bit little-endian stereo) to a file.
pub fn encode_pcm(pcm: &[u8], format: AudioFormat, out_path: &Path, compression: u32, vbr_quality: u8) -> Result<()> {
    if pcm.len() % 4 != 0 {
        return Err(RipError::Encode("PCM length is not frame-aligned".into()));
    }
    match format {
        AudioFormat::Flac => encode_flac(pcm, out_path, compression),
        AudioFormat::Mp3 => encode_mp3(pcm, out_path, vbr_quality),
    }
}

struct FlacClient {
    file: File,
}

unsafe extern "C" fn flac_write(
    _encoder: *const flac::FLAC__StreamEncoder,
    buffer: *const flac::FLAC__byte,
    bytes: usize,
    _samples: u32,
    _current_frame: u32,
    client_data: *mut c_void,
) -> flac::FLAC__StreamEncoderWriteStatus {
    let client = unsafe { &mut *(client_data as *mut FlacClient) };
    let slice = unsafe { std::slice::from_raw_parts(buffer, bytes) };
    match client.file.write_all(slice) {
        Ok(()) => flac::FLAC__STREAM_ENCODER_WRITE_STATUS_OK,
        Err(_) => flac::FLAC__STREAM_ENCODER_WRITE_STATUS_FATAL_ERROR,
    }
}

unsafe extern "C" fn flac_seek(
    _encoder: *const flac::FLAC__StreamEncoder,
    absolute_byte_offset: flac::FLAC__uint64,
    client_data: *mut c_void,
) -> flac::FLAC__StreamEncoderSeekStatus {
    let client = unsafe { &mut *(client_data as *mut FlacClient) };
    match client.file.seek(SeekFrom::Start(absolute_byte_offset)) {
        Ok(_) => flac::FLAC__STREAM_ENCODER_SEEK_STATUS_OK,
        Err(_) => flac::FLAC__STREAM_ENCODER_SEEK_STATUS_ERROR,
    }
}

unsafe extern "C" fn flac_tell(
    _encoder: *const flac::FLAC__StreamEncoder,
    absolute_byte_offset: *mut flac::FLAC__uint64,
    client_data: *mut c_void,
) -> flac::FLAC__StreamEncoderTellStatus {
    let client = unsafe { &mut *(client_data as *mut FlacClient) };
    match client.file.stream_position() {
        Ok(pos) => {
            unsafe { *absolute_byte_offset = pos };
            flac::FLAC__STREAM_ENCODER_TELL_STATUS_OK
        }
        Err(_) => flac::FLAC__STREAM_ENCODER_TELL_STATUS_ERROR,
    }
}

struct FlacEncoder {
    ptr: *mut flac::FLAC__StreamEncoder,
}

impl FlacEncoder {
    fn new() -> Result<Self> {
        let ptr = unsafe { flac::FLAC__stream_encoder_new() };
        if ptr.is_null() {
            return Err(RipError::Encode("failed to allocate FLAC encoder".into()));
        }
        Ok(Self { ptr })
    }

    fn set_bool(&self, setter: unsafe extern "C" fn(*mut flac::FLAC__StreamEncoder, flac::FLAC__bool) -> flac::FLAC__bool, value: bool) -> Result<()> {
        let ok = unsafe { setter(self.ptr, if value { 1 } else { 0 }) };
        if ok == 0 {
            return Err(flac_state_error(self.ptr));
        }
        Ok(())
    }

    fn set_u32(&self, setter: unsafe extern "C" fn(*mut flac::FLAC__StreamEncoder, u32) -> flac::FLAC__bool, value: u32) -> Result<()> {
        let ok = unsafe { setter(self.ptr, value) };
        if ok == 0 {
            return Err(flac_state_error(self.ptr));
        }
        Ok(())
    }

    fn set_u64(
        &self,
        setter: unsafe extern "C" fn(*mut flac::FLAC__StreamEncoder, u64) -> flac::FLAC__bool,
        value: u64,
    ) -> Result<()> {
        let ok = unsafe { setter(self.ptr, value) };
        if ok == 0 {
            return Err(flac_state_error(self.ptr));
        }
        Ok(())
    }

    fn init(&self, client: &mut FlacClient) -> Result<()> {
        let status = unsafe {
            flac::FLAC__stream_encoder_init_stream(
                self.ptr,
                Some(flac_write),
                Some(flac_seek),
                Some(flac_tell),
                None,
                client as *mut FlacClient as *mut c_void,
            )
        };
        if status != flac::FLAC__STREAM_ENCODER_INIT_STATUS_OK {
            return Err(RipError::Encode(format!(
                "FLAC init failed with status {status}"
            )));
        }
        Ok(())
    }

    fn process_interleaved(&self, samples: &[i32]) -> Result<()> {
        let ok = unsafe {
            flac::FLAC__stream_encoder_process_interleaved(
                self.ptr,
                samples.as_ptr(),
                (samples.len() / CHANNELS as usize) as u32,
            )
        };
        if ok == 0 {
            return Err(flac_state_error(self.ptr));
        }
        Ok(())
    }

    fn finish(&self) -> Result<()> {
        let ok = unsafe { flac::FLAC__stream_encoder_finish(self.ptr) };
        if ok == 0 {
            return Err(flac_state_error(self.ptr));
        }
        Ok(())
    }
}

impl Drop for FlacEncoder {
    fn drop(&mut self) {
        unsafe { flac::FLAC__stream_encoder_delete(self.ptr) };
    }
}

fn flac_state_error(ptr: *const flac::FLAC__StreamEncoder) -> RipError {
    let state = unsafe { flac::FLAC__stream_encoder_get_state(ptr) };
    let msg = unsafe {
        std::ffi::CStr::from_ptr(flac::FLAC__stream_encoder_get_resolved_state_string(ptr))
            .to_string_lossy()
            .into_owned()
    };
    RipError::Encode(format!("FLAC encoder error ({state}): {msg}"))
}

fn encode_flac(pcm: &[u8], out_path: &Path, compression: u32) -> Result<()> {
    let file = File::create(out_path)?;
    let mut client = FlacClient { file };
    let encoder = FlacEncoder::new()?;
    encoder.set_u32(flac::FLAC__stream_encoder_set_channels, CHANNELS)?;
    encoder.set_u32(flac::FLAC__stream_encoder_set_bits_per_sample, BITS_PER_SAMPLE)?;
    encoder.set_u32(flac::FLAC__stream_encoder_set_sample_rate, SAMPLE_RATE)?;
    encoder.set_u32(
        flac::FLAC__stream_encoder_set_compression_level,
        compression.min(8),
    )?;
    encoder.set_u64(
        flac::FLAC__stream_encoder_set_total_samples_estimate,
        (pcm.len() / 4) as u64,
    )?;
    encoder.set_bool(flac::FLAC__stream_encoder_set_verify, true)?;
    encoder.set_bool(flac::FLAC__stream_encoder_set_streamable_subset, true)?;
    encoder.init(&mut client)?;

    for chunk in pcm.chunks(CHUNK_FRAMES * 4) {
        let samples: Vec<i32> = chunk
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as i32)
            .collect();
        encoder.process_interleaved(&samples)?;
    }
    encoder.finish()?;
    client.file.flush()?;
    Ok(())
}

fn quality_from_vbr(v: u8) -> Quality {
    match v {
        0 => Quality::Best,
        1 => Quality::SecondBest,
        2 => Quality::NearBest,
        3 => Quality::VeryNice,
        4 => Quality::Nice,
        5 => Quality::Good,
        6 => Quality::Decent,
        7 => Quality::Ok,
        8 => Quality::SecondWorst,
        _ => Quality::Worst,
    }
}

fn encode_mp3(pcm: &[u8], out_path: &Path, vbr_quality: u8) -> Result<()> {
    let mut encoder = Builder::new()
        .ok_or_else(|| RipError::Encode("LAME builder failed".into()))?
        .with_num_channels(2)
        .map_err(|e| RipError::Encode(format!("LAME channels error: {e:?}")))?
        .with_sample_rate(SAMPLE_RATE)
        .map_err(|e| RipError::Encode(format!("LAME sample rate error: {e:?}")))?
        .with_brate(Bitrate::Kbps320)
        .map_err(|e| RipError::Encode(format!("LAME bitrate error: {e:?}")))?
        .with_vbr_mode(VbrMode::Mtrh)
        .map_err(|e| RipError::Encode(format!("LAME VBR mode error: {e:?}")))?
        .with_vbr_quality(quality_from_vbr(vbr_quality))
        .map_err(|e| RipError::Encode(format!("LAME VBR quality error: {e:?}")))?
        .with_to_write_vbr_tag(true)
        .map_err(|e| RipError::Encode(format!("LAME VBR tag error: {e:?}")))?
        .build()
        .map_err(|e| RipError::Encode(format!("LAME init error: {e:?}")))?;

    // LAME encodes 1152 samples (one MPEG-1 Layer III granule pair) per call.
    let mut out = Vec::with_capacity(pcm.len() / 3 + 8192);
    for chunk in pcm.chunks_exact(1152 * 4) {
        let i16_samples: Vec<i16> = chunk
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        encoder
            .encode_to_vec(InterleavedPcm(&i16_samples), &mut out)
            .map_err(|e| RipError::Encode(format!("LAME encode error: {e:?}")))?;
    }
    encoder
        .flush_to_vec::<FlushGap>(&mut out)
        .map_err(|e| RipError::Encode(format!("LAME flush error: {e:?}")))?;

    // Insert the Xing/Info VBR header after any ID3v2 tag (LAME writes none here).
    if encoder.lame_tag_size() > 0 {
        let mut tag = Vec::with_capacity(encoder.lame_tag_size());
        if let Some(size) = encoder.lame_tag_encode_to_vec(&mut tag) {
            let at = encoder.id3v2_tag_size().min(out.len());
            out.splice(at..at, tag.iter().take(size.get()).copied());
        }
    }

    std::fs::write(out_path, out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_silence_to_flac_and_mp3() {
        let dir = tempfile::tempdir().unwrap();
        let pcm = vec![0u8; 44100 * 4]; // 1 second of silence
        let flac_path = dir.path().join("test.flac");
        let mp3_path = dir.path().join("test.mp3");
        encode_pcm(&pcm, AudioFormat::Flac, &flac_path, 5, 2).unwrap();
        encode_pcm(&pcm, AudioFormat::Mp3, &mp3_path, 5, 2).unwrap();
        assert!(std::fs::metadata(&flac_path).unwrap().len() > 100);
        assert!(std::fs::metadata(&mp3_path).unwrap().len() > 100);
    }
}
