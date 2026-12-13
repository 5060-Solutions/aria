import type { CountryCode } from "libphonenumber-js";
import type { ActiveCall, Contact } from "../types/sip";
import type { DirectoryPerson } from "./directory";
import { callerDisplay } from "./callerDisplay";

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
): { title: string; body: string } | null {
  if (p.returning !== true) return null;
  const who = callerDisplay(p, contacts, defaultCountry, undefined, people);
  return { title: t(RETURNING_LABEL_KEY), body: who.secondary ? `${who.primary}\n${who.secondary}` : who.primary };
}
