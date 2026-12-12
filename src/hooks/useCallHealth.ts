import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { HeavyLoadHold, MicGapWindow, type CallHealth } from "../utils/callHealth";

/** What the call screen's quality indicator and stats panel read. */
export interface CallHealthReading {
  health: CallHealth;
  /** The heavy-load flag held for five seconds, so the warning does not flicker. */
  busy: boolean;
  /** Mic gaps over the last five seconds; null until two seconds of reads. */
  recentMicGaps: number | null;
}

/** How often the stats are read: once a second, like the phones. */
export const CALL_HEALTH_POLL_MS = 1_000;

/**
 * Reads `get_call_health` for `callId` once a second while `enabled`. Null
 * until the first reading, and while the call has no media. The busy hold
 * and the mic-gap window start afresh for each call.
 */
export function useCallHealth(callId: string | null, enabled: boolean): CallHealthReading | null {
  const [reading, setReading] = useState<{ callId: string; value: CallHealthReading } | null>(null);

  useEffect(() => {
    if (!callId || !enabled) return;
    const hold = new HeavyLoadHold();
    const gaps = new MicGapWindow();
    let cancelled = false;
    const poll = async () => {
      try {
        const health = await invoke<CallHealth | null>("get_call_health", { callId });
        if (cancelled) return;
        if (!health) {
          setReading(null);
          return;
        }
        const now = performance.now();
        setReading({
          callId,
          value: {
            health,
            busy: hold.add(now, health.heavyLoad),
            recentMicGaps: gaps.add(now, health.micGaps),
          },
        });
      } catch {
        if (!cancelled) setReading(null);
      }
    };
    void poll();
    const timer = setInterval(() => void poll(), CALL_HEALTH_POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [callId, enabled]);

  // A reading of another call, or one left from before the call was held
  // off, is not shown.
  return enabled && reading?.callId === callId ? reading.value : null;
}
