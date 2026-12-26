# Third-party notices

CD-DA Ripper links against the following third-party libraries:

| Component | License | Purpose |
| --- | --- | --- |
| `cd-da-reader` | MIT | Raw CD-DA sector reading across platforms |
| `cdtoc` | WTFPL | CDTOC parsing, AccurateRip/CTDB/MusicBrainz IDs and checksum databases |
| `libflac-sys` / libFLAC | BSD-3-Clause | FLAC encoding |
| `mp3lame-encoder` / `mp3lame-sys` / LAME | LGPL-3.0 | MP3 VBR encoding |
| `lofty` | MIT | Audio metadata and embedded cover art |
| `tauri` | MIT / Apache-2.0 | Desktop shell |
| `reqwest`, `tokio`, `serde`, `clap`, `chrono`, `base64`, `crc32fast`, `dirs` | MIT / Apache-2.0 | Runtime support |

## LGPL-3.0 (LAME MP3 encoder)

The MP3 encoder is licensed under the GNU Lesser General Public License v3.0.
If you distribute a binary build that includes LAME statically, you must comply with
LGPL-3.0 section 4 (provide the corresponding source and the means to relink the
application against a modified version of the library), or dynamically link against a
system-provided `libmp3lame` shared library. Keep the LAME copyright and license
notices with distributed binaries.

The full license texts for each crate are available in the crates.io packages and in
the Cargo registry cache after building.
