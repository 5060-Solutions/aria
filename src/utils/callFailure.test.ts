import { describe, expect, it } from "vitest";
import en from "../locales/en.json";
import {
  callFailureMessage,
  callFailureText,
  isForeignSipAddress,
  isReportableFailure,
  sipHost,
} from "./callFailure";

const account = { domain: "acme.aria-pbx.com", registrar: "sip.aria-pbx.com:5061", outboundProxy: undefined };

/** A stand-in for i18next's `t` over the real English strings. */
function t(key: string, values?: Record<string, string | number>): string {
  const text = key.split(".").reduce<unknown>((node, part) => (node as Record<string, unknown>)?.[part], en);
  if (typeof text !== "string") throw new Error(`missing key ${key}`);
  return text.replace(/\{\{(\w+)\}\}/g, (_, name: string) => String(values?.[name] ?? ""));
}

describe("sipHost", () => {
  it("reads the host of a SIP URI", () => {
    expect(sipHost("sip:99612974118@zoomcrc.com")).toBe("zoomcrc.com");
    expect(sipHost("<sips:bob@Example.COM:5061;transport=tls>")).toBe("example.com");
    expect(sipHost("sip:bob@[2001:db8::1]:5060")).toBe("2001:db8::1");
  });
  it("reads a configured host[:port]", () => {
    expect(sipHost("sip.aria-pbx.com:5061")).toBe("sip.aria-pbx.com");
    expect(sipHost("acme.aria-pbx.com.")).toBe("acme.aria-pbx.com");
  });
  it("has no host for tel: URIs, bare numbers in a URI without one, or nothing", () => {
    expect(sipHost("tel:+15551234567")).toBeNull();
    expect(sipHost("sip:pbx.example.com")).toBeNull();
    expect(sipHost(undefined)).toBeNull();
    expect(sipHost("")).toBeNull();
  });
});

describe("isForeignSipAddress", () => {
  it("is foreign for a SIP address at another company", () => {
    expect(isForeignSipAddress("sip:99612974118@zoomcrc.com", account)).toBe(true);
  });
  it("is not foreign at the account's domain or registrar", () => {
    expect(isForeignSipAddress("sip:2001@acme.aria-pbx.com", account)).toBe(false);
    expect(isForeignSipAddress("sip:2001@SIP.aria-pbx.com", account)).toBe(false);
  });
  it("is not foreign without a host or an account", () => {
    expect(isForeignSipAddress("tel:+15551234567", account)).toBe(false);
    expect(isForeignSipAddress("sip:99612974118@zoomcrc.com", undefined)).toBe(false);
  });
});

describe("isReportableFailure", () => {
  it("reports final refusals but not this app's own CANCEL or success", () => {
    expect(isReportableFailure(484)).toBe(true);
    expect(isReportableFailure(302)).toBe(true);
    expect(isReportableFailure(487)).toBe(false);
    expect(isReportableFailure(200)).toBe(false);
    expect(isReportableFailure(undefined)).toBe(false);
  });
});

describe("callFailureMessage", () => {
  it("says the phone system cannot call SIP addresses at other companies for a foreign 484", () => {
    expect(callFailureMessage({ status: 484, reason: "Address Incomplete" }, true)).toEqual({
      key: "callFailure.addressIncompleteForeign",
    });
    expect(
      callFailureText({ status: 484 }, "sip:99612974118@zoomcrc.com", account, t),
    ).toBe("Your phone system can’t call SIP addresses at other companies yet.");
  });

  it("says the phone system cannot call this address for a 484 at its own domain", () => {
    expect(callFailureMessage({ status: 484 }, false)).toEqual({ key: "callFailure.addressIncomplete" });
    expect(callFailureText({ status: 484 }, "sip:12@acme.aria-pbx.com", account, t)).toBe(
      "Your phone system can’t call this address.",
    );
  });

  it.each([
    [404, "That number or address wasn’t found."],
    [480, "The person you called is unavailable right now."],
    [486, "The line is busy."],
    [600, "The line is busy."],
    [603, "The call was declined."],
    [403, "Your phone system doesn’t allow this call."],
    [488, en.call.endedUnsupportedAudio],
    [606, en.call.endedUnsupportedAudio],
    [503, "Your phone system is temporarily unavailable. Try again shortly."],
    [408, "The call timed out with no answer."],
  ])("has its own words for %i", (status, text) => {
    expect(callFailureText({ status, reason: "Whatever" }, "sip:2001@acme.aria-pbx.com", account, t)).toBe(text);
  });

  it("falls back to the code and the reason phrase", () => {
    expect(callFailureText({ status: 502, reason: "Bad Gateway" }, "sip:1@acme.aria-pbx.com", account, t)).toBe(
      "Call failed (502 Bad Gateway)",
    );
    expect(callFailureText({ status: 502, reason: "  " }, "sip:1@acme.aria-pbx.com", account, t)).toBe(
      "Call failed (502)",
    );
    expect(callFailureText({ status: 410 }, "sip:1@acme.aria-pbx.com", account, t)).toBe("Call failed (410)");
  });
});
