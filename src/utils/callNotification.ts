import { invoke } from "@tauri-apps/api/core";
import { isPermissionGranted, requestPermission } from "@tauri-apps/plugin-notification";
import type { ActiveCall } from "../types/sip";
import { log } from "./log";

/**
 * The desktop notification of a ringing call, taken away again once the call
 * stops ringing. The notification plugin cannot remove a delivered
 * notification on macOS or Windows, so these go through the backend's
 * `show_call_notification` / `dismiss_call_notification`, which can.
 *
 * Kept by call id: the promise settles once the notification is shown (or
 * was not, for want of permission), so a removal never overtakes its showing.
 */
const ringing = new Map<string, Promise<boolean>>();

/** Shows the notification for the ringing call `callId`, once per call. */
export function notifyRingingCall(callId: string, title: string, body: string): void {
  if (ringing.has(callId)) return;
  const shown = (async () => {
    let granted = await isPermissionGranted();
    if (!granted) granted = (await requestPermission()) === "granted";
    if (!granted) return false;
    await invoke("show_call_notification", { key: callId, title, body });
    return true;
  })().catch((e: unknown) => {
    log.warn("[notification] call notification failed:", e);
    return false;
  });
  ringing.set(callId, shown);
}

/** Removes the notification of the call `callId`, if it has one. */
export function dismissCallNotification(callId: string): void {
  const shown = ringing.get(callId);
  if (!shown) return;
  ringing.delete(callId);
  void shown
    .then((was) => (was ? invoke("dismiss_call_notification", { key: callId }) : undefined))
    .catch((e: unknown) => log.warn("[notification] could not remove the call notification:", e));
}

/**
 * Removes the notification of every call that no longer rings: answered here
 * or elsewhere, hung up, missed, declined, or moved. A call that rings is in
 * `calls` as incoming; one in any other state, or gone, does not.
 */
export function dismissStoppedRinging(calls: ReadonlyArray<Pick<ActiveCall, "id" | "state">>): void {
  for (const id of [...ringing.keys()]) {
    if (!calls.some((c) => c.id === id && c.state === "incoming")) dismissCallNotification(id);
  }
}

/** The calls with a notification up, for tests. */
export function ringingNotificationsForTest(): string[] {
  return [...ringing.keys()];
}
