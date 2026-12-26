import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AudioFormat,
  DiscInfo,
  DriveInfo,
  MidiExtractResult,
  MidiProbeResult,
  ReleaseInfo,
  RipOptions,
  RipProgress,
  RipResult,
  RsnExtractResult,
  RsnProbeResult,
  XmpExtractResult,
  XmpProbeResult,
} from "./types";

const DEFAULT_TEMPLATE = "{artist}/{album} ({year})/{track:02} - {title}";

type ModuleId = "cd" | "snes" | "mod" | "midi";

const MODULES: { id: ModuleId; label: string; sub: string }[] = [
  { id: "cd", label: "CD PLAYER", sub: "Red Book ripper" },
  { id: "snes", label: "SNES SPC", sub: "RSN / SPC renderer" },
  { id: "mod", label: "MODULE", sub: "MOD / S3M / XM / IT" },
  { id: "midi", label: "MIDI", sub: "FluidSynth / SF2" },
];

export default function App() {
  const [activeModule, setActiveModule] = useState<ModuleId>("cd");
  const [drives, setDrives] = useState<DriveInfo[]>([]);
  const [selectedDrive, setSelectedDrive] = useState<string>("");
  const [disc, setDisc] = useState<DiscInfo | null>(null);
  const [status, setStatus] = useState<string>("Checking optical drives…");
  const [error, setError] = useState<string | null>(null);

  const [releases, setReleases] = useState<ReleaseInfo[]>([]);
  const [selectedRelease, setSelectedRelease] = useState<ReleaseInfo | null>(
    null,
  );
  const [cover, setCover] = useState<string | null>(null);
  const [metadataLoading, setMetadataLoading] = useState(false);

  const [options, setOptions] = useState<RipOptions>({
    destination: "",
    formats: ["flac"],
    offsetSamples: 0,
    secure: true,
    verify: true,
    flacCompression: 5,
    mp3VbrQuality: 2,
    namingTemplate: DEFAULT_TEMPLATE,
    writeCue: true,
    writeLog: true,
  });
  const [vendor, setVendor] = useState("");
  const [model, setModel] = useState("");

  const [ripping, setRipping] = useState(false);
  const [progress, setProgress] = useState<RipProgress | null>(null);
  const [result, setResult] = useState<RipResult | null>(null);

  // RSN / SPC game-music extraction
  const [rsnPath, setRsnPath] = useState<string>("");
  const [rsnProbe, setRsnProbe] = useState<RsnProbeResult | null>(null);
  const [rsnSelected, setRsnSelected] = useState<number[]>([]);
  const [rsnDest, setRsnDest] = useState<string>("");
  const [rsnFormat, setRsnFormat] = useState<AudioFormat>("mp3");
  const [rsnBitrate, setRsnBitrate] = useState<number>(192);
  const [rsnDefaultDuration, setRsnDefaultDuration] = useState<number>(180);
  const [rsnBusy, setRsnBusy] = useState(false);
  const [rsnStatus, setRsnStatus] = useState<string | null>(null);
  const [rsnError, setRsnError] = useState<string | null>(null);
  const [rsnResult, setRsnResult] = useState<RsnExtractResult | null>(null);

  // Module-music (xmp) extraction
  const [xmpPath, setXmpPath] = useState<string>("");
  const [xmpProbe, setXmpProbe] = useState<XmpProbeResult | null>(null);
  const [xmpDest, setXmpDest] = useState<string>("");
  const [xmpFormat, setXmpFormat] = useState<"mp3" | "flac" | "wav">("mp3");
  const [xmpBitrate, setXmpBitrate] = useState<number>(192);
  const [xmpMaxDuration, setXmpMaxDuration] = useState<number>(600);
  const [xmpBusy, setXmpBusy] = useState(false);
  const [xmpStatus, setXmpStatus] = useState<string | null>(null);
  const [xmpError, setXmpError] = useState<string | null>(null);
  const [xmpResult, setXmpResult] = useState<XmpExtractResult | null>(null);

  // MIDI rendering (fluidsynth + SoundFont)
  const [midiPath, setMidiPath] = useState<string>("");
  const [midiProbe, setMidiProbe] = useState<MidiProbeResult | null>(null);
  const [midiDest, setMidiDest] = useState<string>("");
  const [midiFormat, setMidiFormat] = useState<AudioFormat>("mp3");
  const [midiSoundfont, setMidiSoundfont] = useState<string>("");
  const [midiDefaultSoundfont, setMidiDefaultSoundfont] = useState<string | null>(
    null,
  );
  const [midiGain, setMidiGain] = useState<number>(0.7);
  const [midiVbrQuality, setMidiVbrQuality] = useState<number>(2);
  const [midiMaxDuration, setMidiMaxDuration] = useState<number>(600);
  const [midiBusy, setMidiBusy] = useState(false);
  const [midiStatus, setMidiStatus] = useState<string | null>(null);
  const [midiError, setMidiError] = useState<string | null>(null);
  const [midiResult, setMidiResult] = useState<MidiExtractResult | null>(null);

  const inspect = useCallback(async (drivePath: string | null) => {
    setError(null);
    try {
      const info = await invoke<DiscInfo>("disc_inspect", { drivePath });
      setDisc(info);
      setSelectedDrive(info.drivePath);
      setStatus(`Disc ready: ${info.trackCount} audio tracks`);
      setReleases([]);
      setSelectedRelease(null);
      setCover(null);
      setResult(null);
    } catch (e) {
      setDisc(null);
      setStatus(
        String(e).includes("no optical drive")
          ? "No audio CD detected"
          : "Insert an audio CD and rescan",
      );
    }
  }, []);

  const refreshDrives = useCallback(async () => {
    try {
      const list = await invoke<DriveInfo[]>("drives_list");
      setDrives(list);
      const withDisc = list.find((d) => d.hasAudioCd);
      setStatus(
        withDisc
          ? `Audio CD detected in ${withDisc.path}`
          : "No audio CD detected — insert a disc and rescan",
      );
      await inspect(withDisc?.path ?? null);
    } catch (e) {
      setError(String(e));
      setStatus("Unable to enumerate drives");
    }
  }, [inspect]);

  useEffect(() => {
    invoke<RipOptions>("default_options")
      .then((defaults) => setOptions(defaults))
      .catch(() => {});
    invoke<string | null>("midi_default_soundfont")
      .then(setMidiDefaultSoundfont)
      .catch(() => {});
    refreshDrives();
    const unlisten = listen<RipProgress>("rip-progress", (event) => {
      setProgress(event.payload);
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [refreshDrives]);

  const fetchMetadata = async () => {
    if (!disc) return;
    setMetadataLoading(true);
    setError(null);
    try {
      const found = await invoke<ReleaseInfo[]>("metadata_lookup", {
        cdtoc: disc.cdtoc,
      });
      setReleases(found);
      if (found.length > 0) {
        await selectRelease(found[0]);
      }
    } catch (e) {
      setError(`Metadata lookup failed: ${e}`);
    } finally {
      setMetadataLoading(false);
    }
  };

  const selectRelease = async (release: ReleaseInfo) => {
    setSelectedRelease(release);
    setCover(null);
    try {
      const dataUrl = await invoke<string | null>("cover_fetch", { release });
      setCover(dataUrl);
    } catch {
      setCover(null);
    }
  };

  const lookupOffset = async () => {
    try {
      const offset = await invoke<number | null>("drive_offset_lookup", {
        vendor,
        model,
      });
      if (offset !== null) {
        setOptions((o) => ({ ...o, offsetSamples: offset }));
        setStatus(`Found AccurateRip offset: ${offset} samples`);
      } else {
        setStatus("Drive not found in AccurateRip offset database");
      }
    } catch (e) {
      setError(String(e));
    }
  };

  const chooseDestination = async () => {
    const chosen = await open({ directory: true, multiple: false });
    if (chosen) {
      setOptions((o) => ({ ...o, destination: chosen }));
    }
  };

  const toggleFormat = (format: AudioFormat) => {
    setOptions((o) => {
      const has = o.formats.includes(format);
      const formats = has
        ? o.formats.filter((f) => f !== format)
        : [...o.formats, format];
      return { ...o, formats: formats.length ? formats : o.formats };
    });
  };

  const startRip = async () => {
    if (!disc) return;
    setError(null);
    setResult(null);
    setRipping(true);
    setProgress({ stage: "reading", percent: 0, message: "Starting…" });
    try {
      const ripResult = await invoke<RipResult>("start_rip", {
        cdtoc: disc.cdtoc,
        options: { ...options, drivePath: selectedDrive || null },
        release: selectedRelease,
        coverDataUrl: cover,
      });
      setResult(ripResult);
    } catch (e) {
      setError(`Rip failed: ${e}`);
    } finally {
      setRipping(false);
    }
  };

  const fmtDuration = (seconds?: number | null) => {
    if (seconds == null || !Number.isFinite(seconds)) return "—";
    const total = Math.max(0, Math.round(seconds));
    const m = Math.floor(total / 60);
    const s = total % 60;
    return `${m}:${String(s).padStart(2, "0")}`;
  };

  const chooseRsnFile = async () => {
    setRsnError(null);
    setRsnStatus(null);
    setRsnResult(null);
    const chosen = await open({
      multiple: false,
      directory: false,
      // No filters: allow all files to be selected
    });
    if (!chosen) return;
    const path = typeof chosen === "string" ? chosen : chosen;
    setRsnPath(path);
    setRsnProbe(null);
    setRsnSelected([]);
    setRsnBusy(true);
    try {
      const probe = await invoke<RsnProbeResult>("rsn_probe", { path });
      setRsnProbe(probe);
      setRsnSelected(probe.tracks.map((t) => t.index));
      if (!rsnDest) {
        setRsnDest(options.destination || "");
      }
      setRsnStatus(
        `Found ${probe.tracks.length} track${probe.tracks.length === 1 ? "" : "s"}`,
      );
    } catch (e) {
      setRsnError(String(e));
    } finally {
      setRsnBusy(false);
    }
  };

  const chooseRsnDest = async () => {
    const chosen = await open({ directory: true, multiple: false });
    if (chosen && typeof chosen === "string") {
      setRsnDest(chosen);
    }
  };

  const toggleRsnTrack = (index: number) => {
    setRsnSelected((prev) =>
      prev.includes(index) ? prev.filter((i) => i !== index) : [...prev, index],
    );
  };

  const extractRsn = async () => {
    if (!rsnPath || rsnSelected.length === 0) return;
    const destinationDir = rsnDest || options.destination;
    if (!destinationDir) {
      setRsnError("Choose a destination folder for the extracted files.");
      return;
    }
    setRsnBusy(true);
    setRsnError(null);
    setRsnStatus(`Rendering ${rsnSelected.length} track(s)…`);
    setRsnResult(null);
    try {
      const res = await invoke<RsnExtractResult>("rsn_extract", {
        request: {
          sourcePath: rsnPath,
          trackIndices: rsnSelected,
          destinationDir,
          format: rsnFormat,
          bitrateKbps: rsnBitrate,
          defaultDurationSeconds: rsnDefaultDuration,
        },
      });
      setRsnResult(res);
      setRsnStatus(
        `Extracted ${res.files.length} track${res.files.length === 1 ? "" : "s"} to ${rsnFormat.toUpperCase()}`,
      );
    } catch (e) {
      setRsnError(String(e));
      setRsnStatus(null);
    } finally {
      setRsnBusy(false);
    }
  };

  const chooseXmpFile = async () => {
    setXmpError(null);
    setXmpStatus(null);
    setXmpResult(null);
    const chosen = await open({
      multiple: false,
      directory: false,
      filters: [
        {
          name: "Tracker modules",
          extensions: [
            "mod",
            "s3m",
            "xm",
            "it",
            "mtm",
            "669",
            "far",
            "ult",
            "stm",
            "med",
            "okt",
            "amf",
            "mt2",
            "ptm",
            "dsm",
            "gdm",
            "psm"
          ],
        },
        { name: "All files", extensions: ["*"] },
      ],
    });
    if (!chosen) return;
    const path = typeof chosen === "string" ? chosen : chosen;
    setXmpPath(path);
    setXmpProbe(null);
    setXmpBusy(true);
    try {
      const probe = await invoke<XmpProbeResult>("xmp_probe", { path });
      setXmpProbe(probe);
      if (!xmpDest) setXmpDest(options.destination || "");
      setXmpStatus(probe.title ? `Loaded: ${probe.title}` : "Module loaded");
    } catch (e) {
      setXmpError(String(e));
    } finally {
      setXmpBusy(false);
    }
  };

  const chooseXmpDest = async () => {
    const chosen = await open({ directory: true, multiple: false });
    if (chosen && typeof chosen === "string") setXmpDest(chosen);
  };

  const extractXmp = async () => {
    if (!xmpPath) return;
    const destinationDir = xmpDest || options.destination;
    if (!destinationDir) {
      setXmpError("Choose a destination folder for the rendered file.");
      return;
    }
    setXmpBusy(true);
    setXmpError(null);
    setXmpStatus("Rendering module…");
    setXmpResult(null);
    try {
      const res = await invoke<XmpExtractResult>("xmp_extract", {
        request: {
          sourcePath: xmpPath,
          destinationDir,
          format: xmpFormat,
          bitrateKbps: xmpBitrate,
          maxDurationSeconds: xmpMaxDuration,
        },
      });
      setXmpResult(res);
      setXmpStatus(`Rendered to ${xmpFormat.toUpperCase()}`);
    } catch (e) {
      setXmpError(String(e));
      setXmpStatus(null);
    } finally {
      setXmpBusy(false);
    }
  };

  const chooseMidiFile = async () => {
    setMidiError(null);
    setMidiStatus(null);
    setMidiResult(null);
    setMidiProbe(null);
    const chosen = await open({
      multiple: false,
      directory: false,
      filters: [
        { name: "MIDI files", extensions: ["mid", "midi", "kar"] },
        { name: "All files", extensions: ["*"] },
      ],
    });
    if (!chosen || typeof chosen !== "string") return;
    setMidiPath(chosen);
    if (!midiDest) setMidiDest(options.destination || "");
    setMidiStatus("Loading MIDI…");
  };

  useEffect(() => {
    if (!midiPath) {
      setMidiProbe(null);
      return;
    }
    let stale = false;
    setMidiBusy(true);
    invoke<MidiProbeResult>("midi_probe", {
      path: midiPath,
      soundfontPath: midiSoundfont || null,
    })
      .then((probe) => {
        if (!stale) {
          setMidiProbe(probe);
          setMidiStatus(
            probe.title ? `Loaded: ${probe.title}` : "MIDI loaded",
          );
        }
      })
      .catch((e) => {
        if (!stale) {
          setMidiProbe(null);
          setMidiError(String(e));
          setMidiStatus(null);
        }
      })
      .finally(() => {
        if (!stale) setMidiBusy(false);
      });
    return () => {
      stale = true;
    };
  }, [midiPath, midiSoundfont]);

  const chooseMidiSoundfont = async () => {
    const chosen = await open({
      multiple: false,
      directory: false,
      filters: [
        { name: "SoundFonts", extensions: ["sf2", "sf3", "dls"] },
        { name: "All files", extensions: ["*"] },
      ],
    });
    if (chosen && typeof chosen === "string") {
      setMidiSoundfont(chosen);
      setMidiError(null);
    }
  };

  const chooseMidiDest = async () => {
    const chosen = await open({ directory: true, multiple: false });
    if (chosen && typeof chosen === "string") setMidiDest(chosen);
  };

  const extractMidi = async () => {
    if (!midiPath) return;
    const destinationDir = midiDest || options.destination;
    if (!destinationDir) {
      setMidiError("Choose a destination folder for the rendered file.");
      return;
    }
    setMidiBusy(true);
    setMidiError(null);
    setMidiStatus("Rendering MIDI…");
    setMidiResult(null);
    try {
      const res = await invoke<MidiExtractResult>("midi_extract", {
        request: {
          sourcePath: midiPath,
          destinationDir,
          format: midiFormat,
          soundfontPath: midiSoundfont || null,
          gain: midiGain,
          mp3VbrQuality: midiVbrQuality,
          maxDurationSeconds: midiMaxDuration,
        },
      });
      setMidiResult(res);
      setMidiStatus(`Rendered to ${midiFormat.toUpperCase()}`);
    } catch (e) {
      setMidiError(String(e));
      setMidiStatus(null);
    } finally {
      setMidiBusy(false);
    }
  };

  const duration = disc
    ? `${Math.floor(disc.durationSeconds / 60)}:${String(disc.durationSeconds % 60).padStart(2, "0")}`
    : "--:--";

  const moduleStatus =
    activeModule === "cd"
      ? status
      : activeModule === "snes"
        ? (rsnStatus ??
          (rsnProbe
            ? `${rsnProbe.tracks.length} tracks loaded`
            : "No RSN/SPC loaded"))
        : activeModule === "mod"
          ? (xmpStatus ?? (xmpProbe ? "Module loaded" : "No module loaded"))
          : (midiStatus ?? (midiProbe ? "MIDI loaded" : "No MIDI loaded"));

  return (
    <div className="app hi-fi">
      <header className="rack-header">
        <div className="brand">
          <div className="brand-mark">
            <span className="led on" />
            <span className="brand-name">
              AUDIO<span className="brand-accent">RACK</span>
            </span>
          </div>
          <p className="brand-tag">modular audio extraction system</p>
        </div>
        <div className="rack-display">
          <span className="display-label">SOURCE</span>
          <span className="display-value">
            {MODULES.find((m) => m.id === activeModule)?.label}
          </span>
          <span className="display-sub">{moduleStatus}</span>
        </div>
      </header>

      <nav className="module-selector" aria-label="Modules">
        {MODULES.map((m) => (
          <button
            key={m.id}
            className={`module-btn ${activeModule === m.id ? "active" : ""}`}
            onClick={() => setActiveModule(m.id)}
          >
            <span className="module-led">
              <span className={`led ${activeModule === m.id ? "on" : ""}`} />
            </span>
            <span className="module-btn-label">{m.label}</span>
            <span className="module-btn-sub">{m.sub}</span>
          </button>
        ))}
      </nav>

      {error && activeModule === "cd" && <div className="error">{error}</div>}

      {activeModule === "cd" && (
        <div className="module-panel">
          <div className="panel-title">
            <span className="panel-index">01</span>
            <h2>COMPACT DISC TRANSPORT</h2>
            <div className="panel-rule" />
          </div>

          <section className="card">
            <div className="card-head">
              <h3>Disc</h3>
              <div className="head-actions">
                <span className={`badge ${disc ? "ok" : "muted"}`}>
                  {status}
                </span>
                <button
                  className="secondary"
                  onClick={refreshDrives}
                  disabled={ripping}
                >
                  Rescan drives
                </button>
              </div>
            </div>
            <div className="row">
              <label>
                Drive
                <select
                  value={selectedDrive}
                  onChange={(e) => {
                    setSelectedDrive(e.target.value);
                    inspect(e.target.value || null);
                  }}
                  disabled={ripping}
                >
                  <option value="">Auto-select</option>
                  {drives.map((d) => (
                    <option key={d.path} value={d.path}>
                      {d.path} {d.hasAudioCd ? "(audio CD)" : ""}
                    </option>
                  ))}
                </select>
              </label>
              {disc && (
                <div className="disc-meta">
                  <span>{disc.trackCount} tracks</span>
                  <span>{duration}</span>
                  <span className="mono">
                    MB ID: {disc.musicbrainzId || "—"}
                  </span>
                  <span className="mono">
                    AR ID: {disc.accurateripId || "—"}
                  </span>
                </div>
              )}
            </div>
            {disc && (
              <details>
                <summary>CDTOC &amp; track layout</summary>
                <div className="mono small">{disc.cdtoc}</div>
                <div className="track-list">
                  {disc.tracks.map((t) => (
                    <div key={t.number} className="small">
                      <span className="mono">
                        {String(t.number).padStart(2, "0")}
                      </span>
                      <span>LBA {t.startLba}</span>
                      <span>{t.sectors} sectors</span>
                      <span>{t.isAudio ? "audio" : "data"}</span>
                    </div>
                  ))}
                </div>
              </details>
            )}
          </section>

          <section className="card">
            <div className="card-head">
              <h3>Metadata</h3>
              <button
                className="secondary"
                onClick={fetchMetadata}
                disabled={!disc || metadataLoading || ripping}
              >
                {metadataLoading ? "Looking up…" : "Fetch from MusicBrainz"}
              </button>
            </div>
            {releases.length > 0 ? (
              <div className="metadata-layout">
                <div className="cover-box">
                  {cover ? (
                    <img src={cover} alt="Album cover" />
                  ) : (
                    <span className="muted">No cover art</span>
                  )}
                </div>
                <div className="release-list">
                  {releases.map((r, i) => (
                    <button
                      key={r.id}
                      className={`release-item ${selectedRelease?.id === r.id ? "selected" : ""}`}
                      onClick={() => selectRelease(r)}
                      disabled={ripping}
                    >
                      <strong>
                        {r.artist} — {r.title}
                      </strong>
                      <span className="small muted">
                        {r.date ?? "Unknown date"} · {r.country ?? "?"} ·{" "}
                        {r.tracks.length} tracks · score {r.score}
                        {i === 0 ? " · best match" : ""}
                      </span>
                    </button>
                  ))}
                </div>
              </div>
            ) : (
              <p className="muted">
                {disc
                  ? "Lookup MusicBrainz by DiscID to get track titles, artist and cover art."
                  : "Insert a disc to enable metadata lookup."}
              </p>
            )}
          </section>

          <section className="card">
            <div className="card-head">
              <h3>Rip settings</h3>
            </div>
            <div className="row">
              <label className="grow">
                Destination folder
                <div className="inline">
                  <input
                    value={options.destination}
                    onChange={(e) =>
                      setOptions((o) => ({ ...o, destination: e.target.value }))
                    }
                    placeholder="Choose output folder"
                    disabled={ripping}
                  />
                  <button
                    className="secondary"
                    onClick={chooseDestination}
                    disabled={ripping}
                  >
                    Browse…
                  </button>
                </div>
              </label>
            </div>
            <div className="row">
              <div className="field">
                <span>Formats</span>
                <div className="inline">
                  {(["flac", "mp3"] as AudioFormat[]).map((f) => (
                    <label key={f} className="checkbox">
                      <input
                        type="checkbox"
                        checked={options.formats.includes(f)}
                        onChange={() => toggleFormat(f)}
                        disabled={ripping}
                      />
                      {f.toUpperCase()}
                    </label>
                  ))}
                </div>
              </div>
              <label>
                Offset correction (samples)
                <input
                  type="number"
                  value={options.offsetSamples}
                  onChange={(e) =>
                    setOptions((o) => ({
                      ...o,
                      offsetSamples: Number(e.target.value) || 0,
                    }))
                  }
                  disabled={ripping}
                />
              </label>
              <label>
                FLAC compression (0–8)
                <input
                  type="number"
                  min={0}
                  max={8}
                  value={options.flacCompression}
                  onChange={(e) =>
                    setOptions((o) => ({
                      ...o,
                      flacCompression: Number(e.target.value) || 0,
                    }))
                  }
                  disabled={ripping}
                />
              </label>
              <label>
                MP3 VBR quality (0 best–9)
                <input
                  type="number"
                  min={0}
                  max={9}
                  value={options.mp3VbrQuality}
                  onChange={(e) =>
                    setOptions((o) => ({
                      ...o,
                      mp3VbrQuality: Number(e.target.value) || 0,
                    }))
                  }
                  disabled={ripping}
                />
              </label>
            </div>
            <div className="row">
              <label className="checkbox">
                <input
                  type="checkbox"
                  checked={options.secure}
                  onChange={(e) =>
                    setOptions((o) => ({ ...o, secure: e.target.checked }))
                  }
                  disabled={ripping}
                />
                Secure read (read twice + retry)
              </label>
              <label className="checkbox">
                <input
                  type="checkbox"
                  checked={options.verify}
                  onChange={(e) =>
                    setOptions((o) => ({ ...o, verify: e.target.checked }))
                  }
                  disabled={ripping}
                />
                Verify with AccurateRip &amp; CTDB
              </label>
              <label className="checkbox">
                <input
                  type="checkbox"
                  checked={options.writeCue}
                  onChange={(e) =>
                    setOptions((o) => ({ ...o, writeCue: e.target.checked }))
                  }
                  disabled={ripping}
                />
                Write .cue
              </label>
              <label className="checkbox">
                <input
                  type="checkbox"
                  checked={options.writeLog}
                  onChange={(e) =>
                    setOptions((o) => ({ ...o, writeLog: e.target.checked }))
                  }
                  disabled={ripping}
                />
                Write rip log
              </label>
            </div>
            <label className="grow">
              Naming template
              <input
                value={options.namingTemplate}
                onChange={(e) =>
                  setOptions((o) => ({ ...o, namingTemplate: e.target.value }))
                }
                disabled={ripping}
              />
              <span className="small muted">
                Placeholders:{" "}
                {
                  "{artist} {albumartist} {album} {year} {title} {track:02} {disc:02}"
                }
              </span>
            </label>
            <details>
              <summary>Look up drive offset in AccurateRip database</summary>
              <div className="row">
                <label>
                  Vendor
                  <input
                    value={vendor}
                    onChange={(e) => setVendor(e.target.value)}
                    placeholder="HL-DT-ST"
                  />
                </label>
                <label>
                  Model
                  <input
                    value={model}
                    onChange={(e) => setModel(e.target.value)}
                    placeholder="DVD+-RW GH50N"
                  />
                </label>
                <button
                  className="secondary"
                  onClick={lookupOffset}
                  disabled={ripping || !vendor || !model}
                >
                  Look up offset
                </button>
              </div>
            </details>
          </section>

          <section className="card">
            <div className="card-head">
              <h3>Rip</h3>
              <button
                className="primary"
                onClick={startRip}
                disabled={!disc || ripping || !options.destination}
              >
                {ripping ? "Ripping…" : "Start rip"}
              </button>
            </div>
            {progress && (
              <div className="progress-wrap">
                <div className="progress-text">
                  <span>{progress.stage}</span>
                  <span>{progress.message}</span>
                  <span>{(progress.percent * 100).toFixed(1)}%</span>
                </div>
                <div className="progress-bar">
                  <div
                    style={{
                      width: `${Math.min(100, Math.max(0, progress.percent * 100))}%`,
                    }}
                  />
                </div>
              </div>
            )}
            {result && (
              <div className="result">
                <div className="verdicts">
                  <span
                    className={`badge ${result.verification?.accuraterip?.includes("Confirmed") ? "ok" : "muted"}`}
                  >
                    {result.verification?.accuraterip ??
                      "AccurateRip: unavailable"}
                  </span>
                  <span
                    className={`badge ${result.verification?.ctdb?.includes("Verified") ? "ok" : "muted"}`}
                  >
                    {result.verification?.ctdb ?? "CTDB: unavailable"}
                  </span>
                </div>
                <p className="small">
                  Output: <span className="mono">{result.albumDir}</span>
                </p>
                <details open>
                  <summary>Files ({result.files.length})</summary>
                  <ul className="file-list">
                    {result.files.map((f) => (
                      <li key={f} className="mono small">
                        {f}
                      </li>
                    ))}
                  </ul>
                </details>
                <details>
                  <summary>Rip log</summary>
                  <pre className="log">{result.log}</pre>
                </details>
              </div>
            )}
          </section>
        </div>
      )}

      {activeModule === "snes" && (
        <div className="module-panel">
          <div className="panel-title">
            <span className="panel-index">02</span>
            <h2>SNES SOUND MODULE</h2>
            <div className="panel-rule" />
          </div>
          <section className="card">
            <div className="card-head">
              <h3>RSN / SPC source</h3>
              <button
                className="secondary"
                onClick={chooseRsnFile}
                disabled={rsnBusy}
              >
                {rsnBusy ? "Working…" : "Load .rsn / .spc"}
              </button>
            </div>
            <p className="muted small">
              Load an <span className="mono">.rsn</span> archive (a set of SNES{" "}
              <span className="mono">.spc</span> tracks) or a single{" "}
              <span className="mono">.spc</span>. Select tracks and render them
              to MP3 or FLAC. Requires <span className="mono">ffmpeg</span> for
              encoding and <span className="mono">bsdtar</span>/
              <span className="mono">7-Zip</span> to unpack RSN archives.
            </p>
            <div className="row">
              <label className="grow">
                Source file
                <input
                  value={rsnPath}
                  readOnly
                  placeholder="No .rsn / .spc file selected"
                />
              </label>
              <label className="grow">
                Output folder
                <div className="inline">
                  <input
                    value={rsnDest}
                    onChange={(e) => setRsnDest(e.target.value)}
                    placeholder="Choose output folder"
                    disabled={rsnBusy}
                  />
                  <button
                    className="secondary"
                    onClick={chooseRsnDest}
                    disabled={rsnBusy}
                  >
                    Browse…
                  </button>
                </div>
              </label>
            </div>
            <div className="row">
              <label>
                Output format
                <select
                  value={rsnFormat}
                  onChange={(e) => setRsnFormat(e.target.value as AudioFormat)}
                  disabled={rsnBusy}
                >
                  <option value="mp3">MP3</option>
                  <option value="flac">FLAC</option>
                </select>
              </label>
              {rsnFormat === "mp3" && (
                <label>
                  MP3 bitrate (kbps)
                  <select
                    value={rsnBitrate}
                    onChange={(e) => setRsnBitrate(Number(e.target.value))}
                    disabled={rsnBusy}
                  >
                    {[128, 160, 192, 224, 256, 320].map((b) => (
                      <option key={b} value={b}>
                        {b}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <label>
                Default duration (s)
                <input
                  type="number"
                  min={10}
                  max={900}
                  value={rsnDefaultDuration}
                  onChange={(e) =>
                    setRsnDefaultDuration(Number(e.target.value) || 180)
                  }
                  disabled={rsnBusy}
                />
                <span className="small muted">
                  Used when a track has no length tag
                </span>
              </label>
            </div>

            {rsnProbe && (
              <div className="rsn-tracks">
                <div className="small muted" style={{ marginBottom: 6 }}>
                  {rsnProbe.formatName} · {rsnProbe.tracks.length} track
                  {rsnProbe.tracks.length === 1 ? "" : "s"}
                </div>
                {rsnProbe.note && (
                  <div className="small muted" style={{ marginBottom: 8 }}>
                    {rsnProbe.note}
                  </div>
                )}
                {rsnProbe.tracks.length > 0 ? (
                  <div
                    className="rsn-track-list"
                    role="listbox"
                    aria-label="SPC tracks"
                    aria-multiselectable="true"
                  >
                    {rsnProbe.tracks.map((t) => {
                      const selected = rsnSelected.includes(t.index);
                      const label = t.title || t.name;
                      const meta = [
                        t.durationSeconds != null
                          ? fmtDuration(t.durationSeconds)
                          : null,
                        t.game,
                        t.artist,
                      ]
                        .filter(Boolean)
                        .join(" · ");
                      return (
                        <label
                          key={t.index}
                          className={`rsn-track ${selected ? "selected" : ""}`}
                        >
                          <input
                            type="checkbox"
                            checked={selected}
                            onChange={() => toggleRsnTrack(t.index)}
                            disabled={rsnBusy}
                          />
                          <span className="rsn-track-label">
                            <strong>
                              {t.index + 1}. {label}
                            </strong>
                            <span className="small muted">
                              {meta || "SPC track"}
                            </span>
                          </span>
                        </label>
                      );
                    })}
                  </div>
                ) : (
                  <div className="muted small">
                    No .spc tracks were found in this file.
                  </div>
                )}
              </div>
            )}

            <div className="row" style={{ alignItems: "center" }}>
              <button
                className="primary"
                onClick={extractRsn}
                disabled={rsnBusy || !rsnPath || rsnSelected.length === 0}
              >
                {rsnBusy
                  ? "Rendering…"
                  : `Render ${rsnSelected.length || ""} track${rsnSelected.length === 1 ? "" : "s"} to ${rsnFormat.toUpperCase()}`}
              </button>
              {rsnStatus && <span className="small muted">{rsnStatus}</span>}
            </div>
            {rsnError && <div className="error">{rsnError}</div>}
            {rsnResult && (
              <div className="result">
                <p className="small">Rendered files:</p>
                <ul className="file-list">
                  {rsnResult.files.map((f) => (
                    <li key={f.outputPath} className="mono small">
                      {f.outputPath}
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </section>
        </div>
      )}

      {activeModule === "mod" && (
        <div className="module-panel">
          <div className="panel-title">
            <span className="panel-index">03</span>
            <h2>MODULE PLAYER</h2>
            <div className="panel-rule" />
          </div>
          <section className="card">
            <div className="card-head">
              <h3>Tracker module</h3>
              <button
                className="secondary"
                onClick={chooseXmpFile}
                disabled={xmpBusy}
              >
                {xmpBusy ? "Working…" : "Load module"}
              </button>
            </div>
            <p className="muted small">
              Render tracker modules (MOD, S3M, XM, IT, and many more) to audio.
              Uses the local <span className="mono">xmp</span> player for
              rendering and <span className="mono">ffmpeg</span> for MP3/FLAC
              encoding.
            </p>
            <div className="row">
              <label className="grow">
                Source file
                <input
                  value={xmpPath}
                  readOnly
                  placeholder="No module file selected"
                />
              </label>
              <label className="grow">
                Output folder
                <div className="inline">
                  <input
                    value={xmpDest}
                    onChange={(e) => setXmpDest(e.target.value)}
                    placeholder="Choose output folder"
                    disabled={xmpBusy}
                  />
                  <button
                    className="secondary"
                    onClick={chooseXmpDest}
                    disabled={xmpBusy}
                  >
                    Browse…
                  </button>
                </div>
              </label>
            </div>
            <div className="row">
              <label>
                Output format
                <select
                  value={xmpFormat}
                  onChange={(e) =>
                    setXmpFormat(e.target.value as "mp3" | "flac" | "wav")
                  }
                  disabled={xmpBusy}
                >
                  <option value="mp3">MP3</option>
                  <option value="flac">FLAC</option>
                  <option value="wav">WAV</option>
                </select>
              </label>
              {xmpFormat === "mp3" && (
                <label>
                  MP3 bitrate (kbps)
                  <select
                    value={xmpBitrate}
                    onChange={(e) => setXmpBitrate(Number(e.target.value))}
                    disabled={xmpBusy}
                  >
                    {[128, 160, 192, 224, 256, 320].map((b) => (
                      <option key={b} value={b}>
                        {b}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <label>
                Max render length (s)
                <input
                  type="number"
                  min={5}
                  max={3600}
                  value={xmpMaxDuration}
                  onChange={(e) =>
                    setXmpMaxDuration(Number(e.target.value) || 600)
                  }
                  disabled={xmpBusy}
                />
                <span className="small muted">
                  Safety cap for looping modules
                </span>
              </label>
            </div>

            {xmpProbe && (
              <div className="module-info">
                <div className="module-info-grid">
                  <span className="muted small">Title</span>
                  <span className="small">{xmpProbe.title || "—"}</span>
                  <span className="muted small">Format</span>
                  <span className="small">{xmpProbe.formatName}</span>
                  <span className="muted small">Duration</span>
                  <span className="small">
                    {fmtDuration(xmpProbe.durationSeconds)}
                  </span>
                  <span className="muted small">Channels</span>
                  <span className="small">{xmpProbe.channels ?? "—"}</span>
                  <span className="muted small">Instruments</span>
                  <span className="small">{xmpProbe.instruments ?? "—"}</span>
                  <span className="muted small">Patterns</span>
                  <span className="small">{xmpProbe.patterns ?? "—"}</span>
                </div>
                {xmpProbe.note && (
                  <div className="small muted" style={{ marginTop: 8 }}>
                    {xmpProbe.note}
                  </div>
                )}
              </div>
            )}

            <div className="row" style={{ alignItems: "center" }}>
              <button
                className="primary"
                onClick={extractXmp}
                disabled={xmpBusy || !xmpPath}
              >
                {xmpBusy
                  ? "Rendering…"
                  : `Render to ${xmpFormat.toUpperCase()}`}
              </button>
              {xmpStatus && <span className="small muted">{xmpStatus}</span>}
            </div>
            {xmpError && <div className="error">{xmpError}</div>}
            {xmpResult && (
              <div className="result">
                <p className="small">Rendered file:</p>
                <ul className="file-list">
                  <li className="mono small">{xmpResult.outputPath}</li>
                </ul>
              </div>
            )}
          </section>
        </div>
      )}

      {activeModule === "midi" && (
        <div className="module-panel">
          <div className="panel-title">
            <span className="panel-index">04</span>
            <h2>MIDI SYNTHESIZER</h2>
            <div className="panel-rule" />
          </div>
          <section className="card">
            <div className="card-head">
              <h3>Standard MIDI file</h3>
              <button
                className="secondary"
                onClick={chooseMidiFile}
                disabled={midiBusy}
              >
                {midiBusy ? "Working…" : "Load .mid / .midi"}
              </button>
            </div>
            <p className="muted small">
              Render MIDI files with <span className="mono">fluidsynth</span> and
              a SoundFont (<span className="mono">.sf2</span> /{" "}
              <span className="mono">.sf3</span>), then encode to MP3 or FLAC.
              A SoundFont is auto-detected from FluidSynth&apos;s standard
              folders or can be selected below.
            </p>
            <div className="row">
              <label className="grow">
                Source file
                <input
                  value={midiPath}
                  readOnly
                  placeholder="No MIDI file selected"
                />
              </label>
              <label className="grow">
                Output folder
                <div className="inline">
                  <input
                    value={midiDest}
                    onChange={(e) => setMidiDest(e.target.value)}
                    placeholder="Choose output folder"
                    disabled={midiBusy}
                  />
                  <button
                    className="secondary"
                    onClick={chooseMidiDest}
                    disabled={midiBusy}
                  >
                    Browse…
                  </button>
                </div>
              </label>
            </div>
            <div className="row">
              <label className="grow">
                SoundFont (optional — auto-detected)
                <div className="inline">
                  <input
                    value={midiSoundfont}
                    onChange={(e) => setMidiSoundfont(e.target.value)}
                    placeholder={
                      midiDefaultSoundfont
                        ? `Auto: ${midiDefaultSoundfont.split(/[\\/]/).pop()}`
                        : "Select .sf2 / .sf3 / .dls"
                    }
                    disabled={midiBusy}
                  />
                  <button
                    className="secondary"
                    onClick={chooseMidiSoundfont}
                    disabled={midiBusy}
                  >
                    Browse…
                  </button>
                </div>
              </label>
            </div>
            <div className="row">
              <label>
                Output format
                <select
                  value={midiFormat}
                  onChange={(e) => setMidiFormat(e.target.value as AudioFormat)}
                  disabled={midiBusy}
                >
                  <option value="mp3">MP3</option>
                  <option value="flac">FLAC</option>
                </select>
              </label>
              {midiFormat === "mp3" && (
                <label>
                  MP3 quality (0 best–9)
                  <input
                    type="number"
                    min={0}
                    max={9}
                    value={midiVbrQuality}
                    onChange={(e) =>
                      setMidiVbrQuality(Number(e.target.value) || 0)
                    }
                    disabled={midiBusy}
                  />
                </label>
              )}
              <label>
                Master gain
                <input
                  type="number"
                  min={0.05}
                  max={4}
                  step={0.1}
                  value={midiGain}
                  onChange={(e) => setMidiGain(Number(e.target.value) || 0.7)}
                  disabled={midiBusy}
                />
              </label>
              <label>
                Max render length (s)
                <input
                  type="number"
                  min={5}
                  max={3600}
                  value={midiMaxDuration}
                  onChange={(e) =>
                    setMidiMaxDuration(Number(e.target.value) || 600)
                  }
                  disabled={midiBusy}
                />
                <span className="small muted">Safety cap</span>
              </label>
            </div>

            {midiProbe && (
              <div className="module-info">
                <div className="module-info-grid">
                  <span className="muted small">Title</span>
                  <span className="small">{midiProbe.title || "—"}</span>
                  <span className="muted small">Format</span>
                  <span className="small">{midiProbe.formatName}</span>
                  <span className="muted small">Duration</span>
                  <span className="small">
                    {fmtDuration(midiProbe.durationSeconds)}
                  </span>
                  <span className="muted small">Tracks</span>
                  <span className="small">{midiProbe.tracks}</span>
                  <span className="muted small">Tempo</span>
                  <span className="small">
                    {midiProbe.tempoBpm ? `${midiProbe.tempoBpm} BPM` : "—"}
                  </span>
                </div>
                {midiProbe.note && (
                  <div className="small muted" style={{ marginTop: 8 }}>
                    {midiProbe.note}
                  </div>
                )}
              </div>
            )}
            {!midiProbe && midiDefaultSoundfont && (
              <p className="muted small">
                Detected SoundFont:{" "}
                <span className="mono">{midiDefaultSoundfont}</span>
              </p>
            )}

            <div className="row" style={{ alignItems: "center" }}>
              <button
                className="primary"
                onClick={extractMidi}
                disabled={midiBusy || !midiPath}
              >
                {midiBusy
                  ? "Rendering…"
                  : `Render to ${midiFormat.toUpperCase()}`}
              </button>
              {midiStatus && <span className="small muted">{midiStatus}</span>}
            </div>
            {midiError && <div className="error">{midiError}</div>}
            {midiResult && (
              <div className="result">
                <p className="small">Rendered file:</p>
                <ul className="file-list">
                  <li className="mono small">{midiResult.outputPath}</li>
                </ul>
                <p className="small muted">
                  SoundFont: <span className="mono">{midiResult.soundfont}</span>
                </p>
              </div>
            )}
          </section>
        </div>
      )}

      <footer className="rack-footer">
        <span>CD-DA · AccurateRip/CTDB</span>
        <span>SNES · SPC/RSN (game-music-emu)</span>
        <span>MODULE · xmp + ffmpeg</span>
        <span>MIDI · fluidsynth + SF2</span>
      </footer>
    </div>
  );
}
