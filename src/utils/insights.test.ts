import { describe, expect, it } from "vitest";
import {
  actionEntries,
  buildReminderIcs,
  dueFrom,
  followUpText,
  hasSpeechModel,
  numberFromUri,
  parseActionItems,
  phoneNumbersIn,
  plainActionText,
  summaryFrom,
  transcriptText,
} from "./insights";

// A call taken on a Wednesday, 2026-11-25, in local time.
const CALL_DAY = new Date(2026, 10, 25, 9, 30);

describe("parseActionItems", () => {
  it("keeps well-formed items with their owner", () => {
    const raw = [
      { owner: "local", text: "Send the revised quote" },
      { owner: "remote", text: "Confirm the delivery window" },
    ];
    expect(parseActionItems(raw)).toEqual([
      { owner: "local", text: "Send the revised quote" },
      { owner: "remote", text: "Confirm the delivery window" },
    ]);
  });

  it("drops entries that are not objects with usable text", () => {
    const raw = [
      null,
      "a bare string",
      { owner: "local" },
      { owner: "local", text: "   " },
      { owner: "local", text: 42 },
      { owner: "local", text: "Call back" },
    ];
    expect(parseActionItems(raw)).toEqual([{ owner: "local", text: "Call back" }]);
  });

  it("treats an unknown owner as unassigned rather than losing the item", () => {
    expect(parseActionItems([{ owner: "nobody", text: "Call back" }])).toEqual([
      { owner: "unassigned", text: "Call back" },
    ]);
  });

  it("returns nothing when the payload is not a list at all", () => {
    expect(parseActionItems(undefined)).toEqual([]);
    expect(parseActionItems("send it")).toEqual([]);
    expect(parseActionItems({ owner: "local", text: "x" })).toEqual([]);
  });

  it("caps the list and the length of each item", () => {
    const many = Array.from({ length: 30 }, (_, i) => ({ owner: "local", text: `do ${i}` }));
    expect(parseActionItems(many)).toHaveLength(10);
    const long = parseActionItems([{ owner: "local", text: "x".repeat(900) }]);
    expect(long[0].text.length).toBe(300);
  });
});

describe("phoneNumbersIn", () => {
  it("finds a number and keeps its leading plus", () => {
    expect(phoneNumbersIn("Ring her back on +1 (555) 123-0002 before Friday")).toEqual(["+15551230002"]);
  });

  it("does not take a date for a phone number", () => {
    expect(phoneNumbersIn("Deliver on 2026-12-04")).toEqual([]);
  });

  it("drops short digit runs and duplicates", () => {
    expect(phoneNumbersIn("extension 2041, call 555-0100 or 555-0100")).toEqual(["5550100"]);
  });
});

describe("dueFrom", () => {
  it("reads an ISO date", () => {
    expect(dueFrom("Send the contract by 2026-12-04", CALL_DAY)).toEqual({ date: "2026-12-04", phrase: "2026-12-04" });
  });

  it("resolves tomorrow against the call day", () => {
    expect(dueFrom("Call back tomorrow", CALL_DAY)).toEqual({ date: "2026-11-26", phrase: "tomorrow" });
  });

  it("resolves a weekday to the next one after the call", () => {
    // Wednesday the 25th: "Friday" is the 27th.
    expect(dueFrom("Ship it on Friday", CALL_DAY)).toEqual({ date: "2026-11-27", phrase: "Friday" });
    // A weekday that is the call's own day means the following week.
    expect(dueFrom("Revisit Wednesday", CALL_DAY)).toEqual({ date: "2026-12-02", phrase: "Wednesday" });
  });

  it("keeps a relative phrase with no exact date", () => {
    expect(dueFrom("Follow up next week", CALL_DAY)).toEqual({ date: null, phrase: "next week" });
  });

  it("finds nothing when there is no date", () => {
    expect(dueFrom("Send the quote", CALL_DAY)).toEqual({ date: null, phrase: null });
  });
});

describe("actionEntries", () => {
  it("adds the phone number and due date an item mentions", () => {
    const [entry] = actionEntries(
      [{ owner: "local", text: "Call +1 555 123 0002 back by 2026-12-01" }],
      CALL_DAY,
    );
    expect(entry).toEqual({
      text: "Call +1 555 123 0002 back by 2026-12-01",
      owner: "local",
      phone: "+15551230002",
      due: "2026-12-01",
      dueText: "2026-12-01",
    });
  });
});

describe("numberFromUri", () => {
  it("takes the user part of a SIP URI", () => {
    expect(numberFromUri("sip:+15551230002@regular-test.ariaroute.com;transport=tls")).toBe("+15551230002");
    expect(numberFromUri("<sip:1001@example.test>")).toBe("1001");
  });

  it("returns an empty string for a URI with no user part", () => {
    expect(numberFromUri("sip:example.test")).toBe("");
  });
});

describe("followUpText", () => {
  it("lists the items under the given opening line", () => {
    const entries = actionEntries(
      [
        { owner: "local", text: "Send the quote" },
        { owner: "remote", text: "Confirm the window on Friday" },
      ],
      CALL_DAY,
    );
    expect(followUpText("Hi, following up on our call:", entries)).toBe(
      "Hi, following up on our call:\n- Send the quote\n- Confirm the window on Friday (Friday)",
    );
  });

  it("never exceeds the SMS body limit", () => {
    const entries = actionEntries([{ owner: "local", text: "y".repeat(300) }], CALL_DAY);
    const body = followUpText("Hi:", [...entries, ...entries, ...entries, ...entries, ...entries, ...entries]);
    expect(body.length).toBeLessThanOrEqual(1600);
  });
});

describe("plainActionText", () => {
  it("is one line per item for the clipboard", () => {
    const entries = actionEntries([{ owner: "remote", text: "Send the invoice" }], CALL_DAY);
    expect(plainActionText(entries)).toBe("- Send the invoice");
  });
});

describe("buildReminderIcs", () => {
  const now = new Date(Date.UTC(2026, 10, 25, 14, 0, 5));

  it("makes an all-day event on the due date", () => {
    const [entry] = actionEntries([{ owner: "local", text: "Send the contract by 2026-12-04" }], CALL_DAY);
    const ics = buildReminderIcs(entry, { uid: "reminder-1", now });
    expect(ics).toContain("BEGIN:VEVENT\r\n");
    expect(ics).toContain("UID:reminder-1\r\n");
    expect(ics).toContain("DTSTAMP:20261125T140005Z\r\n");
    expect(ics).toContain("DTSTART;VALUE=DATE:20261204\r\n");
    expect(ics).toContain("DTEND;VALUE=DATE:20261205\r\n");
    expect(ics).toContain("SUMMARY:Send the contract by 2026-12-04\r\n");
    expect(ics.endsWith("END:VCALENDAR\r\n")).toBe(true);
  });

  it("makes a task when there is no date, so it lands in the reminders app", () => {
    const [entry] = actionEntries([{ owner: "local", text: "Send the quote" }], CALL_DAY);
    const ics = buildReminderIcs(entry, { uid: "reminder-2", now });
    expect(ics).toContain("BEGIN:VTODO\r\n");
    expect(ics).not.toContain("DTSTART");
    expect(ics).toContain("SUMMARY:Send the quote\r\n");
  });

  it("escapes text so a comma or semicolon cannot end a property early", () => {
    const [entry] = actionEntries([{ owner: "local", text: "Quote, terms; net 30\nthen call" }], CALL_DAY);
    const ics = buildReminderIcs(entry, { uid: "reminder-3", now });
    expect(ics).toContain("SUMMARY:Quote\\, terms\\; net 30\\nthen call\r\n");
  });

  it("folds long lines at 75 octets with a leading space", () => {
    const [entry] = actionEntries([{ owner: "local", text: "a".repeat(200) }], CALL_DAY);
    const ics = buildReminderIcs(entry, { uid: "reminder-4", now });
    const line = ics.split("\r\n").find((l) => l.startsWith("SUMMARY:") || l.startsWith(" "));
    expect(line).toBeDefined();
    for (const physical of ics.split("\r\n")) {
      expect(new TextEncoder().encode(physical).length).toBeLessThanOrEqual(75);
    }
  });
});

describe("transcriptText", () => {
  it("joins the segments of an insight into one text", () => {
    expect(
      transcriptText({
        segments: [{ text: " Hi, it's Ana. " }, { text: "Can you call me back?" }],
      }),
    ).toBe("Hi, it's Ana. Can you call me back?");
  });

  it("is null when nothing was said", () => {
    expect(transcriptText({ segments: [] })).toBeNull();
    expect(transcriptText({ segments: [{ text: "   " }] })).toBeNull();
  });
});

describe("hasSpeechModel", () => {
  it("needs an installed speech-to-text model, not just any model", () => {
    expect(hasSpeechModel([{ kind: "llm", installed: true }])).toBe(false);
    expect(hasSpeechModel([{ kind: "stt", installed: false }])).toBe(false);
    expect(hasSpeechModel([{ kind: "llm", installed: true }, { kind: "stt", installed: true }])).toBe(true);
  });
});

describe("summaryFrom", () => {
  it("reads the action items and the degraded flag from an insight", () => {
    expect(summaryFrom({ actionItems: [{ owner: "remote", text: "Send the invoice" }], degraded: true })).toEqual({
      items: [{ owner: "remote", text: "Send the invoice" }],
      degraded: true,
    });
  });

  it("is empty and not degraded for an insight with no action field", () => {
    expect(summaryFrom({})).toEqual({ items: [], degraded: false });
  });
});
