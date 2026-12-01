/**
 * The unified search palette's matching: one ranked list over contacts, call
 * history, SMS threads and voicemails.
 *
 * It works only on what the app already holds in memory for its own views.
 * Call transcripts are not searched: they live in the encrypted insight store
 * and are read for display one call at a time, so searching them would mean
 * decrypting every transcript on each keystroke. Their headlines are the
 * exception, shown in History, and not searched here either.
 */

/** Calls are scanned newest first, up to this many. A history is kept for years. */
export const MAX_CALLS_SCANNED = 1000;

export type SearchKind = "contact" | "call" | "sms" | "voicemail";

/** Where choosing a hit takes the user, and what to select once they are there. */
export type SearchTarget =
  | { view: "contacts"; contactId: string; query: string }
  | { view: "history"; entryId: string }
  | { view: "messages"; accountId: string; didId: string; number: string }
  | { view: "voicemail"; accountId: string; messageId: string };

export interface SearchHit {
  key: string;
  kind: SearchKind;
  title: string;
  subtitle: string;
  score: number;
  target: SearchTarget;
}

export interface ContactSource {
  id: string;
  name: string;
  phone: string;
  uri: string;
}

export interface CallSource {
  id: string;
  /** The caller's name when known, otherwise the number as shown. */
  label: string;
  number: string;
  startTime: number;
}

export interface ThreadSource {
  accountId: string;
  didId: string;
  number: string;
  /** The number as shown, which is the title. */
  label: string;
  /** The latest message's text, and any text of the thread already loaded. */
  preview: string;
}

export interface VoicemailSource {
  accountId: string;
  messageId: string;
  callerLabel: string;
  transcription: string | null;
  createdAt: string;
}

/** Already-loaded data, mapped by the caller into these plain shapes. */
export interface SearchSources {
  contacts: ReadonlyArray<ContactSource>;
  /** Newest first. Only the first `MAX_CALLS_SCANNED` are searched. */
  calls: ReadonlyArray<CallSource>;
  threads: ReadonlyArray<ThreadSource>;
  voicemails: ReadonlyArray<VoicemailSource>;
}

/** Lower-case with accents folded, so "zoe" finds "Zoë". */
export function normalizeText(s: string): string {
  return s.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase().trim();
}

function digitsOf(s: string): string {
  return s.replace(/\D/g, "");
}

interface Candidate {
  key: string;
  kind: SearchKind;
  title: string;
  subtitle: string;
  /** Searched for every term: names, previews, transcriptions. */
  texts: string[];
  /** Searched by digits, so "555-0100" finds "+1 555 0100". */
  numbers: string[];
  target: SearchTarget;
  /** A tie-breaker: newer first. */
  recency: number;
}

const KIND_ORDER: Record<SearchKind, number> = { contact: 0, call: 1, sms: 2, voicemail: 3 };

/**
 * How well a title matches the query, when every term is in it:
 * exact > leading > a word starting with the term > inside a word.
 * A hit that matched only in the body of its text scores lower still.
 */
function titleScore(title: string, terms: ReadonlyArray<string>, whole: string): number {
  if (terms.every((term) => title.includes(term))) {
    if (title === whole) return 100;
    if (title.startsWith(terms[0])) return 80;
    const words = title.split(/[\s\-_.@()+]+/);
    if (terms.every((term) => words.some((w) => w.startsWith(term)))) return 60;
    return 40;
  }
  return 20;
}

function matchCandidate(c: Candidate, terms: ReadonlyArray<string>, whole: string): number | null {
  const title = normalizeText(c.title);
  const haystack = [title, ...c.texts.map(normalizeText)].join(" ");
  const numberHaystack = c.numbers.map(digitsOf).join(" ");
  const everyTerm = terms.every((term) => {
    if (haystack.includes(term)) return true;
    const d = digitsOf(term);
    return d.length >= 3 && numberHaystack.includes(d);
  });
  if (!everyTerm) return null;
  return titleScore(title, terms, whole);
}

function candidates(sources: SearchSources): Candidate[] {
  const out: Candidate[] = [];
  for (const c of sources.contacts) {
    out.push({
      key: `contact:${c.id}`,
      kind: "contact",
      title: c.name,
      subtitle: c.phone || c.uri,
      texts: [c.name],
      numbers: [c.phone, c.uri],
      target: { view: "contacts", contactId: c.id, query: c.name },
      recency: 0,
    });
  }
  const calls = sources.calls.slice(0, MAX_CALLS_SCANNED);
  for (const call of calls) {
    out.push({
      key: `call:${call.id}`,
      kind: "call",
      title: call.label,
      subtitle: call.number,
      texts: [call.label],
      numbers: [call.number],
      target: { view: "history", entryId: call.id },
      recency: call.startTime,
    });
  }
  for (const t of sources.threads) {
    out.push({
      key: `sms:${t.accountId}|${t.didId}|${t.number}`,
      kind: "sms",
      title: t.label,
      subtitle: t.preview,
      texts: [t.preview],
      numbers: [t.number],
      target: { view: "messages", accountId: t.accountId, didId: t.didId, number: t.number },
      recency: 0,
    });
  }
  for (const v of sources.voicemails) {
    out.push({
      key: `voicemail:${v.messageId}`,
      kind: "voicemail",
      title: v.callerLabel,
      subtitle: v.transcription?.trim() ?? "",
      texts: [v.transcription ?? ""],
      numbers: [],
      target: { view: "voicemail", accountId: v.accountId, messageId: v.messageId },
      recency: Date.parse(v.createdAt) || 0,
    });
  }
  return out;
}

/**
 * Hits for `query`, best first, at most `limit`. Ties go to contacts, then
 * calls, texts and voicemails, and within a kind to the newer item.
 */
export function searchAll(query: string, sources: SearchSources, limit = 30): SearchHit[] {
  const whole = normalizeText(query);
  if (whole.length === 0) return [];
  const terms = whole.split(/\s+/).filter((t) => t.length > 0);

  const matched: Array<{ hit: SearchHit; recency: number }> = [];
  for (const c of candidates(sources)) {
    const score = matchCandidate(c, terms, whole);
    if (score === null) continue;
    matched.push({
      hit: { key: c.key, kind: c.kind, title: c.title, subtitle: c.subtitle, score, target: c.target },
      recency: c.recency,
    });
  }
  matched.sort(
    (a, b) =>
      b.hit.score - a.hit.score ||
      KIND_ORDER[a.hit.kind] - KIND_ORDER[b.hit.kind] ||
      b.recency - a.recency,
  );
  return matched.slice(0, limit).map((m) => m.hit);
}
