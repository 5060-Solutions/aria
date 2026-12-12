/** Types shared by the Diagnostics window; they mirror the backend's JSON. */

import type { CallHealth } from "../../utils/callHealth";

export interface DiagnosticLog {
  timestamp: number;
  accountId: string;
  /** "app" is something Aria did (e.g. an MCP call-control action), not SIP. */
  direction: "sent" | "received" | "app";
  remoteAddr: string;
  summary: string;
  raw: string;
  callId?: string;
}

/** A key that follows a message rather than its position in the list. */
export function logKey(log: DiagnosticLog): string {
  return `${log.timestamp}-${log.accountId}-${log.direction}-${log.remoteAddr}-${log.raw.length}`;
}

export interface RtpStats {
  packetsSent: number;
  packetsReceived: number;
  bytesSent: number;
  bytesReceived: number;
  packetsLost: number;
  jitterMs: number;
  codecName: string;
  /** Every datagram the RTP socket read, before SRTP. */
  rxDatagrams: number;
  /** Dropped: did not authenticate with the far end's key. */
  srtpAuthFailures: number;
  srtpReplays: number;
  /** Packets on a payload type other than the call's audio. */
  otherPayloadType: number;
  lastOtherPayloadType: number | null;
  /** Audio packets decoded, and how many were digital silence. */
  decodedFrames: number;
  silentFrames: number;
  decodeFailures: number;
  /** Where the last datagram came from. */
  lastRxSource: string | null;
}

export interface CallStatusInfo {
  id: string;
  accountId: string;
  remoteUri: string;
  state: string;
  direction: string;
  durationSecs: number | null;
  codec: string | null;
  rtpStats: RtpStats | null;
  /** Loss, jitter, MOS, computer load: what the call screen's stats panel shows. */
  health: CallHealth | null;
}

export interface AccountStatus {
  accountId: string;
  username: string;
  domain: string;
  registrationState: string;
  registrationError: string | null;
  serverAddress: string | null;
  transportType: string | null;
  localAddress: string | null;
  publicAddress: string | null;
  uptimeSecs: number | null;
  activeCalls: CallStatusInfo[];
}

export interface SystemStatus {
  accounts: AccountStatus[];
  /** A call's round trip from the far end's RTCP reports; null when none has one. */
  latencyMs: number | null;
  totalActiveCalls: number;
}

/** `get_app_info`: what this build is. */
export interface AppInfo {
  version: string;
  os: string;
  arch: string;
  profile: string;
  transcription: boolean;
}
