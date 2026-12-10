import { describe, expect, it } from "vitest";
import {
  callerTrustColor,
  callerTrustFrom,
  callerTrustLabelKey,
  callerTrustVariant,
  DEFAULT_SHOW_CALLER_VERIFICATION,
  parseCallerTrust,
  shownCallerTrust,
} from "./callerTrust";

describe("callerTrustFrom", () => {
  it("maps the result and attestation to the badge", () => {
    expect(callerTrustFrom("passed", "A")).toBe("verified");
    expect(callerTrustFrom("passed", "B")).toBe("partial");
    expect(callerTrustFrom("passed", "C")).toBe("partial");
    expect(callerTrustFrom("passed")).toBe("partial");
    expect(callerTrustFrom("passed", null)).toBe("partial");
    expect(callerTrustFrom("failed")).toBe("failed");
    expect(callerTrustFrom("failed", "A")).toBe("failed");
  });

  it("shows an outside call nobody vouched for as unverified", () => {
    expect(callerTrustFrom("none")).toBe("unvalidated");
    expect(callerTrustFrom("none", "A")).toBe("unvalidated");
  });

  it("shows nothing for a call with no result, or a result it does not know", () => {
    // An internal call carries no result at all.
    expect(callerTrustFrom(undefined)).toBeUndefined();
    expect(callerTrustFrom(null)).toBeUndefined();
    expect(callerTrustFrom("maybe")).toBeUndefined();
  });
});

describe("shownCallerTrust", () => {
  it("shows a badge only when the account has caller verification on", () => {
    expect(shownCallerTrust("passed", "A", true)).toBe("verified");
    expect(shownCallerTrust("failed", undefined, true)).toBe("failed");
    expect(shownCallerTrust("none", undefined, true)).toBe("unvalidated");
  });

  it("shows nothing when the account has caller verification off, whatever was sent", () => {
    expect(shownCallerTrust("passed", "A", false)).toBeUndefined();
    expect(shownCallerTrust("failed", undefined, false)).toBeUndefined();
    expect(shownCallerTrust("none", undefined, false)).toBeUndefined();
  });

  it("shows nothing when the call carried no verification", () => {
    expect(shownCallerTrust(undefined, undefined, true)).toBeUndefined();
  });
});

describe("caller verification default", () => {
  it("is on for a new account", () => {
    expect(DEFAULT_SHOW_CALLER_VERIFICATION).toBe(true);
  });
});

describe("parseCallerTrust", () => {
  it("keeps the levels a history row stores", () => {
    expect(parseCallerTrust("verified")).toBe("verified");
    expect(parseCallerTrust("partial")).toBe("partial");
    expect(parseCallerTrust("failed")).toBe("failed");
    expect(parseCallerTrust("unvalidated")).toBe("unvalidated");
  });

  it("reads a row saved before the none level existed as the failure it was", () => {
    // "unverified" was the only non-pass level, and only a failure got it.
    expect(parseCallerTrust("unverified")).toBe("failed");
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
    expect(callerTrustLabelKey("partial")).toBe("call.callerPartial");
    expect(callerTrustLabelKey("failed")).toBe("call.callerFailed");
    expect(callerTrustLabelKey("unvalidated")).toBe("call.callerUnverified");
  });

  it("colors verified green, partial and failed amber, no validation neutral", () => {
    expect(callerTrustColor("verified")).toBe("success");
    expect(callerTrustColor("partial")).toBe("warning");
    expect(callerTrustColor("failed")).toBe("warning");
    expect(callerTrustColor("unvalidated")).toBe("default");
  });

  it("fills only the failed badge, so it stands out from a partial pass", () => {
    expect(callerTrustVariant("failed")).toBe("filled");
    expect(callerTrustVariant("partial")).toBe("outlined");
    expect(callerTrustVariant("verified")).toBe("outlined");
    expect(callerTrustVariant("unvalidated")).toBe("outlined");
  });
});
