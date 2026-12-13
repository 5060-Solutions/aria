import type { CallHistoryEntry } from "../types/sip";

/**
 * The words that say a history row was missed: "Missed while on another
 * call" for a ring this app turned away because another call was live,
 * "(missed)" for any other, nothing for a call that was not missed.
 */
export function missedLabelKey(
  entry: Pick<CallHistoryEntry, "missed" | "missedWhileBusy" | "answeredElsewhere">,
): "history.missedWhileBusy" | "history.missed" | null {
  if (!entry.missed) return null;
  return entry.missedWhileBusy ? "history.missedWhileBusy" : "history.missed";
}
