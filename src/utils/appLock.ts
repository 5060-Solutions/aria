/**
 * The app lock's idle rule, kept pure so it is tested without timers. The lock
 * itself is the OS's user check (src-tauri/src/app_lock.rs); this only decides
 * when to close the app again.
 */

/** Idle times offered in settings, in minutes. */
export const APP_LOCK_IDLE_CHOICES = [1, 5, 15, 30] as const;

export const DEFAULT_APP_LOCK_IDLE_MINUTES = 5;

/** A stored idle time, or the default when it is missing or not one we offer. */
export function parseAppLockIdleMinutes(raw: string | null): number {
  const value = Number(raw);
  return (APP_LOCK_IDLE_CHOICES as readonly number[]).includes(value)
    ? value
    : DEFAULT_APP_LOCK_IDLE_MINUTES;
}

/**
 * Whether the lock overlay covers the app. It never covers a call: an incoming
 * or active call must be answerable, rejectable and hangupable without the OS
 * check. The lock gates recordings, transcripts and message threads only.
 */
export function appLockCovers(input: { locked: boolean; callVisible: boolean }): boolean {
  return input.locked && !input.callVisible;
}

/**
 * Whether the search palette may open. Search reaches texts and voicemail
 * transcriptions, which the lock hides, so it is closed while locked, even
 * when an incoming or active call keeps the overlay out of the way.
 */
export function searchAvailable(input: { locked: boolean }): boolean {
  return !input.locked;
}

/**
 * Whether the app should lock now: the lock is on, the app is open, and no
 * activity has been seen for the idle time.
 */
export function shouldRelock(input: {
  enabled: boolean;
  locked: boolean;
  lastActivityMs: number;
  nowMs: number;
  idleMinutes: number;
}): boolean {
  if (!input.enabled || input.locked) return false;
  return input.nowMs - input.lastActivityMs >= input.idleMinutes * 60_000;
}

/**
 * The locale key for a failed unlock. The backend answers with a code
 * ("unavailable" or "failed"), never text to show; anything else is "failed".
 */
export function unlockErrorKey(error: unknown): "settings.appLock.unavailable" | "settings.appLock.failed" {
  return error === "unavailable" ? "settings.appLock.unavailable" : "settings.appLock.failed";
}
