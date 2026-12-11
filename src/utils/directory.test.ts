import { describe, expect, it } from "vitest";
import {
  directoryEntryFor,
  filterDirectory,
  ownEntry,
  photoProblem,
  roleLine,
  textableNumber,
  MAX_PHOTO_BYTES,
  type DirectoryPerson,
} from "./directory";
import { callerDisplay, directoryMatch } from "./callerDisplay";
import { callerLabel } from "./voicemail";
import { personLabel } from "./messaging";
import type { Contact } from "../types/sip";

function person(over: Partial<DirectoryPerson>): DirectoryPerson {
  return {
    extension_id: "6f1c1d3e-0a4b-4c55-9f0e-2d3b8a7c9e10",
    number: "1001",
    display_name: "Alice Smith",
    title: "Engineer",
    department: "R&D",
    photo: { url: "/api/v1/me/directory/photos/x", etag: "p1" },
    numbers: ["+13035550100"],
    kind: "person",
    ...over,
  };
}

const alice = person({});
const bob = person({ extension_id: "b", number: "1101", display_name: "Bob Jones", numbers: [], photo: null, title: null, department: "Sales" });
const sales = person({ extension_id: "g", number: "600", display_name: "Sales line", kind: "ring_group", photo: null, numbers: ["+13035550199"], title: null, department: null });
const people = [alice, bob, sales];

function contact(over: Partial<Contact>): Contact {
  return { id: "c1", name: "Mom", uri: "sip:1001", favorite: false, source: "local", ...over };
}

describe("directoryEntryFor", () => {
  it("matches the extension exactly, never a longer one ending in it", () => {
    expect(directoryEntryFor("1001", people)).toBe(alice);
    expect(directoryEntryFor("sip:1101@tenant.example", people)).toBe(bob);
    expect(directoryEntryFor("101", people)).toBeNull();
  });

  it("matches a direct company number the way contacts are matched", () => {
    expect(directoryEntryFor("+13035550100", people)).toBe(alice);
    // National form and punctuation: the same number.
    expect(directoryEntryFor("(303) 555-0100", people)).toBe(alice);
    expect(directoryEntryFor("sip:13035550100@carrier.example", people)).toBe(alice);
    expect(directoryEntryFor("tel:+1-303-555-0199", people)).toBe(sales);
  });

  it("finds nothing for an unknown, empty or withheld number, or an empty directory", () => {
    expect(directoryEntryFor("+14155550100", people)).toBeNull();
    expect(directoryEntryFor("anonymous", people)).toBeNull();
    expect(directoryEntryFor("", people)).toBeNull();
    expect(directoryEntryFor("1001", [])).toBeNull();
  });
});

describe("caller ID from the directory", () => {
  it("names a caller from the directory when no contact has the number", () => {
    const who = callerDisplay({ remoteUri: "sip:1001@t.example" }, [], "US", undefined, people);
    expect(who.primary).toBe("Alice Smith");
    expect(who.secondary).toBe("1001");
    expect(who.entry).toBe(alice);
  });

  it("prefers the directory's name to the one the PBX sent", () => {
    const who = callerDisplay({ remoteUri: "sip:+13035550100@t.example", remoteName: "WIRELESS CALLER" }, [], "US", undefined, people);
    expect(who.primary).toBe("Alice Smith");
  });

  it("lets a personal contact win: its name and no directory photo", () => {
    const mine = [contact({ name: "Ally", uri: "sip:1001" })];
    const who = callerDisplay({ remoteUri: "sip:1001@t.example" }, mine, "US", undefined, people);
    expect(who.primary).toBe("Ally");
    expect(who.entry).toBeUndefined();
    // A contact saved with the direct number wins for that number too.
    const byPhone = [contact({ name: "Ally", uri: "sip:x", phone: "303-555-0100" })];
    expect(directoryMatch("+13035550100", byPhone, people)).toBeNull();
    expect(directoryMatch("+13035550100", [], people)).toBe(alice);
  });

  it("keeps today's behavior without a directory", () => {
    const who = callerDisplay({ remoteUri: "sip:1001@t.example", remoteName: "Front desk" }, [], "US");
    expect(who.primary).toBe("Front desk");
    expect(who.entry).toBeUndefined();
    const withheld = callerDisplay({ remoteUri: "sip:anonymous@t.example" }, [], "US", "Unknown", people);
    expect(withheld.primary).toBe("Unknown");
    expect(withheld.entry).toBeUndefined();
  });

  it("names voicemail and message senders from the directory after contacts", () => {
    expect(callerLabel("sip:1101@t.example", [], people)).toBe("Bob Jones");
    expect(callerLabel("sip:1101@t.example", [contact({ name: "Bobby", uri: "sip:1101" })], people)).toBe("Bobby");
    expect(personLabel("+13035550100", [], "US", people)).toBe("Alice Smith");
    expect(personLabel("+14155550100", [], "US", people)).toBe("(415) 555-0100");
  });
});

describe("the Company list", () => {
  it("lists people by name, then groups", () => {
    expect(filterDirectory(people, "").map((p) => p.display_name)).toEqual(["Alice Smith", "Bob Jones", "Sales line"]);
  });

  it("searches name, title, department, extension and direct numbers", () => {
    expect(filterDirectory(people, "bob").map((p) => p.number)).toEqual(["1101"]);
    expect(filterDirectory(people, "engineer").map((p) => p.number)).toEqual(["1001"]);
    expect(filterDirectory(people, "sales").map((p) => p.number)).toEqual(["1101", "600"]);
    expect(filterDirectory(people, "110").map((p) => p.number)).toEqual(["1101"]);
    expect(filterDirectory(people, "555-0199").map((p) => p.number)).toEqual(["600"]);
    expect(filterDirectory(people, "nobody")).toEqual([]);
  });

  it("shows title and department, and texts only a person's direct number", () => {
    expect(roleLine(alice)).toBe("Engineer · R&D");
    expect(roleLine(bob)).toBe("Sales");
    expect(roleLine(sales)).toBe("");
    expect(textableNumber(alice)).toBe("+13035550100");
    expect(textableNumber(bob)).toBeNull();
    expect(textableNumber(sales)).toBeNull();
  });

  it("finds the signed-in user's own entry by extension", () => {
    expect(ownEntry(people, "1001")).toBe(alice);
    expect(ownEntry(people, "600")).toBeNull();
    expect(ownEntry(people, "")).toBeNull();
    // The session's extension id wins over a SIP username that is not the extension.
    expect(ownEntry(people, "josh", "B")).toBe(bob);
  });
});

describe("photoProblem", () => {
  it("takes JPEG, PNG and WebP up to 5 MB", () => {
    expect(photoProblem({ type: "image/jpeg", size: 1000 })).toBeNull();
    expect(photoProblem({ type: "image/webp", size: MAX_PHOTO_BYTES })).toBeNull();
    expect(photoProblem({ type: "image/gif", size: 1000 })).toBe("type");
    expect(photoProblem({ type: "image/png", size: MAX_PHOTO_BYTES + 1 })).toBe("size");
    expect(photoProblem({ type: "image/png", size: 0 })).toBe("size");
  });
});
