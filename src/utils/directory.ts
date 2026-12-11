/**
 * The company directory (`GET /api/v1/me/directory` on an Aria PBX): the
 * tenant's people and groups. The backend fetches and caches it; this module
 * matches numbers against it and shapes the Company list.
 */

export type DirectoryKind = "person" | "ring_group" | "queue" | "conference";

export interface DirectoryPhoto {
  url: string;
  etag: string;
}

/** One entry, with the PBX's field names. */
export interface DirectoryPerson {
  extension_id: string;
  /** The extension. */
  number: string;
  display_name: string;
  title: string | null;
  department: string | null;
  photo: DirectoryPhoto | null;
  /** Company numbers (E.164) that ring this entry directly. */
  numbers: string[];
  kind: DirectoryKind | string;
}

/** What the backend answers. `supported: false`: the PBX has no such route. */
export interface DirectoryReply {
  supported: boolean;
  version: string;
  people: DirectoryPerson[];
  /** The signed-in extension's id, from the PBX session. */
  ownExtensionId?: string;
}

/** The sizes the PBX renders photos at that the app asks for. */
export type PhotoSize = 96 | 192;

/** What `PUT /me/photo` takes, checked here before anything is sent. */
export const PHOTO_TYPES = ["image/jpeg", "image/png", "image/webp"] as const;
export const MAX_PHOTO_BYTES = 5 * 1024 * 1024;

export type PhotoProblem = "type" | "size" | null;

/** Why a picked file cannot be the user's photo, or null when it can. */
export function photoProblem(file: { type: string; size: number }): PhotoProblem {
  if (!(PHOTO_TYPES as readonly string[]).includes(file.type)) return "type";
  if (file.size <= 0 || file.size > MAX_PHOTO_BYTES) return "size";
  return null;
}

// The same normalization as contacts (callerDisplay, voicemail): digits only,
// and two numbers of 7+ digits match when one ends the other, so a missing
// country code or trunk prefix still matches.
function digits(value: string): string {
  return value.replace(/\D/g, "");
}

function sameNumber(a: string, b: string): boolean {
  if (!a || !b) return false;
  if (a === b) return true;
  return a.length >= 7 && b.length >= 7 && (a.endsWith(b) || b.endsWith(a));
}

function userPart(value: string): string {
  return value.trim().replace(/^sips?:/i, "").replace(/^tel:/i, "").split("@")[0] ?? "";
}

/**
 * The entry a number belongs to: its extension (`number`) first, then one of
 * its direct company numbers (`numbers`). Takes a bare number, an extension
 * or a SIP URI.
 */
export function directoryEntryFor(
  value: string,
  people: ReadonlyArray<DirectoryPerson>,
): DirectoryPerson | null {
  if (people.length === 0) return null;
  const user = userPart(value);
  const wanted = digits(user);
  if (!wanted) return null;
  // An extension is matched exactly: "101" must not find "1101".
  const byExtension = people.find((p) => p.number === user || digits(p.number) === wanted);
  if (byExtension) return byExtension;
  return people.find((p) => (p.numbers ?? []).some((n) => sameNumber(digits(n), wanted))) ?? null;
}

export function isGroup(person: Pick<DirectoryPerson, "kind">): boolean {
  return person.kind !== "person";
}

/** The line under a name in the Company list: title and department. */
export function roleLine(person: Pick<DirectoryPerson, "title" | "department">): string {
  return [person.title, person.department]
    .map((v) => v?.trim())
    .filter((v): v is string => !!v)
    .join(" · ");
}

/**
 * The Company list for a search: people first (by name), then groups, each
 * matched on name, extension, title, department or a direct number.
 */
export function filterDirectory(people: ReadonlyArray<DirectoryPerson>, query: string): DirectoryPerson[] {
  const q = query.trim().toLowerCase();
  const qDigits = digits(q);
  const hits = people.filter((p) => {
    if (!q) return true;
    const text = [p.display_name, p.title ?? "", p.department ?? ""].some((v) => v.toLowerCase().includes(q));
    if (text) return true;
    if (!qDigits || /[a-z]/i.test(q)) return false;
    return [p.number, ...(p.numbers ?? [])].some((n) => digits(n).includes(qDigits));
  });
  return hits.sort(
    (a, b) => Number(isGroup(a)) - Number(isGroup(b)) || a.display_name.localeCompare(b.display_name),
  );
}

/** The number the Message button texts: the first direct company number, if any. */
export function textableNumber(person: Pick<DirectoryPerson, "numbers" | "kind">): string | null {
  if (isGroup(person)) return null;
  return (person.numbers ?? []).find((n) => /^\+[1-9]\d{6,14}$/.test(n.trim()))?.trim() ?? null;
}

/**
 * The signed-in user's own entry: by the session's extension id, else by the
 * extension number they sign in with.
 */
export function ownEntry(
  people: ReadonlyArray<DirectoryPerson>,
  extension: string,
  ownExtensionId?: string,
): DirectoryPerson | null {
  const id = ownExtensionId?.trim().toLowerCase();
  if (id) {
    const byId = people.find((p) => p.extension_id.toLowerCase() === id);
    if (byId) return byId;
  }
  const ext = extension.trim();
  if (!ext) return null;
  return people.find((p) => p.kind === "person" && p.number === ext) ?? null;
}
