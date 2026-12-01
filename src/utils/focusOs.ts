import { invoke } from "@tauri-apps/api/core";
import type { FocusState } from "./focusDnd";

/**
 * The OS Focus now. Read only: it never shows a permission prompt, so the
 * poll can call it as often as it likes without holding anything up.
 */
export function readOsFocus(): Promise<FocusState> {
  return invoke<FocusState>("os_focus_state").catch((): FocusState => "unknown");
}

/**
 * Asks for the Focus permission (macOS shows its prompt the first time) and
 * reads the state. The prompt can wait minutes for an answer, so this is
 * never awaited inside the sync queue.
 */
export function askFocusAccess(): Promise<FocusState> {
  return invoke<FocusState>("os_focus_request_access").catch((): FocusState => "unknown");
}

/** The permission is asked for on the person's toggle-on, nowhere else. */
export function turnedOn(was: boolean, now: boolean): boolean {
  return now && !was;
}
