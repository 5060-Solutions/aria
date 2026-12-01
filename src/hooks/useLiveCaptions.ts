import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../stores/appStore";
import { useCaptionsStore } from "../stores/captionsStore";
import {
  callsToRetry,
  hasSpeechModel,
  shouldCaption,
  type CaptionLine,
} from "../utils/liveCaptions";
import { log } from "../utils/log";

/** How often to look for a newly installed speech model while captions wait for one. */
const MODEL_RECHECK_MS = 3000;

interface LineEvent extends CaptionLine {
  callId: string;
}

interface StatusEvent {
  callId: string;
  running: boolean;
  droppedFrames: number;
  skippedChunks: number;
}

/**
 * Runs live captions for the calls that should have them: the setting is on
 * and the call is connected and not on hold. Everything else is stopped, so
 * nothing is tapped while the setting is off, on hold, or after the call. The
 * backend enforces the same setting; this is the part that knows which calls
 * are on screen.
 */
export function useLiveCaptions(): void {
  const enabled = useCaptionsStore((s) => s.enabled);
  const includeMine = useCaptionsStore((s) => s.includeMine);
  // A string, so the effect below re-runs only when the set of calls changes.
  const wanted = useAppStore((s) =>
    JSON.stringify(
      s.activeCalls
        .filter((c) => shouldCaption(enabled, c))
        .map((c) => c.id)
        .sort(),
    ),
  );
  const present = useAppStore((s) => JSON.stringify(s.activeCalls.map((c) => c.id).sort()));
  // Calls stopped for want of a speech model, as a string for the same reason.
  const waitingForModel = useCaptionsStore((s) =>
    JSON.stringify(callsToRetry(s.notice, JSON.parse(wanted) as string[]).sort()),
  );
  const [retry, setRetry] = useState(0);
  const started = useRef(new Map<string, boolean>());

  useEffect(() => {
    void useCaptionsStore.getState().load();
  }, []);

  useEffect(() => {
    let canceled = false;
    const unlisten: Array<() => void> = [];
    const keep = (fn: () => void) => {
      if (canceled) fn();
      else unlisten.push(fn);
    };
    void listen<LineEvent>("call-caption", (e) => {
      useCaptionsStore.getState().addLine(e.payload.callId, e.payload);
    }).then(keep);
    void listen<StatusEvent>("call-caption-status", (e) => {
      const { callId, droppedFrames, skippedChunks } = e.payload;
      useCaptionsStore.getState().setStats(callId, { droppedFrames, skippedChunks });
      // The backend ended it (the media session stopped): allow a new start.
      if (!e.payload.running) started.current.delete(callId);
    }).then(keep);
    return () => {
      canceled = true;
      unlisten.forEach((fn) => fn());
    };
  }, []);

  useEffect(() => {
    const ids: string[] = JSON.parse(wanted);
    const running = started.current;
    for (const id of [...running.keys()]) {
      if (!ids.includes(id) || running.get(id) !== includeMine) {
        running.delete(id);
        void invoke("captions_stop", { callId: id }).catch((e) =>
          log.warn("[captions] could not stop:", e),
        );
      }
    }
    for (const id of ids) {
      if (running.has(id)) continue;
      running.set(id, includeMine);
      useCaptionsStore.getState().setNotice(id, null);
      void invoke("captions_start", { callId: id }).catch((code: unknown) => {
        // A stop or a newer start replaced this one while the model loaded.
        // Whatever replaced it owns the state now.
        if (code === "canceled") return;
        running.delete(id);
        useCaptionsStore.getState().setNotice(id, String(code));
      });
    }
  }, [wanted, includeMine, retry]);

  // A model installed mid-call, while the notice says there is none: start the
  // captions that were refused. There is no install event, so look now and then.
  useEffect(() => {
    const waiting: string[] = JSON.parse(waitingForModel);
    if (waiting.length === 0) return;
    let canceled = false;
    const timer = setInterval(() => {
      invoke<Array<{ kind: string; installed: boolean }>>("ai_models")
        .then((models) => {
          if (canceled || !hasSpeechModel(models)) return;
          for (const id of waiting) {
            started.current.delete(id);
            useCaptionsStore.getState().setNotice(id, null);
          }
          setRetry((n) => n + 1);
        })
        .catch((e) => log.warn("[captions] could not check for a speech model:", e));
    }, MODEL_RECHECK_MS);
    return () => {
      canceled = true;
      clearInterval(timer);
    };
  }, [waitingForModel]);

  useEffect(() => {
    const ids: string[] = JSON.parse(present);
    const { lines } = useCaptionsStore.getState();
    for (const id of Object.keys(lines)) {
      if (!ids.includes(id)) useCaptionsStore.getState().clearCall(id);
    }
  }, [present, enabled]);
}
