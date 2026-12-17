import { describe, expect, it } from "vitest";
import { directIdentity, directTarget } from "./directSip";
import type { SipAccount } from "../types/sip";

describe("optional host-direct SIP route", () => {
  it("requires explicit opt-in and a full SIP address", () => {
    expect(directTarget("alice@example.org", false)).toBeNull();
    expect(directTarget("Alice.Sales@example.org:5070", true)).toBe("sip:Alice.Sales@example.org:5070");
    expect(directTarget("SIPS:alice@example.org;transport=tcp", true)).toBe("sips:alice@example.org;transport=tcp");
    for (const bad of ["1001", "sip:123", "Alice", "sip:alice@", "sip://alice@host", "a:b@host", "sip:bob@[2001:db8::1]",
      "sip:alice@host;method=BYE", "911@host", "sip:+112@host", "sip:%39%31%31@host",
      "sip:000@host", "sip:*97@host", "sip:%23123@host"]) {
      expect(directTarget(bad, true)).toBeNull();
    }
  });

  it("allows anonymous offline use and sends only the local identity and media preferences", () => {
    expect(directIdentity(undefined)).toBeNull();
    const account: SipAccount = {
      id: "local", username: "alice", displayName: "Alice", domain: "example.org",
      password: "secret", transport: "tls", port: 5061, registrar: "private.invalid",
      outboundProxy: "proxy.invalid", authUsername: "private", authRealm: "realm",
      enabled: true, autoRecord: true, srtpMode: "sdes-required",
      codecs: [{ codec: "opus", enabled: true, priority: 1 }],
    };
    expect(directIdentity(account)).toEqual({
      username: "alice", displayName: "Alice", domain: "example.org", srtpMode: "sdes-required",
      codecs: [{ codec: "opus", enabled: true, priority: 1 }],
    });
  });
});
