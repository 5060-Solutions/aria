import { describe, expect, it } from "vitest";
import { MAX_CALLS_SCANNED, searchAll, type SearchSources } from "./search";

function sources(overrides: Partial<SearchSources> = {}): SearchSources {
  return {
    contacts: [],
    calls: [],
    threads: [],
    voicemails: [],
    ...overrides,
  };
}

describe("searchAll", () => {
  it("returns nothing for an empty or blank query", () => {
    const s = sources({ contacts: [{ id: "c1", name: "Ada", phone: "+15550100", uri: "" }] });
    expect(searchAll("", s)).toEqual([]);
    expect(searchAll("   ", s)).toEqual([]);
  });

  it("finds a contact by part of the name, ignoring case and accents", () => {
    const s = sources({ contacts: [{ id: "c1", name: "Zoë Müller", phone: "", uri: "" }] });
    const hits = searchAll("MULL", s);
    expect(hits).toHaveLength(1);
    expect(hits[0]).toMatchObject({ kind: "contact", title: "Zoë Müller" });
    expect(hits[0].target).toEqual({ view: "contacts", contactId: "c1", query: "Zoë Müller" });
  });

  it("matches a formatted phone number by its digits", () => {
    const s = sources({ contacts: [{ id: "c1", name: "Ada", phone: "+15550100123", uri: "" }] });
    expect(searchAll("555-0100", s)).toHaveLength(1);
    expect(searchAll("(555) 010", s)).toHaveLength(1);
  });

  it("requires every term to match somewhere", () => {
    const s = sources({
      contacts: [
        { id: "c1", name: "Ada Lovelace", phone: "", uri: "" },
        { id: "c2", name: "Ada Byron", phone: "", uri: "" },
      ],
    });
    const hits = searchAll("ada lovelace", s);
    expect(hits.map((h) => h.key)).toEqual(["contact:c1"]);
  });

  it("ranks an exact or leading match above a match in the middle of a name", () => {
    const s = sources({
      contacts: [
        { id: "c1", name: "Marcus Ada", phone: "", uri: "" },
        { id: "c2", name: "Adam Smith", phone: "", uri: "" },
        { id: "c3", name: "Ada", phone: "", uri: "" },
      ],
    });
    expect(searchAll("ada", s).map((h) => h.title)).toEqual(["Ada", "Adam Smith", "Marcus Ada"]);
  });

  it("finds a call by the caller's name or number, and opens that entry", () => {
    const s = sources({
      calls: [
        { id: "h1", label: "Pat Kim", number: "+15550199", startTime: 200 },
        { id: "h2", label: "+15550123", number: "+15550123", startTime: 100 },
      ],
    });
    const byName = searchAll("kim", s);
    expect(byName[0]).toMatchObject({ kind: "call", title: "Pat Kim" });
    expect(byName[0].target).toEqual({ view: "history", entryId: "h1" });
    expect(searchAll("0123", s).map((h) => h.key)).toEqual(["call:h2"]);
  });

  it("only scans the most recent calls, so a huge history stays fast", () => {
    // The caller passes calls newest first; a match beyond the scan window is not searched.
    const calls = Array.from({ length: MAX_CALLS_SCANNED + 200 }, (_, i) => ({
      id: `h${i}`,
      label: i === MAX_CALLS_SCANNED + 100 ? "Old Friend" : `Caller ${i}`,
      number: `+1555${String(i).padStart(7, "0")}`,
      startTime: 0,
    }));
    expect(searchAll("old friend", sources({ calls }))).toEqual([]);
    expect(searchAll("caller 5", sources({ calls }))).not.toEqual([]);
  });

  it("finds an SMS thread by its number or the last message's text", () => {
    const s = sources({
      threads: [
        { accountId: "a1", didId: "d1", number: "+15550123", label: "+15550123", preview: "see you Friday" },
      ],
    });
    const byText = searchAll("friday", s);
    expect(byText[0]).toMatchObject({ kind: "sms", title: "+15550123" });
    expect(byText[0].target).toEqual({ view: "messages", accountId: "a1", didId: "d1", number: "+15550123" });
    expect(searchAll("0123", s)).toHaveLength(1);
  });

  it("finds a voicemail by its transcription and opens that message", () => {
    const s = sources({
      voicemails: [
        {
          accountId: "a1",
          messageId: "m9",
          callerLabel: "Unknown caller",
          transcription: "please call the plumber about the boiler",
          createdAt: "2026-11-20T10:00:00Z",
        },
      ],
    });
    const hits = searchAll("boiler", s);
    expect(hits).toHaveLength(1);
    expect(hits[0]).toMatchObject({ kind: "voicemail", title: "Unknown caller" });
    expect(hits[0].target).toEqual({ view: "voicemail", accountId: "a1", messageId: "m9" });
  });

  it("respects the limit", () => {
    const contacts = Array.from({ length: 50 }, (_, i) => ({ id: `c${i}`, name: `Sam ${i}`, phone: "", uri: "" }));
    expect(searchAll("sam", sources({ contacts }), 20)).toHaveLength(20);
  });
});
