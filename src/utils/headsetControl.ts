/**
 * Translating headset buttons into calls, and the call into what the headset
 * shows. The backend (`src-tauri/src/headset`) reads the buttons and drives
 * the lamps; this file holds the decisions in between, so they are tested
 * without a device.
 */

import type { ActiveCall } from "../types/sip";

/** What a headset button asks for; the names match the backend's serialization. */
export type HeadsetAction = "answer" | "hangUp" | "reject" | "toggleMute" | "toggleHold";

export type HeadsetPhase = "idle" | "ringing" | "inCall";

/** The call state the backend's lamp mapping reads. */
export interface HeadsetCallState {
  phase: HeadsetPhase;
  muted: boolean;
  held: boolean;
}

export const IDLE_HEADSET_STATE: HeadsetCallState = {
  phase: "idle",
  muted: false,
  held: false,
};

/**
 * The call the headset acts on: the primary call. An incoming call that is
 * alerting is "ringing"; anything dialing, connected, held or conferenced is
 * "inCall". Ended calls are idle.
 */
export function headsetCallState(primary: ActiveCall | null | undefined): HeadsetCallState {
  if (!primary) return IDLE_HEADSET_STATE;
  switch (primary.state) {
    case "incoming":
      return { phase: "ringing", muted: false, held: false };
    case "dialing":
    case "ringing":
    case "connected":
    case "held":
    case "conferenced":
      return { phase: "inCall", muted: primary.muted, held: primary.held };
    default:
      return IDLE_HEADSET_STATE;
  }
}

/** A call-control request for the frontend to perform. */
export type HeadsetPlan =
  | { kind: "answer"; callId: string }
  | { kind: "hangUp"; callId: string }
  | { kind: "toggleMute"; callId: string; mute: boolean }
  | { kind: "toggleHold"; callId: string; hold: boolean };

/**
 * What to do for a button press. Returns null when the action no longer
 * applies (the call ended between the press and the event), so a stale press
 * cannot hang up a call that came after it.
 */
export function planHeadsetAction(
  action: HeadsetAction,
  primary: ActiveCall | null | undefined,
): HeadsetPlan | null {
  if (!primary) return null;
  const state = headsetCallState(primary);
  switch (action) {
    case "answer":
      return state.phase === "ringing" ? { kind: "answer", callId: primary.id } : null;
    case "reject":
    case "hangUp":
      return state.phase === "ringing" || state.phase === "inCall"
        ? { kind: "hangUp", callId: primary.id }
        : null;
    case "toggleMute":
      return state.phase === "inCall"
        ? { kind: "toggleMute", callId: primary.id, mute: !primary.muted }
        : null;
    case "toggleHold":
      return state.phase === "inCall" && primary.state !== "dialing" && primary.state !== "ringing"
        ? { kind: "toggleHold", callId: primary.id, hold: !primary.held }
        : null;
  }
}
