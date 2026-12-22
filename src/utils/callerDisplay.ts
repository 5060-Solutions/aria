import type { CountryCode } from "libphonenumber-js";
import { dialInputKind, sipAddress } from "./dialTarget";
import { formatDisplayNumber } from "./phoneFormat";
import type { Contact } from "../types/sip";
import { directoryEntryFor, type DirectoryPerson } from "./directory";

/** The user part of a SIP URI (or the whole thing when it has no `@`). */
export function uriUser(uri: string): string {
  return uri.replace(/^sips?:/i, "").split("@")[0] ?? "";
}

function digits(value: string): string {
  return value.replace(/\D/g, "");
}

/** A number as a person reads it: national for the default country, international otherwise; extensions as they came. */
export function formatNumber(user: string, defaultCountry: CountryCode): string {
  return formatDisplayNumber(user, defaultCountry);
}

function sameNumber(a: string, b: string): boolean {
  if (!a || !b) return false;
  if (a === b) return true;
  return a.length >= 7 && b.length >= 7 && (a.endsWith(b) || b.endsWith(a));
}

/** Numeric matching loses the host and can turn a port into an extension. */
export function contactForAddress(address: string, contacts: ReadonlyArray<Contact>): Contact | null {
  const wanted = sipAddress(address);
  if (!wanted) return null;
  const [user, host] = wanted.split("@");
  return contacts.find((c) => {
    const [otherUser, otherHost] = (sipAddress(c.uri) ?? "").split("@");
    return otherUser === user && otherHost?.toLowerCase() === host.toLowerCase();
  }) ?? null;
}

/** The contact whose extension or number is `user`, if any. */
export function contactForNumber(user: string, contacts: ReadonlyArray<Contact>): Contact | null {
  const wanted = digits(user);
  if (!wanted) return null;
  return contacts.find((c) => [uriUser(c.uri), c.phone ?? ""].some((v) => sameNumber(digits(v), wanted))) ?? null;
}

/**
 * The company directory's entry for a number, unless one of the user's own
 * contacts has it: a personal contact always wins.
 */
export function directoryMatch(
  user: string,
  contacts: ReadonlyArray<Contact>,
  people: ReadonlyArray<DirectoryPerson>,
): DirectoryPerson | null {
  if (people.length === 0 || contactForNumber(user, contacts)) return null;
  return directoryEntryFor(user, people);
}

export interface CallerDisplay {
  /** The big line: a name when one is known, else the number. */
  primary: string;
  /** The small line under it: the number when the big line is a name. */
  secondary: string | null;
  /** The caller sent no usable number (anonymous, restricted, empty). */
  withheld: boolean;
  /**
   * The company directory's entry for the number, when no personal contact
   * has it (a contact always wins): its photo goes on the avatar. Absent
   * when there is none.
   */
  entry?: DirectoryPerson;
}

const WITHHELD = new Set(["", "unknown", "anonymous", "restricted", "unavailable", "private", "withheld"]);

/**
 * Show the address for a directly dialed external destination. For incoming
 * calls and local numbers, keep the PBX host out of the caller ID.
 * With a personal contact for the number, a display name from the PBX wins,
 * then the contact's name. Without one, the company directory's name wins,
 * then the PBX's. Otherwise the number formatted for reading; an extension
 * or a withheld id stays as it is.
 */
export function callerDisplay(
  call: { remoteUri: string; remoteName?: string | null; direction?: string; directSip?: boolean },
  contacts: ReadonlyArray<Contact>,
  defaultCountry: CountryCode,
  /** What to call a caller who sent no number; the raw id when not given. */
  unknownLabel?: string,
  /** The company directory of the call's account. */
  people: ReadonlyArray<DirectoryPerson> = [],
  ownDomain?: string,
): CallerDisplay {
  const raw = call.remoteUri.trim();
  const addressPart = raw.match(/<([^>]*)>/)?.[1]?.trim() ?? raw;
  const user = uriUser(addressPart.replace(/^tel:/i, "")).split(/[;?:>]/)[0].trim();
  const sent = call.remoteName?.trim() ?? "";
  if (call.direction === "outbound") {
    const address = sipAddress(call.remoteUri)?.replace(/^sip:/, "");
    const host = address?.split("@")[1];
    if (address && (call.directSip || (ownDomain && host?.toLowerCase() !== ownDomain.toLowerCase()) || /[a-z]/i.test(user))) {
      const contact = contactForAddress(address, contacts);
      const name = sent && sent !== user && sent !== address ? sent : contact?.name;
      return { primary: name || address, secondary: name ? address : null, withheld: false };
    }
  }
  // An INVITE may put the whole From header or its host in the name field.
  // Keep the dialable identity for history and routing, never in an alert.
  const host = addressPart.split("@")[1]?.split(/[;?]/)[0].toLowerCase();
  function cleanName(value?: string): string | null {
    const name = value?.split("<")[0].trim().replace(/^"|"$/g, "").trim();
    if (!name || name === user || name.includes("@") || /^(sips?|tel):/i.test(name)) return null;
    if (name.toLowerCase() === host || name.toLowerCase() === host?.replace(/:\d+$/, "")) return null;
    if (/^[+().\s\d-]+$/.test(name) && digits(name) === digits(user)) return null;
    return name;
  }
  const sentName = cleanName(sent || (raw.includes("<") ? raw : undefined));
  const hiddenName = !!sentName && WITHHELD.has(sentName.toLowerCase());
  if (WITHHELD.has(user.toLowerCase()) || hiddenName) {
    const label = hiddenName ? (unknownLabel ?? sentName) : (sentName ?? unknownLabel ?? user);
    return { primary: label, secondary: null, withheld: true };
  }
  const number = formatNumber(user, defaultCountry);
  const contact = contactForNumber(user, contacts);
  const entry = contact ? null : directoryEntryFor(user, people);
  const name = contact ? (sentName ?? cleanName(contact.name)) : (cleanName(entry?.display_name) ?? sentName);
  const found = entry ? { entry } : {};
  if (name) return { primary: name, secondary: number, withheld: false, ...found };
  return { primary: number, secondary: null, withheld: false, ...found };
}

/**
 * Contacts the dialer offers for what was typed: by name once there are
 * letters, by digits otherwise, favourites first. Nothing for an empty box.
 */
export function dialerMatches(input: string, contacts: ReadonlyArray<Contact>, limit = 5): Contact[] {
  const q = input.trim().toLowerCase();
  const kind = dialInputKind(q);
  if (kind !== "number" && kind !== "name") return [];
  const qDigits = digits(q);
  const byName = kind === "name";
  const hits = contacts.filter((c) => {
    if (byName) return c.name.toLowerCase().includes(q);
    return qDigits.length > 0 && [uriUser(c.uri), c.phone ?? ""].some((v) => digits(v).includes(qDigits));
  });
  return hits
    .sort((a, b) => Number(b.favorite) - Number(a.favorite) || a.name.localeCompare(b.name))
    .slice(0, limit);
}

/** The line under a contact's name. */
export function contactLine(contact: Pick<Contact, "uri" | "phone">, ownDomain: string, defaultCountry: CountryCode): string {
  const user = uriUser(contact.uri);
  if (!user) return formatNumber(contact.phone?.trim() ?? "", defaultCountry);
  const host = contact.uri.replace(/^sips?:/i, "").split("@")[1] ?? "";
  const number = formatNumber(user, defaultCountry);
  const foreign = host && ownDomain && host.toLowerCase() !== ownDomain.toLowerCase();
  const main = foreign ? `${user}@${host}` : number;
  const phone = contact.phone?.trim();
  // The same number written another way (no country code, punctuation) is
  // not a second number.
  return phone && !sameNumber(digits(phone), digits(user)) ? `${main} · ${phone}` : main;
}

