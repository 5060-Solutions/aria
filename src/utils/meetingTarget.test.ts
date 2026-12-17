import { describe, expect, it } from "vitest";
import { publicHistory, reviewBeforeDialing } from "./meetingTarget";
import type { CallHistoryEntry } from "../types/sip";

const call: CallHistoryEntry = {
  id: "call", accountId: "provider", remoteUri: "sip:Alice.Sales@host.test",
  remoteName: "Alice", direction: "outbound", duration: 12, missed: false, startTime: 0,
};

describe("meeting addresses in Recents", () => {
  it.each([
    ["123456789.secret..54321", "123456789"],
    ["1234%2Esecret%2e%2e54321", "1234"],
    ["%31%32%33%23secret", "%31%32%33"],
    ["123456789*secret", "123456789"],
  ])("removes private data from %s, including an echoed display name", (user, visible) => {
    const clean = publicHistory({
      ...call, remoteUri: `sips:${user}@gateway.test:5061`, remoteName: `Meeting ${user}`,
    });
    expect(clean.remoteUri).toBe(`sips:${visible}@gateway.test:5061`);
    expect(JSON.stringify(clean)).not.toMatch(/secret|54321/);
    expect(reviewBeforeDialing(clean)).toBe(true);
    expect(publicHistory(clean)).toEqual(clean);
  });

  it("does not autodial an extension left over after removing a possible passcode", () => {
    const entry = publicHistory({ ...call, remoteUri: "sip:123.sales@host.test" });
    expect(entry.remoteUri).toBe("sip:123@host.test");
    expect(reviewBeforeDialing(entry)).toBe(true);
  });

  it("removes a gateway-echoed passcode even after the destination was normalized", () => {
    const entry = publicHistory({
      ...call, remoteUri: "sip:123456789@gateway.test", remoteName: "Room <sip:123456789.secret@gateway.test>",
    });
    expect(entry.remoteName).toBeUndefined();
    expect(reviewBeforeDialing(entry)).toBe(true);
  });

  it("preserves ordinary SIP names and still requires a route choice for direct calls", () => {
    expect(publicHistory(call)).toEqual(call);
    expect(reviewBeforeDialing(publicHistory(call))).toBe(false);
    expect(reviewBeforeDialing(publicHistory({ ...call, directSip: true }))).toBe(true);
    expect(reviewBeforeDialing(publicHistory({ ...call, remoteUri: "sip:123@host.test" }))).toBe(false);
  });
});
