import { useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../stores/appStore";
import { useErgonomicsStore } from "../stores/ergonomicsStore";
import {
  headsetCallState,
  planHeadsetAction,
  type HeadsetAction,
  type HeadsetPlan,
} from "../utils/headsetControl";
import { log } from "../utils/log";
import { hangupCall, sipAnswer, sipHold, sipMute } from "./useSip";

function primaryCall() {
  const { activeCalls, primaryCallId } = useAppStore.getState();
  return activeCalls.find((c) => c.id === primaryCallId) ?? null;
}

/** Carry out a planned headset action with the same calls the on-screen controls make. */
async function perform(plan: HeadsetPlan): Promise<void> {
  const store = useAppStore.getState();
  switch (plan.kind) {
    case "answer":
      await sipAnswer(plan.callId);
      return;
    case "hangUp": {
      const call = store.activeCalls.find((c) => c.id === plan.callId);
      if (call) await hangupCall(call);
      return;
    }
    case "toggleMute": {
      const previous = !plan.mute;
      store.updateCall(plan.callId, { muted: plan.mute });
      try {
        await sipMute(plan.callId, plan.mute);
      } catch (e) {
        log.error("Headset mute failed:", e);
        useAppStore.getState().updateCall(plan.callId, { muted: previous });
      }
      return;
    }
    case "toggleHold": {
      const previous = !plan.hold;
      store.updateCall(plan.callId, { held: plan.hold });
      try {
        await sipHold(plan.callId, plan.hold);
      } catch (e) {
        log.error("Headset hold failed:", e);
        useAppStore.getState().updateCall(plan.callId, { held: previous });
      }
      return;
    }
  }
}

/**
 * Connects telephony headsets while the setting is on: starts or stops the
 * backend's HID worker, sends it the call state for the lamps, and carries out
 * the buttons. Nothing runs while the setting is off.
 */
export function useHeadsetControl(): void {
  const enabled = useErgonomicsStore((s) => s.headsetControl);
  const lamps = useAppStore((s) => {
    const call = s.activeCalls.find((c) => c.id === s.primaryCallId) ?? null;
    return JSON.stringify(headsetCallState(call));
  });

  useEffect(() => {
    void invoke("headset_set_enabled", { enabled }).catch((e) =>
      log.warn("[headset] could not change headset control:", e),
    );
  }, [enabled]);

  useEffect(() => {
    if (!enabled) return;
    void invoke("headset_set_call_state", { call: JSON.parse(lamps) }).catch((e) =>
      log.warn("[headset] could not send call state:", e),
    );
  }, [enabled, lamps]);

  useEffect(() => {
    if (!enabled) return;
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void listen<HeadsetAction>("headset-action", (e) => {
      // Read the primary call at the moment of the press, not when the
      // listener was set up, so a press after a call change acts on the
      // right call (or on none).
      const plan = planHeadsetAction(e.payload, primaryCall());
      if (plan) void perform(plan).catch((err) => log.error("[headset] action failed:", err));
    }).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [enabled]);
}
