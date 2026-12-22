import type { CountryCode } from "libphonenumber-js";
import { dialInputKind, sipAddress } from "./dialTarget";
import { formatDisplayNumber } from "./phoneFormat";
import type { Contact, SipAccount } from "../types/sip";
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
export function contactForNumber(user: string, contacts: ReadonlyArray<Contact>, domain?: string): Contact | null {
  const wanted = digits(user);
  if (!wanted) return null;
  // A short extension is local to the receiving account. Prefer an exact
  // account match, then a personal contact with no associated SIP domain.
  const scope = wanted.length < 7 && domain ? hostOf(domain) : null;
  let unscoped: Contact | null = null;
  for (const contact of contacts) {
    if (![uriUser(contact.uri), contact.phone ?? ""].some((v) => sameNumber(digits(v), wanted))) continue;
    if (!scope) return contact;
    const address = contact.uri.split("@")[1];
    if (address && hostOf(address) === scope) return contact;
    if (!address) unscoped ??= contact;
  }
  return unscoped;
}

function hostOf(address: string): string {
  return address.trim().split(/[;?>]/)[0].replace(/:\d+$/, "").replace(/\.$/, "").toLowerCase();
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

const WITHHELD = new Set(["unknown", "unknown caller", "anonymous", "restricted", "unavailable", "private", "withheld"]);

// A provider may send its own domain as the name while the From URI uses a proxy's IP.
// Match the entire label so punctuation in a human name or a dotted phone number survives.
const HOST_LABEL = /^(?:(?:[a-z0-9_-]+\.)+[a-z][a-z0-9-]{1,62}\.?|(?:\d{1,3}\.){3}\d{1,3}|\[[a-f0-9:]+\])(?::\d{1,5})?(?:[;?]\S*)?$/i;

function displayPart(value?: string): string {
  return value?.split("<")[0].trim().replace(/^"|"$/g, "").trim() ?? "";
}

type ReceivingAccount = Pick<SipAccount, "id" | "displayName" | "username" | "domain" | "enabled">;

/** Name the receiving line only when there is a choice. Never use a SIP host to disambiguate. */
export function receivingLineLabel(
  accounts: readonly ReceivingAccount[],
  accountId: string,
  lineWord: string,
): string | null {
  const enabled = accounts.filter((a) => a.enabled);
  const line = enabled.find((a) => a.id === accountId);
  if (!line || enabled.length < 2) return null;

  const nameFor = (a: ReceivingAccount) => {
    const name = displayPart(a.displayName);
    if (!name || name.includes("@") || /^(sips?|tel):/i.test(name) || HOST_LABEL.test(name) ||
        hostOf(a.domain) === name.toLowerCase()) return "";
    return name;
  };
  const userFor = (a: ReceivingAccount) => {
    const user = uriUser(a.username).split(/[;?:>]/)[0].trim();
    return HOST_LABEL.test(user) || WITHHELD.has(user.toLowerCase()) ? "" : user;
  };
  const name = nameFor(line);
  if (name && !enabled.some((a) => a !== line && nameFor(a).toLowerCase() === name.toLowerCase())) return name;
  const user = userFor(line);
  if (user && !enabled.some((a) => a !== line && userFor(a) === user)) return user;
  return lineWord + " " + (enabled.indexOf(line) + 1);
}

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
  const party = uriUser(addressPart.replace(/^tel:/i, ""));
  const user = !addressPart.includes("@") && HOST_LABEL.test(party) ? "" : party.split(/[;?:>]/)[0].trim();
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
  const embedded = raw.includes("<") ? displayPart(raw) : "";
  const hidden = [user, displayPart(sent), embedded].find((value) => WITHHELD.has(value.toLowerCase()));
  if (hidden) return { primary: unknownLabel ?? hidden, secondary: null, withheld: true };
  const host = addressPart.split("@")[1]?.split(/[;?]/)[0].toLowerCase();
  function cleanName(value?: string): string | null {
    const name = displayPart(value);
    if (!name || name === user || name.includes("@") || /^(sips?|tel):/i.test(name)) return null;
    if (name.toLowerCase() === host || name.toLowerCase() === host?.replace(/:\d+$/, "")) return null;
    if (/^[+().\s\d-]+$/.test(name) && digits(name) === digits(user)) return null;
    return name;
  }
  const sentName = [sent, embedded].map(cleanName).find((value) => value && !HOST_LABEL.test(value));
  if (!user) return { primary: sentName ?? unknownLabel ?? "", secondary: null, withheld: true };
  const number = formatNumber(user, defaultCountry);
  const contact = contactForNumber(user, contacts, ownDomain);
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

