/**
 * A call the PBX has this device place (`X-Aria-Originate`): another of the
 * user's devices asked for it. The PBX rings this device, which answers at
 * once, then refers it to the number to dial. The person sees an outgoing
 * "Calling <number>"; the leg to the PBX is plumbing, not a call of its own.
 */
import type { ActiveCall, CallState } from "../types/sip";

/** What the backend's "incoming" event says about an originate. */
export interface OriginatePayload {
  originateId?: string;
  originateTo?: string;
}

/** The originate an "incoming" event carries, or null for an ordinary call. */
export function originateOf(p: OriginatePayload): { id: string; to: string } | null {
  return p.originateId && p.originateTo ? { id: p.originateId, to: p.originateTo } : null;
}

/** The fields that make an originate leg show as an outgoing call to `to`. */
export function originateCallFields(
  o: { id: string; to: string },
  domain: string | undefined,
): Pick<ActiveCall, "remoteUri" | "remoteName" | "state" | "direction" | "originateId" | "originateTo" | "muted"> {
  return {
    remoteUri: domain ? `sip:${o.to}@${domain}` : `sip:${o.to}`,
    remoteName: undefined,
    state: "dialing",
    direction: "outbound",
    originateId: o.id,
    originateTo: o.to,
    // Muted from the start, for good: nothing from the room goes out on this leg.
    muted: true,
  };
}

/** The leg could not be answered: it rings like any other call. */
export function ringInstead(
  remoteUri: string,
  remoteName: string | undefined,
): Pick<ActiveCall, "remoteUri" | "remoteName" | "state" | "direction" | "originateId" | "originateTo" | "muted"> {
  return {
    remoteUri,
    remoteName,
    state: "incoming",
    direction: "inbound",
    originateId: undefined,
    originateTo: undefined,
    muted: false,
  };
}

/**
 * The state to show for a backend state. The originate leg is connected to the
 * PBX as soon as it is answered, but the call the person asked for is still
 * being dialed, so it keeps saying "Calling".
 */
export function shownState(call: Pick<ActiveCall, "originateId">, state: string): CallState {
  return call.originateId && state === "connected" ? "dialing" : (state as CallState);
}

/** Whether a call belongs in history: not the plumbing leg of an originate. */
export function filedInHistory(call: Pick<ActiveCall, "originateId">): boolean {
  return !call.originateId;
}
