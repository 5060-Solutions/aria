import type { CountryCode } from "libphonenumber-js";
import type { ActiveCall, CallHistoryEntry, Contact } from "../types/sip";
import type { DirectoryPerson } from "./directory";
import { callerDisplay, uriUser } from "./callerDisplay";

/**
 * A call the PBX rings back to the person after a move failed and the device
 * it was on is gone (`X-Aria-Returning: move`). It rings like any incoming
 * call, from the far party; only the line under the caller says it is coming
 * back. An emergency call is rung back every 30 s until answered, so the same
 * caller can arrive several times: each one rings, none is folded away.
 */
export const RETURNING_LABEL_KEY = "call.comingBack";

/** The label key for a call that is ringing because it is coming back, else null. */
export function returningLabelKey(call: Pick<ActiveCall, "state" | "returning">): string | null {
  return call.state === "incoming" && call.returning === true ? RETURNING_LABEL_KEY : null;
}

/**
 * The desktop notification for an incoming call event that is coming back:
 * the label as the title and the far party as the body. Null for any other
 * call.
 */
export function returningCallNotice(
  p: { returning?: boolean; remoteUri: string; remoteName?: string | null },
  contacts: ReadonlyArray<Contact>,
  defaultCountry: CountryCode,
  t: (key: string) => string,
  /** The company directory of the call's account, as the call screen uses it. */
  people: ReadonlyArray<DirectoryPerson> = [],
  receivingDomain?: string,
): { title: string; body: string } | null {
  if (p.returning !== true) return null;
  const who = callerDisplay(p, contacts, defaultCountry, t("history.unknownCaller"), people, receivingDomain);
  return { title: t(RETURNING_LABEL_KEY), body: who.secondary ? `${who.primary}\n${who.secondary}` : who.primary };
}

/**
 * How long one missed returning call stands for the rounds that follow it.
 * The PBX rings a returning call in 30 s rounds and CANCELs each one that
 * times out (`Reason: SIP;cause=480`); without this every round was a row.
 */
export const RETURNING_MISS_WINDOW_MS = 10 * 60 * 1000;

/**
 * Whether this far party's latest call in history (newest first) is a
 * missed returning call from the last ten minutes, so another round of the
 * same call is not filed again. The window runs from that first missed round.
 */
export function repeatReturningMiss(
  history: ReadonlyArray<Pick<CallHistoryEntry, "accountId" | "remoteUri" | "startTime" | "missed" | "returning">>,
  call: { accountId: string; remoteUri: string },
  now: number,
): boolean {
  const who = uriUser(call.remoteUri);
  // A withheld caller is nobody in particular: two of them are not one call.
  if (!who || /^anonymous$/i.test(who)) return false;
  // Only the party's latest call counts: once a round was answered (here or
  // elsewhere), the next time the call comes back unanswered is a new miss.
  const latest = history.find((e) => e.accountId === call.accountId && uriUser(e.remoteUri) === who);
  return (
    latest !== undefined &&
    latest.returning === true &&
    latest.missed &&
    now - latest.startTime < RETURNING_MISS_WINDOW_MS
  );
}
