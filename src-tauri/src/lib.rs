pub mod commands;
pub mod core;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::drives_list,
            commands::disc_inspect,
            commands::metadata_lookup,
            commands::cover_fetch,
            commands::drive_offset_lookup,
            commands::default_options,
            commands::rsn_probe,
            commands::rsn_extract,
            commands::xmp_probe,
            commands::xmp_extract,
            commands::midi_default_soundfont,
            commands::midi_probe,
            commands::midi_extract,
            commands::start_rip,
        ])
        .run(tauri::generate_context!())
        .expect("error while running CD-DA Ripper");
}
