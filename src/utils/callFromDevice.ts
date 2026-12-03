/**
 * "Call from <device>" (Aria PBX `POST /me/calls`): ask the PBX to ring one of
 * the user's other devices and have it dial a number. The pure rules; the
 * state and timers are in callFromDeviceStore.
 */
import type { Device } from "./callMove";

/** How often the call's status is read. */
export const ORIGINATE_POLL_MS = 2_000;
/** How long the app watches for the other device to pick up before it stops. */
export const ORIGINATE_LIMIT_MS = 45_000;

/** The devices to offer: able to place calls, online, and not this computer. */
export function placeableDevices(devices: Device[], ownRegistrationId: string | null): Device[] {
  return devices.filter(
    (d) => d.canPlaceCalls === true && d.online && !d.current && d.registrationId !== ownRegistrationId,
  );
}

/**
 * The number to hand the PBX for a dial target: the user part of a
 * `sip:`/`sips:`/`tel:` URI, or the text itself, without spaces.
 */
export function destinationOf(target: string): string {
  const bare = target.trim().replace(/^(sips?|tel):/i, "");
  return (bare.split(/[@;>?]/)[0] ?? "").replace(/\s+/g, "");
}

/** `POST /me/calls` answers 201 with the PBX's id for the call. */
export function parseOriginated(raw: unknown): string | null {
  const id = raw && typeof raw === "object" ? (raw as { call_id?: unknown }).call_id : undefined;
  return typeof id === "string" && id ? id : null;
}

export type OriginateStatus = "pending" | "ringing" | "connected" | "failed" | "expired";

/** `GET /tenants/{tid}/calls/{call_id}`: its status, `unknown` when it is not one this app knows. */
export function parseOriginateStatus(raw: unknown): OriginateStatus | "unknown" {
  const s = raw && typeof raw === "object" ? (raw as { status?: unknown }).status : undefined;
  return s === "pending" || s === "ringing" || s === "connected" || s === "failed" || s === "expired"
    ? s
    : "unknown";
}

/** What a status means for the person watching: keep waiting, done, or failed. */
export function originateOutcome(status: OriginateStatus | "unknown"): "waiting" | "done" | "failed" {
  switch (status) {
    case "connected":
      return "done";
    case "failed":
    case "expired":
      return "failed";
    default:
      return "waiting";
  }
}

/** The i18n key for a status line while waiting. */
export function originateStatusKey(status: OriginateStatus | "unknown"): string {
  return status === "ringing" ? "callFromDevice.ringing" : "callFromDevice.starting";
}

/** The i18n key for what the person is told when the PBX refuses the request. */
export function originateErrorKey(status: number | undefined): string {
  switch (status) {
    case 400:
      return "callFromDevice.errMalformed";
    case 403:
      return "callFromDevice.errNoExtension";
    case 404:
      return "callFromDevice.errNotYourDevice";
    case 409:
      return "callFromDevice.errOffline";
    case 422:
      return "callFromDevice.errRules";
    case 429:
      return "callFromDevice.errLimit";
    default:
      return "callFromDevice.errGeneric";
  }
}

/** The i18n key for a call that was placed but did not connect. */
export function originateFailedKey(status: OriginateStatus | "timeout"): string {
  return status === "expired" || status === "timeout"
    ? "callFromDevice.notAnswered"
    : "callFromDevice.failed";
}
