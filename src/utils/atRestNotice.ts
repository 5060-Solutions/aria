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

export function reportAtRestProblem(problem: AtRestProblem): void {
  log.warn("[at-rest]", problem.code, problem.message);
  notifyError(atRestNoticeText(problem));
}
