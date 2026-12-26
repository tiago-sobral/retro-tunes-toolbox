export interface DriveInfo {
  path: string;
  hasAudioCd: boolean;
}

export interface TrackInfo {
  number: number;
  startLba: number;
  sectors: number;
  isAudio: boolean;
}

export interface DiscInfo {
  drivePath: string;
  trackCount: number;
  cdtoc: string;
  musicbrainzId: string;
  accurateripId: string;
  ctdbId: string;
  musicbrainzToc: string;
  durationSeconds: number;
  tracks: TrackInfo[];
}

export interface ReleaseTrack {
  number: number;
  position: string;
  title: string;
  artist?: string | null;
  isrc?: string | null;
  lengthMs?: number | null;
}

export interface ReleaseInfo {
  id: string;
  title: string;
  artist: string;
  date?: string | null;
  country?: string | null;
  label?: string | null;
  catalogueNumber?: string | null;
  barcode?: string | null;
  releaseGroupId?: string | null;
  coverUrl?: string | null;
  tracks: ReleaseTrack[];
  format?: string | null;
  score: number;
}

export type AudioFormat = "flac" | "mp3";

export interface RipOptions {
  destination: string;
  formats: AudioFormat[];
  drivePath?: string | null;
  offsetSamples: number;
  secure: boolean;
  verify: boolean;
  flacCompression: number;
  mp3VbrQuality: number;
  namingTemplate: string;
  writeCue: boolean;
  writeLog: boolean;
}

export interface RipProgress {
  stage: "reading" | "verifying" | "metadata" | "encoding" | "tagging" | "done";
  percent: number;
  message: string;
}

export interface TrackChecksums {
  number: number;
  accurateripV1: number;
  accurateripV2: number;
  ctdbCrc32: number;
}

export interface VerificationReport {
  accuraterip?: string | null;
  ctdb?: string | null;
  trackChecksums: TrackChecksums[];
}

export interface RipResult {
  albumDir: string;
  files: string[];
  verification?: VerificationReport | null;
  release?: ReleaseInfo | null;
  log: string;
}

export interface RsnTrack {
  index: number;
  name: string;
  durationSeconds?: number | null;
  title?: string | null;
  game?: string | null;
  artist?: string | null;
}

export interface RsnProbeResult {
  path: string;
  formatName: string;
  tracks: RsnTrack[];
  note?: string | null;
}

export interface RsnExtractRequest {
  sourcePath: string;
  trackIndices: number[];
  destinationDir: string;
  format: AudioFormat;
  bitrateKbps: number;
  defaultDurationSeconds: number;
}

export interface RsnExtractedFile {
  trackIndex: number;
  outputPath: string;
}

export interface RsnExtractResult {
  files: RsnExtractedFile[];
}

export interface XmpProbeResult {
  path: string;
  formatName: string;
  title?: string | null;
  durationSeconds?: number | null;
  channels?: number | null;
  instruments?: number | null;
  patterns?: number | null;
  note?: string | null;
}

export interface XmpExtractRequest {
  sourcePath: string;
  destinationDir: string;
  format: "mp3" | "flac" | "wav";
  bitrateKbps: number;
  maxDurationSeconds: number;
}

export interface XmpExtractResult {
  outputPath: string;
  formatName: string;
  title?: string | null;
}

export interface MidiProbeResult {
  path: string;
  formatName: string;
  title?: string | null;
  durationSeconds?: number | null;
  tracks: number;
  tempoBpm?: number | null;
  soundfont?: string | null;
  note?: string | null;
}

export interface MidiExtractRequest {
  sourcePath: string;
  destinationDir: string;
  format: AudioFormat;
  soundfontPath?: string | null;
  gain: number;
  mp3VbrQuality: number;
  maxDurationSeconds: number;
}

export interface MidiExtractResult {
  outputPath: string;
  formatName: string;
  title?: string | null;
  soundfont: string;
}
