import { describe, expect, it } from "vitest";
import { dialUri, formatDialNumber, toSipUri } from "./sipUri";

describe("toSipUri", () => {
  it("uses a full sip:user@host as it is, lower-casing the scheme", () => {
    expect(toSipUri("sip:alice@example.com", "pbx")).toBe("sip:alice@example.com");
    expect(toSipUri("SIPS:alice@example.com", "pbx")).toBe("sips:alice@example.com");
  });

  it("treats a sip: prefix without a host like a bare number", () => {
    expect(toSipUri("sip:5551234", "pbx.example.com")).toBe("sip:5551234@pbx.example.com");
  });

  it("adds the scheme to anything with an @", () => {
    expect(toSipUri("bob@other.example", "pbx")).toBe("sip:bob@other.example");
  });

  it("strips formatting from a bare number and addresses it at the domain", () => {
    expect(toSipUri(" (555) 123-4567 ", "pbx.example.com")).toBe("sip:5551234567@pbx.example.com");
    expect(toSipUri("555.123.4567", "pbx")).toBe("sip:5551234567@pbx");
  });

  it("percent-encodes # so it does not end the user part", () => {
    expect(toSipUri("*123#", "pbx")).toBe("sip:*123%23@pbx");
  });
});

describe("formatDialNumber", () => {
  const us = "US";
  const aria = { pbxApiUrl: "https://api.example.com" };

  it("strips formatting when no rules are set", () => {
    expect(formatDialNumber("(303) 555-1234", null)).toBe("3035551234");
    expect(formatDialNumber("(303) 555-1234", {})).toBe("3035551234");
  });

  it("does not add a country code by default", () => {
    expect(formatDialNumber("(303) 555-1234", {}, us)).toBe("3035551234");
  });

  it("adds the country code when autoCountryCode is on", () => {
    expect(formatDialNumber("(303) 555-1234", { ...aria, autoCountryCode: true }, us)).toBe("+13035551234");
    expect(formatDialNumber("+44 20 7946 0958", { ...aria, autoCountryCode: true }, us)).toBe("+442079460958");
  });

  it("keeps the + on E.164 for US, GB and DE picks", () => {
    const on = { ...aria, autoCountryCode: true };
    expect(formatDialNumber("020 7946 0958", on, "GB")).toBe("+442079460958");
    expect(formatDialNumber("+44 20 7946 0958", on, "GB")).toBe("+442079460958");
    expect(formatDialNumber("030 901820", on, "DE")).toBe("+4930901820");
    expect(formatDialNumber("+49 30 901820", on, "DE")).toBe("+4930901820");
    expect(formatDialNumber("(303) 555-1234", on, "US")).toBe("+13035551234");
  });

  it("never rewrites an emergency number with autoCountryCode on, either account kind", () => {
    for (const kind of [{}, aria, { provisionedFrom: "qr" }]) {
      const on = { ...kind, autoCountryCode: true };
      for (const country of ["US", "GB", "DE"]) {
        for (const n of ["911", "112", "999", "000"]) {
          expect(formatDialNumber(n, on, country)).toBe(n);
        }
      }
      expect(formatDialNumber("9911", { ...on, prependPrefix: "9" }, "US")).toBe("911");
    }
  });

  it("keeps bare E.164 digits and the prefix on a generic account", () => {
    const rules = { autoCountryCode: true, prependPrefix: "9" };
    expect(formatDialNumber("(303) 555-1234", rules, us)).toBe("913035551234");
    expect(formatDialNumber("(303) 555-1234", { ...rules, ...aria }, us)).toBe("+13035551234");
    expect(formatDialNumber("(303) 555-1234", { ...rules, provisionedFrom: "qr" }, us)).toBe("+13035551234");
    expect(formatDialNumber("+44 20 7946 0958", { autoCountryCode: true }, us)).toBe("442079460958");
  });

  it("treats an invalid number alike on both account kinds, prefix applied", () => {
    const rules = { autoCountryCode: true, prependPrefix: "9" };
    expect(formatDialNumber("555-0100", rules, us)).toBe("95550100");
    expect(formatDialNumber("555-0100", { ...rules, ...aria }, us)).toBe("95550100");
  });

  it("strips a digit prefix from E.164 and drops the +", () => {
    const rules = { ...aria, autoCountryCode: true, stripPrefix: "1" };
    expect(formatDialNumber("(303) 555-1234", rules, us)).toBe("3035551234");
    expect(formatDialNumber("(303) 555-1234", { ...rules, prependPrefix: "9" }, us)).toBe("93035551234");
  });

  it("does not put an outside-line prefix before an E.164 number", () => {
    expect(
      formatDialNumber("020 7946 0958", { ...aria, autoCountryCode: true, prependPrefix: "9" }, "GB"),
    ).toBe("+442079460958");
  });

  it("leaves an invalid number alone with autoCountryCode on", () => {
    expect(formatDialNumber("1234", { autoCountryCode: true }, us)).toBe("1234");
    expect(formatDialNumber("555-0100", { autoCountryCode: true }, us)).toBe("5550100");
  });

  it("removes stripPrefix with and without a leading +", () => {
    expect(formatDialNumber("13035551234", { stripPrefix: "1" })).toBe("3035551234");
    expect(formatDialNumber("+13035551234", { stripPrefix: "1" })).toBe("3035551234");
    expect(formatDialNumber("3035551234", { stripPrefix: "1" })).toBe("3035551234");
  });

  it("never puts an outside-line prefix in front of an emergency number", () => {
    const acct = { prependPrefix: "9" };
    expect(formatDialNumber("911", acct)).toBe("911");
    expect(formatDialNumber("9911", acct)).toBe("911");
    expect(formatDialNumber("112", acct)).toBe("112");
    expect(formatDialNumber("9112", acct)).toBe("112");
    // Not an emergency number: the prefix still applies.
    expect(formatDialNumber("9115", acct)).toBe("99115");
  });

  it("adds prependPrefix", () => {
    expect(formatDialNumber("3035551234", { prependPrefix: "9" })).toBe("93035551234");
  });

  it("strips before it prepends", () => {
    expect(formatDialNumber("013035551234", { stripPrefix: "01", prependPrefix: "9" })).toBe("93035551234");
    expect(formatDialNumber("+13035551234", { stripPrefix: "1", prependPrefix: "9" })).toBe("93035551234");
  });

  it("does not prepend once the country code was added", () => {
    // The number is E.164 with its +, so no outside-line prefix goes in front.
    expect(
      formatDialNumber("(303) 555-1234", { ...aria, autoCountryCode: true, prependPrefix: "9" }, us),
    ).toBe("+13035551234");
  });

  it("leaves feature codes untouched", () => {
    const rules = { autoCountryCode: true, stripPrefix: "9", prependPrefix: "9" };
    expect(formatDialNumber("*97", rules, us)).toBe("*97");
    expect(formatDialNumber("#31#", rules, us)).toBe("#31#");
    expect(formatDialNumber("*72 303 555 1234", rules, us)).toBe("*72 303 555 1234");
  });

  it("does not prepend to a number that starts with +", () => {
    expect(formatDialNumber("+13035551234", { prependPrefix: "9" })).toBe("+13035551234");
    expect(formatDialNumber("+44 20 7946 0958", { prependPrefix: "9" })).toBe("+442079460958");
  });

  it("leaves anything with an @ or a full sip: URI untouched", () => {
    const rules = { autoCountryCode: true, stripPrefix: "1", prependPrefix: "9" };
    expect(formatDialNumber("alice@example.com", rules, us)).toBe("alice@example.com");
    expect(formatDialNumber("sip:13035551234@pbx", rules, us)).toBe("sip:13035551234@pbx");
    expect(formatDialNumber("sips:alice@example.com", rules, us)).toBe("sips:alice@example.com");
  });

  it("applies the rules to the user part of a sip: contact with no host", () => {
    expect(formatDialNumber("sip:13035551234", { stripPrefix: "1", prependPrefix: "9" })).toBe("93035551234");
    expect(formatDialNumber("sip:*97", { prependPrefix: "9" })).toBe("*97");
  });

  it("trims whitespace", () => {
    expect(formatDialNumber("  3035551234  ", {})).toBe("3035551234");
    expect(formatDialNumber("  alice@example.com ", {})).toBe("alice@example.com");
    expect(formatDialNumber("   ", { prependPrefix: "9" })).toBe("");
  });
});

describe("dialUri", () => {
  const account = { domain: "pbx.example.com", stripPrefix: "1", prependPrefix: "9" };

  it("applies the rules and addresses the result at the account domain", () => {
    expect(dialUri("(303) 555-1234", account, "US")).toBe("sip:93035551234@pbx.example.com");
    expect(dialUri("sip:13035551234", account, "US")).toBe("sip:93035551234@pbx.example.com");
  });

  it("keeps feature codes and full URIs intact", () => {
    expect(dialUri("*97", account)).toBe("sip:*97@pbx.example.com");
    expect(dialUri("sip:bob@other.example", account)).toBe("sip:bob@other.example");
  });

  it("falls back to an empty domain without an account", () => {
    expect(dialUri("5551234", undefined)).toBe("sip:5551234@");
  });
});
