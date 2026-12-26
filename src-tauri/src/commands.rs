use base64::Engine;
use cdtoc::Toc as Cdtoc;
use tauri::{Emitter, Window};

use crate::core::drive::{inspect_disc, list_drives, lookup_drive_offset};
use crate::core::metadata::MetadataClient;
use crate::core::midi::{extract_midi, probe_midi, MidiExtractRequest, MidiProbeResult};
use crate::core::models::{DiscInfo, DriveInfo, ReleaseInfo, RipOptions, RipProgress, RipResult};
use crate::core::pipeline::rip_disc;
use crate::core::rsn::{
    extract_rsn, probe_rsn, RsnExtractRequest, RsnExtractResult, RsnProbeResult,
};
use crate::core::verify::verification_http_client;
use crate::core::xmp::{extract_module, probe_module, XmpExtractRequest, XmpExtractResult, XmpProbeResult};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[tauri::command]
pub fn drives_list() -> Result<Vec<DriveInfo>, String> {
    list_drives().map_err(err)
}

#[tauri::command]
pub fn disc_inspect(drive_path: Option<String>) -> Result<DiscInfo, String> {
    let (_source, info, _toc) = inspect_disc(drive_path).map_err(err)?;
    Ok(info)
}

#[tauri::command]
pub async fn metadata_lookup(cdtoc: String) -> Result<Vec<ReleaseInfo>, String> {
    let toc = Cdtoc::from_cdtoc(&cdtoc).map_err(err)?;
    let client = MetadataClient::new().map_err(err)?;
    client.lookup(&toc).await.map_err(err)
}

#[tauri::command]
pub async fn cover_fetch(release: ReleaseInfo) -> Result<Option<String>, String> {
    let client = MetadataClient::new().map_err(err)?;
    let bytes = client.fetch_cover(&release).await.map_err(err)?;
    Ok(bytes.map(|b| {
        let mime = if b.starts_with(&[0x89, b'P', b'N', b'G']) {
            "image/png"
        } else {
            "image/jpeg"
        };
        format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(b))
    }))
}

#[tauri::command]
pub async fn drive_offset_lookup(vendor: String, model: String) -> Result<Option<i32>, String> {
    let http = verification_http_client().map_err(err)?;
    lookup_drive_offset(&http, &vendor, &model).await.map_err(err)
}

#[tauri::command]
pub fn default_options() -> RipOptions {
    RipOptions::default()
}

#[tauri::command]
pub fn rsn_probe(path: String) -> Result<RsnProbeResult, String> {
    probe_rsn(&path).map_err(err)
}

#[tauri::command]
pub fn rsn_extract(request: RsnExtractRequest) -> Result<RsnExtractResult, String> {
    extract_rsn(&request).map_err(err)
}

#[tauri::command]
pub fn xmp_probe(path: String) -> Result<XmpProbeResult, String> {
    probe_module(&path).map_err(err)
}

#[tauri::command]
pub fn xmp_extract(request: XmpExtractRequest) -> Result<XmpExtractResult, String> {
    extract_module(&request).map_err(err)
}

#[tauri::command]
pub fn midi_default_soundfont() -> Option<String> {
    crate::core::midi::default_soundfont().map(|p| p.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn midi_probe(path: String, soundfont_path: Option<String>) -> Result<MidiProbeResult, String> {
    probe_midi(&path, soundfont_path.as_deref()).map_err(err)
}

#[tauri::command]
pub async fn midi_extract(request: MidiExtractRequest) -> Result<crate::core::midi::MidiExtractResult, String> {
    tokio::task::spawn_blocking(move || extract_midi(&request))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn start_rip(
    window: Window,
    cdtoc: String,
    options: RipOptions,
    release: Option<ReleaseInfo>,
    cover_data_url: Option<String>,
) -> Result<RipResult, String> {
    let expected_toc = Cdtoc::from_cdtoc(&cdtoc).map_err(err)?;
    let source = crate::core::drive::DriveSectorSource::open(options.drive_path.as_deref())
        .map_err(err)?;
    let current_toc = crate::core::toc::to_cdtoc(&source.read_toc().map_err(err)?)
        .map_err(err)?;
    if current_toc.to_string() != expected_toc.to_string() {
        return Err("the disc in the drive has changed since inspection; rescan before ripping".into());
    }
    let toc = expected_toc;
    let cover = cover_data_url
        .and_then(|s| s.split_once(',').map(|(_, b64)| b64.to_owned()))
        .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok());

    tokio::task::spawn_blocking(move || {
        let handle = tokio::runtime::Handle::current();
        handle.block_on(rip_disc(
            &source,
            &toc,
            &options,
            release,
            cover,
            |p: RipProgress| {
                let _ = window.emit("rip-progress", p);
            },
        ))
    })
    .await
    .map_err(err)?
    .map_err(err)
}
