import { describe, expect, it } from "vitest";
import { callerDisplay, contactForAddress, contactLine, dialerMatches, receivingLineLabel } from "./callerDisplay";
import type { Contact } from "../types/sip";

const contacts: Contact[] = [
  { id: "c1", name: "Pat Lee", uri: "sip:1002@test.ariaroute.com", favorite: false, source: "local" },
  { id: "c2", name: "Sam Rivera", uri: "sip:+12128402440@test.ariaroute.com", phone: "(212) 840-2440", favorite: true, source: "local" },
  { id: "c3", name: "Acme Support", uri: "sip:+14155550123@test.ariaroute.com", favorite: false, source: "google" },
];

describe("receivingLineLabel", () => {
  const sales = { id: "s", displayName: "Sales", username: "100", domain: "sales.example", enabled: true };
  const support = { ...sales, id: "h", displayName: "Support", domain: "help.example" };

  it("only labels a call with two or more enabled lines", () => {
    expect(receivingLineLabel([sales], "s", "Line")).toBeNull();
    expect(receivingLineLabel([sales, { ...support, enabled: false }], "s", "Line")).toBeNull();
    expect(receivingLineLabel([sales, support], "missing", "Line")).toBeNull();
    expect(receivingLineLabel([sales, support], "h", "Line")).toBe("Support");
  });

  it("falls back to a unique username or line position without exposing domains", () => {
    expect(receivingLineLabel([sales, { ...support, displayName: "Sales", username: "211" }], "h", "Line")).toBe("211");
    for (const displayName of ["Sales", "sip:100@help.example", "help.example", "office.ariaroute.com"]) {
      expect(receivingLineLabel([sales, { ...support, displayName }], "h", "Línea")).toBe("Línea 2");
    }
  });
});

describe("callerDisplay", () => {
  it("keeps routing labels out of incoming calls, including names containing the SIP URI", () => {
    const remoteUri = "SIPS:1002@test.ariaroute.com:5061;transport=tls";
    for (const remoteName of ["1002@test.ariaroute.com", remoteUri, "test.ariaroute.com", "TEST.ARIAROUTE.COM:5061", undefined]) {
      const call = { direction: "inbound", remoteUri, remoteName };
      expect(callerDisplay(call, [], "US")).toEqual({ primary: "1002", secondary: null, withheld: false });
      expect(callerDisplay(call, contacts, "US")).toEqual({ primary: "Pat Lee", secondary: "1002", withheld: false });
    }
    expect(callerDisplay({ remoteUri: '"Zoë" <sip:1002@office.example>;tag=3' }, [], "US").primary).toBe("Zoë");
    expect(callerDisplay({ remoteUri: "SIP:sales@office.example", remoteName: "Service Desk" }, [], "US").primary).toBe("Service Desk");
    expect(callerDisplay({ remoteUri: "tel:1002;phone-context=office.example" }, [], "US").primary).toBe("1002");
  });

  it("hides a network name even when a different host forwarded the call", () => {
    const remoteUri = "sip:1002@192.0.2.10";
    for (const remoteName of ["office.ariaroute.com", "phone.example.net:5061", "pbx.example.",
      "192.0.2.9:5060", "[2001:db8::5]:5061", "trunk.example;transport=tcp"]) {
      expect(callerDisplay({ remoteUri, remoteName }, [], "US").primary).toBe("1002");
      expect(callerDisplay({ remoteUri, remoteName }, contacts, "US", undefined, [], "test.ariaroute.com").primary)
        .toBe("Pat Lee");
    }
    expect(callerDisplay({ remoteUri: "sip:voice.tenant.example" }, [], "US", "Unknown caller").primary).toBe("Unknown caller");
    expect(callerDisplay({ remoteUri: '"Zoë" <sip:1002@office>', remoteName: "voice.tenant.example" }, [], "US").primary).toBe("Zoë");
    for (const remoteName of ["Dr. María Lee", "R. J.", "J.R.", "Sales 2.0", "Tech Support"]) {
      expect(callerDisplay({ remoteUri, remoteName }, [], "US").primary).toBe(remoteName);
    }
  });

  it("keeps the caller private when a conflicting field would disclose the identity", () => {
    for (const call of [
      { remoteUri: "sip:anonymous@anonymous.invalid", remoteName: "5550142" },
      { remoteUri: "sips:Restricted@office", remoteName: "Pat Lee" },
      { remoteUri: '"Private" <sip:1002@office>', remoteName: "Pat Lee" },
      { remoteUri: "sip:1002@office", remoteName: "Unknown caller" },
    ]) {
      expect(callerDisplay(call, contacts, "US", "Unknown caller"))
        .toEqual({ primary: "Unknown caller", secondary: null, withheld: true });
    }
    expect(callerDisplay({ remoteUri: "", remoteName: "Pat Lee" }, [], "US", "Unknown caller").primary).toBe("Pat Lee");
  });

  it("keeps a withheld caller private even with a matching number", () => {
    expect(callerDisplay({ remoteUri: "sip:1002@office", remoteName: "Private" }, contacts, "US", "Unknown caller"))
      .toEqual({ primary: "Unknown caller", secondary: null, withheld: true });
  });

  it("names a short extension from the receiving account even if another contact comes first", () => {
    const call = { direction: "inbound", remoteUri: "sip:1002@192.0.2.10" };
    const same = { ...contacts[0], id: "c4", name: "Daniel", uri: "sips:1002@ACME.example:5061;transport=tls" };
    expect(callerDisplay(call, contacts, "US", undefined, [], "acme.example").primary).toBe("1002");
    expect(callerDisplay(call, [...contacts, same], "US", undefined, [], "acme.example").primary).toBe("Daniel");
    expect(callerDisplay(call, [{ ...same, uri: "1002" }], "US", undefined, [], "acme.example").primary).toBe("Daniel");
    expect(callerDisplay({ remoteUri: contacts[1].uri }, contacts, "US", undefined, [], "acme.example").primary).toBe("Sam Rivera");
  });

  it("keeps a dialed address separate from the same extension on a different PBX", () => {
    const call = { direction: "outbound", remoteUri: "sip:1002@other.example" };
    const who = callerDisplay(call, contacts, "US", undefined, [], "test.ariaroute.com");
    expect(who).toEqual({ primary: "1002@other.example", secondary: null, withheld: false });
    const same = callerDisplay({ ...call, remoteUri: contacts[0].uri }, contacts, "US", undefined, [], "TEST.ariaroute.com");
    expect(same.primary).toBe("Pat Lee");
    const saved = { ...contacts[0], name: "External", uri: "sip:1002@OTHER.example" };
    expect(callerDisplay(call, [saved], "US", undefined, [], "test.ariaroute.com"))
      .toEqual({ primary: "External", secondary: "1002@other.example", withheld: false });
  });

  it("shows the direct host even without a provider or with a numeric local contact", () => {
    const call = { direction: "outbound", remoteUri: "sip:1002@other.example", directSip: true };
    expect(callerDisplay(call, contacts, "US").primary).toBe("1002@other.example");
    expect(callerDisplay({ ...call, remoteUri: contacts[0].uri }, contacts, "US", undefined, [], "test.ariaroute.com"))
      .toEqual({ primary: "Pat Lee", secondary: "1002@test.ariaroute.com", withheld: false });
  });

  it("matches full addresses by case-sensitive user and case-insensitive host", () => {
    const saved = { ...contacts[0], uri: "sip:Sales2@Example.Org:5080" };
    expect(contactForAddress("Sales2@example.org:5080", [saved])).toBe(saved);
    expect(contactForAddress("sales2@example.org:5080", [saved])).toBeNull();
    expect(contactForAddress("Sales2@example.org", [saved])).toBeNull();
    expect(contactForAddress("Sales2@other.org:5080", [saved])).toBeNull();
  });

  it("shows a formatted number, never the host, for an unknown caller", () => {
    expect(callerDisplay({ remoteUri: "sip:+12128402440@192.81.23.4" }, [], "US")).toEqual({
      primary: "(212) 840-2440",
      secondary: null,
      withheld: false,
    });
    expect(callerDisplay({ remoteUri: "sip:2128402440@pbx.example" }, [], "US")).toEqual({
      primary: "(212) 840-2440",
      secondary: null,
      withheld: false,
    });
  });

  it("names a matching contact, with the number underneath", () => {
    expect(callerDisplay({ remoteUri: "sip:+12128402440@192.81.23.4" }, contacts, "US")).toEqual({
      primary: "Sam Rivera",
      secondary: "(212) 840-2440",
      withheld: false,
    });
    expect(callerDisplay({ remoteUri: "sip:1002@test.ariaroute.com" }, contacts, "US")).toEqual({
      primary: "Pat Lee",
      secondary: "1002",
      withheld: false,
    });
  });

  it("prefers the name the PBX sent, with the number underneath", () => {
    expect(callerDisplay({ remoteUri: "sip:+12128402440@192.81.23.4", remoteName: "Front Desk" }, [], "US")).toEqual({
      primary: "Front Desk",
      secondary: "(212) 840-2440",
      withheld: false,
    });
  });

  it("does not repeat a 'name' that is just the number again", () => {
    expect(callerDisplay({ remoteUri: "sip:1002@pbx", remoteName: "1002" }, [], "US")).toEqual({
      primary: "1002",
      secondary: null,
      withheld: false,
    });
    expect(callerDisplay({ remoteUri: "sip:+12128402440@pbx", remoteName: "+12128402440" }, [], "US")).toEqual({
      primary: "(212) 840-2440",
      secondary: null,
      withheld: false,
    });
  });

  it("keeps an extension as it is, and names a withheld caller as the UI asks", () => {
    expect(callerDisplay({ remoteUri: "sip:1002@pbx" }, [], "US")).toEqual({ primary: "1002", secondary: null, withheld: false });
    expect(callerDisplay({ remoteUri: "sip:anonymous@anonymous.invalid" }, [], "US")).toEqual({ primary: "anonymous", secondary: null, withheld: true });
    expect(callerDisplay({ remoteUri: "sip:anonymous@anonymous.invalid" }, [], "US", "Unknown caller")).toEqual({ primary: "Unknown caller", secondary: null, withheld: true });
    expect(callerDisplay({ remoteUri: "sip:Restricted@10.0.0.1", remoteName: "Restricted" }, [], "US", "Unknown caller").primary).toBe("Unknown caller");
  });
});

describe("dialerMatches", () => {
  it("does not suggest contacts for a SIP address or a partial SIP address", () => {
    expect(dialerMatches("1002@", contacts)).toEqual([]);
    expect(dialerMatches("1002@1.2.3.4", [{ ...contacts[0], uri: "sip:10021234@pbx" }])).toEqual([]);
  });

  it("matches contacts by name, case-insensitively, once letters are typed", () => {
    expect(dialerMatches("sa", contacts).map((c) => c.id)).toEqual(["c2"]);
    expect(dialerMatches("ACME", contacts).map((c) => c.id)).toEqual(["c3"]);
    expect(dialerMatches("lee", contacts).map((c) => c.id)).toEqual(["c1"]);
  });

  it("matches by digits too, so a partial number finds the contact", () => {
    expect(dialerMatches("212840", contacts).map((c) => c.id)).toEqual(["c2"]);
    expect(dialerMatches("1002", contacts).map((c) => c.id)).toEqual(["c1"]);
  });

  it("is empty for nothing typed or nothing matching, and favourites come first", () => {
    expect(dialerMatches("", contacts)).toEqual([]);
    expect(dialerMatches("zzz", contacts)).toEqual([]);
    const both: Contact[] = [contacts[2], { ...contacts[1], name: "Acme Sam" }];
    expect(dialerMatches("acme", both).map((c) => c.id)).toEqual(["c2", "c3"]);
  });
});

describe("contactLine", () => {
  it("is the formatted number, or the bare extension, without the phone's own domain", () => {
    expect(contactLine({ uri: "sip:+12128402440@test.ariaroute.com" }, "test.ariaroute.com", "US")).toBe("(212) 840-2440");
    expect(contactLine({ uri: "sip:1002@test.ariaroute.com" }, "test.ariaroute.com", "US")).toBe("1002");
    expect(contactLine({ uri: "sip:1002" }, "test.ariaroute.com", "US")).toBe("1002");
    expect(contactLine({ uri: "", phone: "1002" }, "test.ariaroute.com", "US")).toBe("1002");
  });

  it("keeps a foreign host, since that is what makes the address reachable", () => {
    expect(contactLine({ uri: "sip:1002@other-pbx.example" }, "test.ariaroute.com", "US")).toBe("1002@other-pbx.example");
  });

  it("adds a different phone number after a dot", () => {
    expect(contactLine({ uri: "sip:1002@test.ariaroute.com", phone: "(212) 840-2440" }, "test.ariaroute.com", "US")).toBe("1002 · (212) 840-2440");
    expect(contactLine({ uri: "sip:+12128402440@test.ariaroute.com", phone: "212-840-2440" }, "test.ariaroute.com", "US")).toBe("(212) 840-2440");
  });
});
