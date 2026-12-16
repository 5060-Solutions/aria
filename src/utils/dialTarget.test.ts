import { describe, expect, it } from "vitest";
import { dialInputKind, dialPaste, dialTargetError, sipAddress } from "./dialTarget";
import { dialUri } from "./sipUri";
import { deepLinkTarget } from "./deepLink";

const account = { domain: "pbx.example", autoCountryCode: true, stripPrefix: "1", prependPrefix: "9" };

describe("direct SIP dialing", () => {
  it.each([
    ["alice@example.org", "sip:alice@example.org"],
    ["  sip:Sales.East+team@voice.example:5080  ", "sip:Sales.East+team@voice.example:5080"],
    ["SIPS:Alice@voice.example:5061", "sips:Alice@voice.example:5061"],
    ["+13035550100@203.0.113.8", "sip:+13035550100@203.0.113.8"],
    ["1002@[2001:db8::1]:5080", "sip:1002@[2001:db8::1]:5080"],
    ["sales_desk-2@pbx", "sip:sales_desk-2@pbx"],
    ["sip:Alice@pbx;transport=tcp", "sip:Alice@pbx;transport=tcp"],
    ["sip:101@host;user=phone", "sip:101@host;user=phone"],
    ["sip:*123%23@host", "sip:*123%23@host"],
  ])("keeps %s intact, outside phone-number and contact rules", (value, expected) => {
    expect(dialInputKind(value)).toBe("address");
    expect(sipAddress(value)).toBe(expected);
    expect(dialPaste(value)).toEqual({ value: value.trim(), invalidAddress: false });
    expect(dialUri(value, account, "US")).toBe(expected);
  });

  it.each([
    "sips:alice@host;transport=udp", "@host", "alice@", "alice@@host", "alice@host:", "a@host:0", "a@host:05060", "a@host:65536", "a@host:five",
    "a@-host.example", "a@foo..bar", "a@.bar", "a@host-", "a@999.2.3.4", "a@[wrong]",
    "alice bob@host", "alice@ex ample.org", "alice@host and bob@host", "sip:", "sip:alice",
    "sip://alice@host", "mailto:alice@host", "https://alice@host", "alice:secret@host",
    "a@host?subject=x", "sip:a@host;method=BYE", "a@host;transport=tcp;transport=tls",
    "a@host\r\nX-Header: secret", "a%0d%0a@host", "a%00@host", "a%zz@host", "a@host>",
  ])("blocks malformed or unsafe addresses without falling back to a name or number (%s)", (value) => {
    expect(sipAddress(value)).toBeNull();
    expect(dialInputKind(value)).toBe("invalid");
    expect(dialPaste(value)).toEqual({ value: "", invalidAddress: true });
  });

  it("clears a previous destination after an unsafe SIP paste without storing its contents", () => {
    for (const previous of ["1001", "sip:alice@example.org"]) {
      for (const bad of ["alice@", "sip:alice:secret@pbx", "sip:alice@host\r\nVia: other"]) {
        const next = dialPaste(bad)?.value ?? previous;
        expect(next).toBe("");
        expect(dialInputKind(next)).toBe("empty");
      }
    }
    expect(dialInputKind("sip:123")).toBe("number");
    expect(dialUri("sip:123", { domain: "local.example" })).toBe("sip:123@local.example");
  });

  it("blocks insecure transports and leaves automatic transport verification to the native connection", () => {
    for (const transport of ["udp", "tcp"]) {
      expect(dialTargetError("SIPS:alice@host", transport)).toBe("dialer.sipsRequiresTls");
      expect(dialTargetError("sip:alice@host", transport)).toBeNull();
    }
    expect(dialTargetError("sips:alice@host", "tls")).toBeNull();
    expect(dialTargetError("sips:alice@host", "auto")).toBeNull();
    expect(dialTargetError("alice@", "tls")).toBe("dialer.invalidSipAddress");
  });

  it("keeps name search, extensions, star codes, numeric deep links and phone paste", () => {
    expect(dialInputKind("Pat Lee")).toBe("name");
    expect(dialInputKind("José")).toBe("name");
    expect(dialInputKind("+")).toBe("empty");
    expect(dialInputKind("1001")).toBe("number");
    expect(dialInputKind("*123#")).toBe("number");
    expect(dialInputKind("sip:1001")).toBe("number");
    expect(dialInputKind(" ")).toBe("empty");
    expect(dialPaste(" +1 (303) 555-0100 ")?.value).toBe("+13035550100");
    expect(dialPaste("١٠٠۲")?.value).toBe("1002");
    expect(dialPaste("Call 1001")).toBeNull();
    expect(dialPaste("1001\n1002")).toBeNull();
    expect(dialPaste("alice@host\nbob@host")?.value).toBe("");
  });

  it("decodes only an unambiguous SIP separator", () => {
    expect(deepLinkTarget("sips:desk%40example.org")).toBe("sips:desk@example.org");
    expect(deepLinkTarget("sip:desk%40north%40west@example.org")).toBe("desk%40north%40west@example.org");
    expect(deepLinkTarget("sip:desk%40north%40example.org")).toBeNull();
    expect(deepLinkTarget("sips:desk%40%40example.org")).toBeNull();
    expect(deepLinkTarget("sip:desk%2540example.org")).toBeNull();
  });

  it("prefills a valid SIP link and rejects malformed or injected data", () => {
    expect(deepLinkTarget("sip:alice@example.org")).toBe("alice@example.org");
    expect(deepLinkTarget("SIP:alice%40example.org")).toBe("alice@example.org");
    expect(deepLinkTarget("sip:sales%40west@example.org")).toBe("sales%40west@example.org");
    expect(deepLinkTarget("sips:alice@example.org")).toBe("sips:alice@example.org");
    expect(deepLinkTarget("sip:101")).toBe("101");
    expect(deepLinkTarget("tel:%2B1%20303%20555%200100")).toBe("+13035550100");
    for (const link of ["sip:alice@", "sip:bob%0A@pbx", "sip:alice@host%0D%0AVia:evil",
      "sip:alice%ZZ@pbx", "sip:alice:password@host", "tel:alice@example.org", "mailto:a@b"]) {
      expect(deepLinkTarget(link)).toBeNull();
    }
  });
});
