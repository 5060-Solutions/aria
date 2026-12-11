import type { RtpStats } from "../components/diagnostics/types";

/**
 * Why a call plays none of the far end's audio, read from its RTP counters:
 * nothing reaches this device, it arrives but does not decrypt, it is on a
 * payload type this side does not play, it does not decode, or it decodes to
 * silence (the far end is sending, with no sound in it).
 */
export type RxVerdict =
  | "nothingArriving"
  | "notDecrypting"
  | "wrongPayloadType"
  | "notDecoding"
  | "farEndSilent";

/** Packets sent before a missing far end is worth reporting: about 2 s. */
const MIN_SENT = 100;
/** The share of a step's input it must lose to be named. */
const MOSTLY = 0.9;

/**
 * The step that is losing the far end's audio, or `null` when the audio
 * plays or too little of the call has passed to judge.
 */
export function rxVerdict(stats: RtpStats): RxVerdict | null {
  if (stats.packetsSent < MIN_SENT) return null;
  if (stats.rxDatagrams === 0) return "nothingArriving";
  if (stats.srtpAuthFailures >= stats.rxDatagrams * MOSTLY) return "notDecrypting";
  if (stats.packetsReceived > 0 && stats.otherPayloadType >= stats.packetsReceived * MOSTLY) {
    return "wrongPayloadType";
  }
  const audio = stats.decodedFrames + stats.decodeFailures;
  if (audio > 0 && stats.decodeFailures >= audio * MOSTLY) return "notDecoding";
  if (stats.decodedFrames > 0 && stats.silentFrames >= stats.decodedFrames * MOSTLY) {
    return "farEndSilent";
  }
  return null;
}
