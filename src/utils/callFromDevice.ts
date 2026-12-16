/**
 * "Call from <device>" (Aria PBX `POST /me/calls`): ask the PBX to ring one of
 * the user's other devices and have it dial a number. The pure rules; the
 * state and timers are in callFromDeviceStore.
 */
import type { Device } from "./callMove";
import { sipAddress } from "./dialTarget";
import { isEmergencyNumber } from "./sipUri";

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
export function destinationOf(target: string, ownDomain?: string): string {
  const bare = target.trim().replace(/^(sips?|tel):/i, "");
  // The originate API takes only a number. Stripping a foreign host could
  // call someone else on this PBX who happens to have the same extension.
  if (ownDomain !== undefined && bare.includes("@")) {
    const [user, host] = bare.split("@");
    if (!sipAddress(target) || /^sips:/i.test(target.trim())) return "";
    if (!/^(?:[+*0-9]|%23)+$/.test(user) || host.toLowerCase() !== ownDomain.toLowerCase()) return "";
  }
  return (bare.split(/[@;>?]/)[0] ?? "").replace(/\s+/g, "");
}

/**
 * Whether "Call from another device" is offered for a destination: there must
 * be one, and it must not be an emergency number (the PBX refuses those with a
 * 422; this keeps the button from being there at all). Defense in depth, with
 * the same list as `sipUri` and the backend's `sip::emergency`.
 */
export function offerable(destination: string): boolean {
  if (!destination) return false;
  return !isEmergencyNumber(destination.replace(/^\+/, ""));
}

/** `POST /me/calls` answers 201 with the PBX's id for the call. */
export function parseOriginated(raw: unknown): string | null {
  const id = raw && typeof raw === "object" ? (raw as { call_id?: unknown }).call_id : undefined;
  return typeof id === "string" && id ? id : null;
}

export type OriginateStatus = "pending" | "ringing" | "connected" | "failed" | "expired";

/**
 * `GET /tenants/{tid}/calls/{call_id}`: its status, `unknown` when it is not
 * one this app knows or is missing. The one place the field is read: the PBX
 * answers a ClickCall with a top-level `status`.
 */
export function parseOriginateStatus(raw: unknown): OriginateStatus | "unknown" {
  const s = raw && typeof raw === "object" ? (raw as { status?: unknown }).status : undefined;
  return s === "pending" || s === "ringing" || s === "connected" || s === "failed" || s === "expired"
    ? s
    : "unknown";
}

/** The ClickCall's `detail` (nullable): why it failed, when the PBX says. */
export function parseOriginateDetail(raw: unknown): string | null {
  const d = raw && typeof raw === "object" ? (raw as { detail?: unknown }).detail : undefined;
  return typeof d === "string" && d.trim() ? d.trim() : null;
}

/**
 * What a status means for the person watching: keep waiting, done, failed, or
 * unreadable (a status this app does not know: said at once, not left to the
 * time limit).
 */
export function originateOutcome(
  status: OriginateStatus | "unknown",
): "waiting" | "done" | "failed" | "unreadable" {
  switch (status) {
    case "unknown":
      return "unreadable";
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

/**
 * The i18n key for a refused status read (401, 403, 404): the PBX will not
 * answer for this call, so waiting would only run out the clock. `null` for
 * any other error, which may pass.
 */
export function statusReadDeniedKey(status: number | undefined): string | null {
  return status === 401 || status === 403 || status === 404 ? "callFromDevice.statusDenied" : null;
}

/** The i18n key for a status answer this app cannot read. */
export const STATUS_UNKNOWN_KEY = "callFromDevice.statusUnknown";
