import { describe, expect, it } from "vitest";
import {
  callerTrustColor,
  callerTrustLabelKey,
  parseCallerTrust,
  shownCallerTrust,
} from "./callerTrust";

describe("shownCallerTrust", () => {
  it("shows a trust level only when the account has caller verification on", () => {
    expect(shownCallerTrust("verified", true)).toBe("verified");
    expect(shownCallerTrust("unverified", true)).toBe("unverified");
  });

  it("shows nothing when the account has caller verification off, whatever the PBX sent", () => {
    expect(shownCallerTrust("verified", false)).toBeUndefined();
    expect(shownCallerTrust("unverified", false)).toBeUndefined();
  });

  it("shows nothing when the call carried no trust", () => {
    expect(shownCallerTrust(undefined, true)).toBeUndefined();
  });
});

describe("parseCallerTrust", () => {
  it("keeps the three levels the backend sends", () => {
    expect(parseCallerTrust("verified")).toBe("verified");
    expect(parseCallerTrust("partial")).toBe("partial");
    expect(parseCallerTrust("unverified")).toBe("unverified");
  });

  it("reads anything else, or nothing, as no evidence", () => {
    expect(parseCallerTrust(undefined)).toBeUndefined();
    expect(parseCallerTrust(null)).toBeUndefined();
    expect(parseCallerTrust("trusted")).toBeUndefined();
  });
});

describe("callerTrust presentation", () => {
  it("labels each level with its own i18n key", () => {
    expect(callerTrustLabelKey("verified")).toBe("call.callerVerified");
    expect(callerTrustLabelKey("unverified")).toBe("call.callerUnverified");
  });

  it("colors verified green, partial amber and unverified neutral", () => {
    expect(callerTrustColor("verified")).toBe("success");
    expect(callerTrustColor("partial")).toBe("warning");
    expect(callerTrustColor("unverified")).toBe("default");
  });
});
