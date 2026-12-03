import { describe, expect, it } from "vitest";
import {
  callerTrustColor,
  callerTrustFrom,
  callerTrustLabelKey,
  parseCallerTrust,
  shownCallerTrust,
} from "./callerTrust";

describe("callerTrustFrom", () => {
  it("maps the PBX's result and attestation to the badge", () => {
    expect(callerTrustFrom("passed", "A")).toBe("verified");
    expect(callerTrustFrom("passed", "B")).toBe("partial");
    expect(callerTrustFrom("passed", "C")).toBe("partial");
    expect(callerTrustFrom("passed")).toBe("partial");
    expect(callerTrustFrom("passed", null)).toBe("partial");
    expect(callerTrustFrom("failed")).toBe("unverified");
    expect(callerTrustFrom("failed", "A")).toBe("unverified");
  });

  it("shows no badge for none, nothing, or a result it does not know", () => {
    expect(callerTrustFrom("none")).toBeUndefined();
    expect(callerTrustFrom("none", "A")).toBeUndefined();
    expect(callerTrustFrom(undefined)).toBeUndefined();
    expect(callerTrustFrom(null)).toBeUndefined();
    expect(callerTrustFrom("maybe")).toBeUndefined();
  });
});

describe("shownCallerTrust", () => {
  it("shows a badge only when the account has caller verification on", () => {
    expect(shownCallerTrust("passed", "A", true)).toBe("verified");
    expect(shownCallerTrust("failed", undefined, true)).toBe("unverified");
  });

  it("shows nothing when the account has caller verification off, whatever the PBX sent", () => {
    expect(shownCallerTrust("passed", "A", false)).toBeUndefined();
    expect(shownCallerTrust("failed", undefined, false)).toBeUndefined();
  });

  it("shows nothing when the call carried no verification", () => {
    expect(shownCallerTrust(undefined, undefined, true)).toBeUndefined();
  });
});

describe("parseCallerTrust", () => {
  it("keeps the three levels a history row stores", () => {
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
