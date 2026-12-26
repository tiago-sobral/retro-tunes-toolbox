# CD-DA Ripper

A standalone, cross-platform CD-DA ripper built for archival preservation: bit-perfect
extraction with drive offset correction, AccurateRip / CTDB verification, FLAC and MP3
encoding, MusicBrainz metadata and cover art, plus a `.cue` sheet and detailed rip log.

Desktop app (Tauri v2 + React/TypeScript) and headless CLI share the same Rust core.
The desktop app also includes modular renderers for SNES SPC/RSN, tracker modules,
and MIDI files (FluidSynth + SoundFont → MP3/FLAC).

## Features

- **Secure reading** — contiguous full-disc read, read-twice comparison with subdividing
  retries, and a second full pass for whole-disc verification.
- **Drive offset correction** — AccurateRip stereo-sample convention, including lead-out
  overread when the drive supports it. Offsets can be looked up in the AccurateRip
  `DriveOffsets.bin` database from the UI or CLI.
- **Bit-perfect verification** — AccurateRip v1/v2 and CTDB checksums compared against
  online reference databases; per-track checksums and confidence are written to the log.
- **Lossless + portable output** — FLAC (levels 0–8, verified STREAMINFO MD5) and
  MP3 (LAME VBR), both tagged with track/album metadata and embedded front cover art.
- **Metadata** — MusicBrainz DiscID lookup with fuzzy TOC fallback, Cover Art Archive
  with release-group and iTunes fallbacks, 1 req/s throttling and 503 retries.
- **Archival extras** — `.cue` sheet and rip log alongside lossless files, configurable
  file/folder naming template, sanitized cross-platform paths.
- **Extra source modules** — render SNES `.rsn`/`.spc` (game-music-emu), tracker
  modules (xmp), and Standard MIDI files (FluidSynth + a `.sf2`/`.sf3` SoundFont)
  to MP3 or FLAC.

## Requirements

- Rust 1.99+ (for `cdtoc`), Node.js 20+, CMake and a C compiler (for `libflac-sys`).
- For the optional source modules: `ffmpeg` (RSN/module encoding), `xmp`
  (tracker modules), `fluidsynth` with a SoundFont (MIDI), and `bsdtar`/7-Zip
  (RSN archives). macOS: `brew install ffmpeg xmp fluid-synth p7zip` — FluidSynth
  includes `VintageDreamsWaves-v2.sf2`, which is auto-detected. You can also pick
  a custom SoundFont in the MIDI panel or set `FLUIDSYNTH_SOUNDFONT`.
- macOS 12+, Windows 10+, or Linux with optical drive access to raw CD-DA sectors
  (`SG_IO` on Linux — see [udev rules](packaging/linux/99-cd-da-ripper.rules)).
- An internal or USB optical drive that supports digital audio extraction.

## Build & run

```bash
npm install
npm run tauri dev          # desktop app
npm run build              # TypeScript + Vite frontend only
cargo test --manifest-path src-tauri/Cargo.toml
cargo run --manifest-path src-tauri/Cargo.toml --bin cd-ripper-cli -- --help
npm run tauri build        # platform installer / bundle
```

## CLI

```bash
cd-ripper-cli drives
cd-ripper-cli inspect
cd-ripper-cli offset 'HL-DT-ST' 'DVD+-RW GH50N'
cd-ripper-cli metadata '4+96+2D2B+6256+B327+D84A'
cd-ripper-cli rip --format flac --format mp3 --offset 667 --dest ~/Music/Rips
```

`--offset` uses the AccurateRip convention (positive = drive reads audio earlier than
the requested LBA). Look up your drive with `offset` and store the value in the app.

## Platform notes

- **macOS**: Music (Apple Music) may claim the drive on insert. Set
  *Music → Settings → Files → On CD insert: Ignore*, otherwise the drive stays busy.
  For distribution, build with a Developer ID certificate and notarize the DMG
  (no App Store sandbox, since raw optical access is required). If `tauri build`
  fails in `bundle_dmg.sh` with an AppleScript/Finder timeout, build the `.app`
  with `npm run tauri build -- --bundles app` and package/notarize the DMG separately.
- **Windows**: no special driver needed for standard ATAPI/SCSI optical drives.
- **Linux**: the user needs access to the optical device (`sg_io`). Install
  `packaging/linux/99-cd-da-ripper.rules` into `/etc/udev/rules.d/` and re-log in.

## Licensing

The application code is MIT licensed. Third-party components have their own licenses;
notably the MP3 encoder (`mp3lame-encoder` / LAME) is **LGPL-3.0**. See
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) before redistributing binaries.
