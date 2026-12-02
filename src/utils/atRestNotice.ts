import i18n from "../i18n";
import { notifyError } from "../stores/toastStore";
import type { AtRestProblem } from "./secureStorage";
import { log } from "./log";

/**
 * Tell the person that local data could not be protected or opened, in their
 * language and without the backend's wording. Nothing has been deleted in any
 * of these cases, and the message says so.
 */
export function atRestNoticeText(problem: AtRestProblem): string {
  switch (problem.code) {
    case "keyLost":
      return i18n.t("security.keyLost");
    case "keyUnavailable":
      return i18n.t("security.keyUnavailable");
    case "corrupt":
      return i18n.t("security.unreadable");
    default:
      return i18n.t("security.saveFailed");
  }
}

/** The problem the person has already been told about, so a launch that finds the same one stays quiet. */
const SEEN_KEY = "aria_at_rest_notice_seen";

function seenCode(): string | null {
  try {
    return localStorage.getItem(SEEN_KEY);
  } catch {
    return null;
  }
}

/** Forget what was shown, once the problem is gone, so a later one is announced. */
export function clearSeenAtRestNotice(): void {
  try {
    localStorage.removeItem(SEEN_KEY);
  } catch {
    // Only a convenience; the worst case is one repeated toast.
  }
}

/**
 * Show the problem as a toast, once. The toast is not repeated at every launch
 * for a problem that is still there: it has been seen, and Settings keeps the
 * explanation and the options for as long as it lasts.
 */
export function reportAtRestProblem(problem: AtRestProblem): void {
  log.warn("[at-rest]", problem.code, problem.message);
  if (seenCode() === problem.code) return;
  try {
    localStorage.setItem(SEEN_KEY, problem.code);
  } catch {
    // Without storage it may repeat; that is better than never showing it.
  }
  notifyError(`${atRestNoticeText(problem)} ${i18n.t("security.settingsHint")}`);
}
