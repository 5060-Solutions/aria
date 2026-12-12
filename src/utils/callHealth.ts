/**
 * What the in-call stats panel shows, from one `get_call_health` reading: the
 * warnings, which rows warn, the formatted numbers and the plain-text
 * snapshot "Copy stats" puts on the clipboard. Pure, so it is unit-tested; the
 * components only map these values to localized labels. The same rules as the
 * phones' stats sheet (aria-android CallStatsModel, aria-ios CallStatsView).
 */

export type CallQuality = "good" | "fair" | "poor" | "unknown";

/** `get_call_health`: mirrors the backend's `CallHealth`. */
export interface CallHealth {
  callId: string;
  codec: string;
  clockRate: number;
  encrypted: boolean;
  onHold: boolean;
  packetsSent: number;
  packetsReceived: number;
  bytesSent: number;
  bytesReceived: number;
  /** Over the last few seconds; null until reads span a second. */
  sentPerSecond: number | null;
  receivedPerSecond: number | null;
  /** Incoming loss over the whole call; a restarted stream is not loss. */
  packetsExpected: number;
  packetsLost: number;
  lossPercent: number;
  /** Incoming loss over the last ten seconds or so. */
  recentLossPercent: number;
  jitterMs: number;
  /** Null until the first packet arrives. */
  msSinceLastPacket: number | null;
  /** From the far end's RTCP reports, when it sends them. */
  rttMs: number | null;
  /** The far end's loss of our packets since its previous report. */
  remoteLossPercent: number | null;
  remoteJitterMs: number | null;
  remoteAddress: string;
  localPort: number;
  mos: number | null;
  quality: CallQuality;
  /** 20 ms frames of microphone audio the device skipped. */
  micGaps: number;
  /** 20 ms send slots the send thread woke late for. */
  lateSends: number;
  /** This app's CPU use, in percent of one core; null until measured. */
  cpuPercent: number | null;
  /** At least one late send a second over the last few seconds. */
  heavyLoad: boolean;
  durationSecs: number | null;
}

export const HIGH_LOSS_PERCENT = 2;
export const HIGH_JITTER_MS = 30;
export const NO_AUDIO_MS = 3_000;
export const SLOW_SEND_PER_SECOND = 45;
/** Mic gaps (20 ms each) within the window that count as dropping out: 100 ms. */
export const MIC_GAPS_RECENT = 5;

/**
 * A plain-language warning shown above the stats. The id is stable: support
 * reads it in the copied stats, and it is the i18n key under `callStats.hint`.
 */
export type StatsHint =
  | "noAudio"
  | "highLoss"
  | "unsteady"
  | "poorQuality"
  | "slowSend"
  | "micGaps"
  | "audioPaused"
  | "notEncrypted"
  | "heavyLoad";

/** The ids the phones use in their copied stats, so support sees one set. */
const HINT_IDS: Record<StatsHint, string> = {
  noAudio: "no_audio",
  highLoss: "high_loss",
  unsteady: "unsteady",
  poorQuality: "poor_quality",
  slowSend: "slow_send",
  micGaps: "mic_gaps",
  audioPaused: "audio_paused",
  notEncrypted: "not_encrypted",
  heavyLoad: "heavy_load",
};

/** Hints that are information, not a fault: they do not mark the indicator. */
const INFORMATIONAL: ReadonlySet<StatsHint> = new Set(["audioPaused"]);

/**
 * The warnings that apply, most serious first. `recentMicGaps` is how many
 * mic gaps the last few seconds added (`MicGapWindow`), null until there is a
 * window to judge; `busy` is the held heavy-load flag (`HeavyLoadHold`).
 */
export function hints(
  h: CallHealth,
  recentMicGaps: number | null = null,
  busy: boolean = h.heavyLoad,
): StatsHint[] {
  const out: StatsHint[] = [];
  const live = !h.onHold;
  // Poor without a MOS is the backend's "no audio ever arrived, 3 s into the call".
  const nothingYet = h.quality === "poor" && h.mos == null;
  if (live && nothingYet) out.push("noAudio");
  if (live && h.recentLossPercent >= HIGH_LOSS_PERCENT) out.push("highLoss");
  if (live && h.jitterMs >= HIGH_JITTER_MS) out.push("unsteady");
  const explained = out.length > 0;
  // A Poor rating never shows without a hint that says why.
  if (live && h.quality === "poor" && !explained) out.push("poorQuality");
  if (live && h.sentPerSecond != null && h.sentPerSecond < SLOW_SEND_PER_SECOND) out.push("slowSend");
  if (live && recentMicGaps != null && recentMicGaps >= MIC_GAPS_RECENT) out.push("micGaps");
  if (live && !nothingYet && h.msSinceLastPacket != null && h.msSinceLastPacket >= NO_AUDIO_MS) {
    out.push("audioPaused");
  }
  if (!h.encrypted) out.push("notEncrypted");
  // The computer itself: after the network and the call's own faults.
  if (live && busy) out.push("heavyLoad");
  return out;
}

/** Whether any hint is a fault worth marking the indicator for. */
export function hasWarning(list: StatsHint[]): boolean {
  return list.some((hint) => !INFORMATIONAL.has(hint) && hint !== "notEncrypted");
}

export type StatsRow =
  | "quality"
  | "codec"
  | "encrypted"
  | "lossIn"
  | "lossOut"
  | "jitter"
  | "packetRate"
  | "lastPacket"
  | "micGaps"
  | "deviceLoad"
  | "roundTrip"
  | "mediaServer"
  | "duration";

/** Whether a row's figure crossed its warning threshold, for an amber value. */
export function warns(row: StatsRow, h: CallHealth, list: StatsHint[]): boolean {
  switch (row) {
    case "quality":
      return h.quality === "poor";
    case "lastPacket":
      return list.includes("noAudio");
    case "encrypted":
      return list.includes("notEncrypted");
    case "lossIn":
      return list.includes("highLoss");
    case "lossOut":
      return !h.onHold && (h.remoteLossPercent ?? 0) >= HIGH_LOSS_PERCENT;
    case "jitter":
      return list.includes("unsteady");
    case "packetRate":
      return list.includes("slowSend") || list.includes("noAudio");
    case "micGaps":
      return list.includes("micGaps");
    case "deviceLoad":
      return list.includes("heavyLoad");
    default:
      return false;
  }
}

/** One decimal in the reader's locale: "0.4", "3,2". */
export function oneDecimal(value: number, locale?: string): string {
  return value.toLocaleString(locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
}

/** A whole number with the locale's grouping: "6,120". */
export function whole(value: number, locale?: string): string {
  return Math.round(value).toLocaleString(locale, { maximumFractionDigits: 0 });
}

/** "8" or "48" kHz, a decimal only when needed ("44.1"). */
export function kilohertz(clockRate: number, locale?: string): string {
  const khz = clockRate / 1000;
  return Number.isInteger(khz) ? String(khz) : oneDecimal(khz, locale);
}

/**
 * How long ago the last packet arrived, split so the panel can pick its
 * unit: milliseconds under a second, else seconds with one decimal. Null
 * while nothing has arrived.
 */
export function sinceLastPacket(
  ms: number | null,
  locale?: string,
): { value: string; seconds: boolean } | null {
  if (ms == null) return null;
  if (ms < 1_000) return { value: String(ms), seconds: false };
  return { value: oneDecimal(ms / 1_000, locale), seconds: true };
}

/** The call timer's "mm:ss", or "h:mm:ss" past an hour. */
export function duration(seconds: number | null): string {
  const s = Math.max(0, Math.floor(seconds ?? 0));
  const two = (n: number) => String(n).padStart(2, "0");
  if (s >= 3_600) return `${Math.floor(s / 3_600)}:${two(Math.floor((s % 3_600) / 60))}:${two(s % 60)}`;
  return `${two(Math.floor(s / 60))}:${two(s % 60)}`;
}

/**
 * Keeps the backend's `heavyLoad` up for `HOLD_ON_MS` after the last read
 * that reported it. The flag comes from a rate over a few seconds and can
 * cross its threshold back and forth between reads; held, the busy hint and
 * the load row do not flicker.
 */
export class HeavyLoadHold {
  static readonly HOLD_ON_MS = 5_000;
  private lastBusyAt: number | null = null;

  /** Records one read's flag at `nowMs` (a monotonic clock); returns whether the computer counts as busy. */
  add(nowMs: number, heavyLoad: boolean): boolean {
    if (heavyLoad) this.lastBusyAt = nowMs;
    if (this.lastBusyAt == null) return false;
    return nowMs - this.lastBusyAt < HeavyLoadHold.HOLD_ON_MS;
  }
}

/**
 * How many mic gaps the last `WINDOW_MS` added, from successive reads. The
 * backend only counts gaps since the call started, so a gap long ago would
 * otherwise warn for the rest of the call.
 */
export class MicGapWindow {
  static readonly WINDOW_MS = 5_000;
  static readonly MIN_SPAN_MS = 2_000;
  private samples: Array<[number, number]> = [];

  /**
   * Records `micGaps` read at `nowMs` and returns the gaps added since the
   * oldest read in the window, or null until reads span `MIN_SPAN_MS`. A
   * counter that went backward (the media restarted) restarts the window.
   */
  add(nowMs: number, micGaps: number): number | null {
    const last = this.samples[this.samples.length - 1];
    if (last && micGaps < last[1]) this.samples = [];
    this.samples.push([nowMs, micGaps]);
    while (nowMs - this.samples[0][0] > MicGapWindow.WINDOW_MS) this.samples.shift();
    const [oldestAt, oldest] = this.samples[0];
    return nowMs - oldestAt < MicGapWindow.MIN_SPAN_MS ? null : micGaps - oldest;
  }
}

/**
 * The plain-text snapshot "Copy stats" puts on the clipboard for support:
 * every figure with its raw numbers, the warnings, when it was taken and the
 * app version. English, like the diagnostics report, so support reads it as is.
 */
export function snapshotText(
  h: CallHealth,
  opts: {
    recentMicGaps: number | null;
    busy: boolean;
    takenAt: string;
    appVersion: string;
    os: string;
  },
): string {
  const f1 = (v: number) => v.toFixed(1);
  const f2 = (v: number) => v.toFixed(2);
  const qualityName = h.quality.charAt(0).toUpperCase() + h.quality.slice(1);
  const list = hints(h, opts.recentMicGaps, opts.busy);
  const lines = [
    "Aria call stats",
    `Taken: ${opts.takenAt}`,
    `App: Aria ${opts.appVersion} (${opts.os})`,
    `Call ID: ${h.callId}`,
    `Quality: ${qualityName}${h.mos != null ? `; MOS ${f2(h.mos)} (estimated)` : ""}`,
    `Codec: ${h.codec} @ ${h.clockRate} Hz`,
    `Encrypted: ${h.encrypted ? "yes (SRTP)" : "no"}`,
    `On hold: ${h.onHold ? "yes" : "no"}`,
    `Packet loss in: recent ${f2(h.recentLossPercent)}%, whole call ${f2(h.lossPercent)}% ` +
      `(${h.packetsLost} lost of ${h.packetsExpected} expected)`,
    `Packet loss out: ${
      h.remoteLossPercent != null
        ? `${f2(h.remoteLossPercent)}% (reported by the far end; its jitter ${f1(h.remoteJitterMs ?? 0)} ms)`
        : "not measured (no RTCP report from the far end)"
    }`,
    `Jitter: ${f1(h.jitterMs)} ms`,
    `Packets sent: ${h.packetsSent} (${h.bytesSent} bytes)`,
    `Packets received: ${h.packetsReceived} (${h.bytesReceived} bytes)`,
    `Packets per second: sent ${h.sentPerSecond != null ? f1(h.sentPerSecond) : "measuring"}, ` +
      `received ${h.receivedPerSecond != null ? f1(h.receivedPerSecond) : "measuring"}`,
    `Mic gaps: ${h.micGaps} skipped frames of ${h.packetsSent} sent; ` +
      `last ${MicGapWindow.WINDOW_MS / 1_000} s: ${opts.recentMicGaps ?? "measuring"}`,
    `Last packet: ${h.msSinceLastPacket != null ? `${h.msSinceLastPacket} ms ago` : "none yet"}`,
    `Computer load: ${opts.busy ? "busy" : "normal"}; late sends ${h.lateSends}; ` +
      `app CPU ${h.cpuPercent != null ? `${f1(h.cpuPercent)}% of one core (web view not included)` : "not measured"}`,
    `Round trip: ${h.rttMs != null ? `${f1(h.rttMs)} ms` : "not measured (no RTCP report from the far end)"}`,
    `Media server: ${h.remoteAddress} (local port ${h.localPort})`,
    `Call duration: ${duration(h.durationSecs)}`,
    `Warnings: ${list.length === 0 ? "none" : list.map((x) => HINT_IDS[x]).join(", ")}`,
  ];
  return lines.join("\n");
}
