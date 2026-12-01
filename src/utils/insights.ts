import { MAX_BODY_CHARS } from "./messaging";

/**
 * Follow-ups from a call's on-device summary, and the one-click actions on
 * them: a follow-up text, a copy, and a reminder file the OS opens.
 *
 * The summary model's output is checked here again rather than trusted. The
 * desktop backend already parses it defensively, but this is the last point
 * before text is shown, copied, or written into a calendar file.
 */

export type ActionOwner = "local" | "remote" | "unassigned";

export interface AiActionItem {
  owner: ActionOwner;
  text: string;
}

/** An item plus what it says about a number to ring and a date to meet. */
export interface ActionEntry extends AiActionItem {
  phone: string | null;
  /** `YYYY-MM-DD`, when the text names a day we can resolve. */
  due: string | null;
  /** The words the due date came from, as the summary wrote them. */
  dueText: string | null;
}

/** A model can list more than this; more than this is not a usable follow-up list. */
const MAX_ITEMS = 10;
const MAX_ITEM_CHARS = 300;
const OWNERS: ReadonlyArray<ActionOwner> = ["local", "remote", "unassigned"];

/**
 * The action items from a summary, checked item by item. Anything that is not
 * an object with text is dropped, and an unknown owner becomes "unassigned"
 * so a small model's odd label does not cost the item.
 */
export function parseActionItems(raw: unknown): AiActionItem[] {
  if (!Array.isArray(raw)) return [];
  const out: AiActionItem[] = [];
  for (const candidate of raw) {
    if (out.length >= MAX_ITEMS) break;
    if (typeof candidate !== "object" || candidate === null) continue;
    const { owner, text } = candidate as { owner?: unknown; text?: unknown };
    if (typeof text !== "string") continue;
    const trimmed = text.trim();
    if (trimmed.length === 0) continue;
    const known = typeof owner === "string" && (OWNERS as ReadonlyArray<string>).includes(owner);
    out.push({
      owner: known ? (owner as ActionOwner) : "unassigned",
      text: trimmed.slice(0, MAX_ITEM_CHARS),
    });
  }
  return out;
}

/** The part of an insight the UI reads: what was said, in order. */
export interface InsightTranscript {
  segments: ReadonlyArray<{ text: string }>;
}

/** The transcript as one text, or null when nothing was said. */
export function transcriptText(insight: InsightTranscript): string | null {
  const text = insight.segments
    .map((s) => s.text.trim())
    .filter((s) => s.length > 0)
    .join(" ");
  return text.length > 0 ? text : null;
}

/** Whether the on-device speech model is on disk, the only one transcription needs. */
export function hasSpeechModel(models: ReadonlyArray<{ kind: string; installed: boolean }>): boolean {
  return models.some((m) => m.kind === "stt" && m.installed);
}

/**
 * The follow-ups and degraded flag of a stored insight. An insight from an
 * older build has no action field at all, which is an empty list, not an error.
 */
export function summaryFrom(insight: { actionItems?: unknown; degraded?: unknown }): {
  items: AiActionItem[];
  degraded: boolean;
} {
  return {
    items: parseActionItems(insight.actionItems),
    degraded: insight.degraded === true,
  };
}

const ISO_DATE = /^\d{4}-\d{2}-\d{2}$/;
const PHONE_RUN = /\+?\d[\d\s().-]{5,}\d/g;

/**
 * Phone numbers the text names, with a leading plus kept and everything else
 * reduced to digits. An ISO date is not a number, and a run of fewer than
 * seven digits is an extension, so neither is taken.
 */
export function phoneNumbersIn(text: string): string[] {
  const found: string[] = [];
  for (const match of text.match(PHONE_RUN) ?? []) {
    if (ISO_DATE.test(match.trim())) continue;
    const digits = match.replace(/\D/g, "");
    if (digits.length < 7 || digits.length > 15) continue;
    const normalized = match.trimStart().startsWith("+") ? `+${digits}` : digits;
    if (!found.includes(normalized)) found.push(normalized);
  }
  return found;
}

const WEEKDAYS = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];

function isoOf(d: Date): string {
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

function addDays(d: Date, days: number): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + days);
}

/**
 * The day an item is due, resolved against the day of the call: an ISO date,
 * "today" or "tomorrow", or a weekday meaning the next one after the call.
 * "Next week" is kept as the words but has no exact day, so it is not made
 * into a calendar date.
 */
export function dueFrom(text: string, callDay: Date): { date: string | null; phrase: string | null } {
  const iso = text.match(/\b(\d{4}-\d{2}-\d{2})\b/);
  if (iso) {
    const [y, m, d] = iso[1].split("-").map(Number);
    const check = new Date(y, m - 1, d);
    if (check.getFullYear() === y && check.getMonth() === m - 1 && check.getDate() === d) {
      return { date: iso[1], phrase: iso[1] };
    }
  }
  const lower = text.toLowerCase();
  if (/\btoday\b/.test(lower)) return { date: isoOf(callDay), phrase: "today" };
  if (/\btomorrow\b/.test(lower)) return { date: isoOf(addDays(callDay, 1)), phrase: "tomorrow" };
  if (/\bnext week\b/.test(lower)) return { date: null, phrase: "next week" };
  for (let i = 0; i < WEEKDAYS.length; i++) {
    const word = WEEKDAYS[i];
    const match = lower.match(new RegExp(`\\b${word}\\b`));
    if (!match || match.index === undefined) continue;
    // The next such day after the call; the call's own weekday means a week on.
    const delta = (i - callDay.getDay() + 7) % 7 || 7;
    const phrase = text.slice(match.index, match.index + word.length);
    return { date: isoOf(addDays(callDay, delta)), phrase };
  }
  return { date: null, phrase: null };
}

export function actionEntries(items: ReadonlyArray<AiActionItem>, callDay: Date): ActionEntry[] {
  return items.map((item) => {
    const due = dueFrom(item.text, callDay);
    return {
      ...item,
      phone: phoneNumbersIn(item.text)[0] ?? null,
      due: due.date,
      dueText: due.phrase,
    };
  });
}

/**
 * The number a call or message was with, from its SIP URI: the user part, with
 * a leading plus kept. Empty when the URI has none.
 */
export function numberFromUri(uri: string): string {
  const bare = uri.replace(/^<|>$/g, "").replace(/^sips?:/i, "");
  const user = bare.split("@")[0]?.split(";")[0] ?? "";
  return /^[+\d*#]+$/.test(user) ? user : "";
}

/**
 * The text of a follow-up SMS: an opening line from the caller, then the items.
 * Trimmed to the body limit rather than sent past it, because the composer
 * would refuse the whole message.
 */
export function followUpText(opening: string, entries: ReadonlyArray<ActionEntry>): string {
  const lines = entries.map((e) => `- ${e.text}${e.dueText ? ` (${e.dueText})` : ""}`);
  const body = [opening, ...lines].join("\n");
  return body.length <= MAX_BODY_CHARS ? body : body.slice(0, MAX_BODY_CHARS);
}

/** The items as a plain list, for the clipboard. */
export function plainActionText(entries: ReadonlyArray<ActionEntry>): string {
  return entries.map((e) => `- ${e.text}`).join("\n");
}

const ICS_LINE_OCTETS = 75;

function escapeIcsText(text: string): string {
  return text
    .replace(/\\/g, "\\\\")
    .replace(/;/g, "\\;")
    .replace(/,/g, "\\,")
    .replace(/\r\n|\r|\n/g, "\\n");
}

/** RFC 5545 folding: no physical line over 75 octets, continuations start with a space. */
function foldLine(line: string): string {
  const encoder = new TextEncoder();
  const out: string[] = [];
  let current = "";
  let bytes = 0;
  let limit = ICS_LINE_OCTETS;
  for (const ch of line) {
    const size = encoder.encode(ch).length;
    if (bytes + size > limit) {
      out.push(current);
      current = "";
      bytes = 0;
      // The continuation's leading space counts toward its 75 octets.
      limit = ICS_LINE_OCTETS - 1;
    }
    current += ch;
    bytes += size;
  }
  out.push(current);
  return out.map((part, i) => (i === 0 ? part : ` ${part}`)).join("\r\n");
}

function utcStamp(d: Date): string {
  return d.toISOString().replace(/[-:]/g, "").replace(/\.\d{3}Z$/, "Z");
}

/**
 * A reminder for one follow-up as an iCalendar file. An item with a resolved
 * day is an all-day event on that day; one without is a to-do, which the
 * calendar and reminders apps both show. The user confirms it in their own app.
 */
export function buildReminderIcs(
  entry: ActionEntry,
  opts: { uid: string; now: Date; description?: string },
): string {
  const lines = [
    "BEGIN:VCALENDAR",
    "VERSION:2.0",
    "PRODID:-//5060 Solutions//Aria//EN",
    "CALSCALE:GREGORIAN",
    entry.due ? "BEGIN:VEVENT" : "BEGIN:VTODO",
    `UID:${escapeIcsText(opts.uid)}`,
    `DTSTAMP:${utcStamp(opts.now)}`,
    `SUMMARY:${escapeIcsText(entry.text)}`,
  ];
  if (opts.description) lines.push(`DESCRIPTION:${escapeIcsText(opts.description)}`);
  if (entry.due) {
    const [y, m, d] = entry.due.split("-").map(Number);
    const start = new Date(y, m - 1, d);
    const end = addDays(start, 1);
    const compact = (x: Date) => isoOf(x).replace(/-/g, "");
    lines.push(`DTSTART;VALUE=DATE:${compact(start)}`, `DTEND;VALUE=DATE:${compact(end)}`);
    lines.push("END:VEVENT");
  } else {
    lines.push("END:VTODO");
  }
  lines.push("END:VCALENDAR");
  return lines.map(foldLine).join("\r\n") + "\r\n";
}
