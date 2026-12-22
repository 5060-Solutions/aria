import { describe, expect, it } from "vitest";
import type { CountryCode } from "libphonenumber-js";
import { RETURNING_LABEL_KEY, returningCallNotice, returningLabelKey } from "./returningCall";
import type { Contact } from "../types/sip";

const t = (k: string) => `t:${k}`;
const US = "US" as CountryCode;

describe("the coming-back label", () => {
  it("is shown on a ringing call the PBX flagged as returning", () => {
    expect(returningLabelKey({ state: "incoming", returning: true })).toBe(RETURNING_LABEL_KEY);
  });

  it("is not shown on an ordinary incoming call", () => {
    expect(returningLabelKey({ state: "incoming" })).toBeNull();
    expect(returningLabelKey({ state: "incoming", returning: false })).toBeNull();
  });

  it("is not shown once the call is answered or ended", () => {
    expect(returningLabelKey({ state: "connected", returning: true })).toBeNull();
    expect(returningLabelKey({ state: "ended", returning: true })).toBeNull();
  });
});

describe("the coming-back notification", () => {
  const contacts: Contact[] = [
    { id: "c1", name: "Pat Doe", uri: "sip:+13035550100@x", phone: "+13035550100", favorite: false, source: "local" },
  ];

  it("names the far party under the label", () => {
    const n = returningCallNotice({ returning: true, remoteUri: "sip:+13035550100@pbx", remoteName: null }, contacts, US, t);
    expect(n?.title).toBe(`t:${RETURNING_LABEL_KEY}`);
    expect(n?.body.split("\n")[0]).toBe("Pat Doe");
  });

  it("falls back to the number when the far party is unknown", () => {
    const n = returningCallNotice({ returning: true, remoteUri: "sip:+13035550199@pbx" }, [], US, t);
    expect(n?.body).toContain("555");
  });

  it("never repeats an address as the name in a notification", () => {
    const address = "1002@tenant.example:5061";
    const result = returningCallNotice({ returning: true, remoteUri: "sip:" + address, remoteName: address }, [], US, t);
    expect(result?.body).toBe("1002");
  });

  it("does not label a returned extension with the other company's contact", () => {
    const names = [{ ...contacts[0], uri: "sip:204@company-a.example" }];
    const call = { returning: true, remoteUri: "sip:204@proxy.example" };
    expect(returningCallNotice(call, names, US, t, [], "company-b.example")?.body).toBe("204");
  });

  it("is not sent for an ordinary call", () => {
    expect(returningCallNotice({ remoteUri: "sip:+13035550100@pbx" }, contacts, US, t)).toBeNull();
    expect(returningCallNotice({ returning: false, remoteUri: "sip:+13035550100@pbx" }, contacts, US, t)).toBeNull();
  });
});
