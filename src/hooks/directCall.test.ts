import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.hoisted(() => {
  const mem = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => mem.get(k) ?? null,
    setItem: (k: string, v: string) => void mem.set(k, v),
    removeItem: (k: string) => void mem.delete(k),
  });
  vi.stubGlobal("window", {
    matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }),
    addEventListener: () => {}, removeEventListener: () => {},
  });
});
const invoke = vi.hoisted(() => vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>(async () => undefined));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("../i18n", () => ({ default: { t: (key: string) => key } }));
vi.mock("i18next", () => ({ default: { t: (key: string) => key } }));

import { useToastStore } from "../stores/toastStore";
import { useAppStore } from "../stores/appStore";
import { finishCall, placeCall } from "./useSip";
import type { SipAccount } from "../types/sip";

const account: SipAccount = {
  id: "account", displayName: "Desk", username: "1001", domain: "provider.invalid",
  password: "private", registrar: "private.invalid", transport: "udp", port: 5060, enabled: true,
};
const destination = { uri: "sip:alice@elsewhere.invalid:5080", accountId: account.id };
const signaling = () => invoke.mock.calls.filter(([cmd]) => cmd.startsWith("sip_"));

describe("direct SIP call routing", () => {
  beforeEach(() => {
    invoke.mockClear();
    vi.useFakeTimers();
    useAppStore.setState({
      accounts: [account], activeAccountId: account.id, activeCalls: [], activeCall: null,
      callHistory: [], directSipEnabled: false,
    });
  });
  afterEach(() => vi.useRealTimers());

  it("requires opt-in and still sends an ordinary dial through the provider", async () => {
    await expect(placeCall(destination, { direct: true })).rejects.toThrow("dialer.directUnavailable");
    expect(signaling()).toEqual([]);
    useAppStore.getState().setDirectSipEnabled(true);
    expect(localStorage.getItem("aria_direct_sip_enabled")).toBe("true");
    const id = await placeCall(destination);
    expect(signaling()).toEqual([["sip_make_call", { uri: destination.uri, callId: id }]]);
    expect(useAppStore.getState().activeCall?.directSip).toBeFalsy();
  });

  it("uses an independent SIPS command and preserves the full address in history", async () => {
    const uri = "sips:1001@elsewhere.invalid";
    useAppStore.getState().setDirectSipEnabled(true);
    const id = await placeCall({ ...destination, uri }, { direct: true });
    expect(signaling()).toEqual([["sip_make_direct_call", {
      uri, callId: id, identity: { username: "1001", domain: "provider.invalid", displayName: "Desk" },
    }]]);
    expect(useAppStore.getState().activeCall).toMatchObject({ id, directSip: true, remoteUri: uri });
    finishCall(id, { remoteUri: "sip:other@other.invalid" });
    finishCall(id);
    expect(useAppStore.getState().callHistory).toHaveLength(1);
    expect(useAppStore.getState().callHistory[0]).toMatchObject({ id, directSip: true, remoteUri: uri });
  });

  it.each([".secret..987654", "%2Esecret%2E%2E987654", "..987654"])(
    "sends the meeting destination intact and omits secrets from Recents (%s)",
    async (credentials) => {
      const uri = "sips:123456789" + credentials + "@meet.example:5061";
      useAppStore.getState().setDirectSipEnabled(true);
      const id = await placeCall({ ...destination, uri, remoteName: uri }, { direct: true });
      expect(signaling()[0][1]).toMatchObject({ uri });
      finishCall(id);
      const [entry] = useAppStore.getState().callHistory;
      expect(entry.remoteUri).toBe("sips:123456789@meet.example:5061");
      expect(entry.remoteName).toBeUndefined();
      expect(JSON.stringify(entry)).not.toContain("987654");
    },
  );

  it("explains an incompatible audio answer once without retrying", async () => {
    useToastStore.setState({ current: null, queue: [] });
    useAppStore.getState().setDirectSipEnabled(true);
    const id = await placeCall(destination, { direct: true });
    finishCall(id, { reason: "unsupported-audio" });
    finishCall(id, { reason: "unsupported-audio" });
    expect(useToastStore.getState().current?.message).toBe("call.endedUnsupportedAudio");
    expect(useToastStore.getState().queue).toHaveLength(0);
    expect(signaling().map(([cmd]) => cmd)).toEqual(["sip_make_direct_call"]);
  });

  it("cannot silently bypass a provider for a number, emergency address or additional call", async () => {
    useAppStore.getState().setDirectSipEnabled(true);
    for (const uri of ["1001", "sip:911@example.org", "sip:alice:secret@elsewhere.invalid"]) {
      await expect(placeCall({ ...destination, uri }, { direct: true })).rejects.toThrow("dialer.directUnavailable");
    }
    const id = await placeCall(destination);
    useAppStore.getState().updateCall(id, { state: "connected" });
    await expect(placeCall(destination, { direct: true })).rejects.toThrow("dialer.directUnavailable");
    expect(useAppStore.getState().activeCall).toMatchObject({ id, held: false });
    expect(signaling().map(([cmd]) => cmd)).toEqual(["sip_make_call"]);
  });

  it("does not retry through the provider or leave a live call after connection failure", async () => {
    useAppStore.setState({ directSipEnabled: true, accounts: [], activeAccountId: null });
    invoke.mockRejectedValueOnce("connect failed");
    await expect(placeCall({ ...destination, accountId: "direct" }, { direct: true })).rejects.toBe("connect failed");
    expect(signaling()).toEqual([["sip_make_direct_call", {
      uri: destination.uri, callId: expect.any(String), identity: null,
    }]]);
    expect(useAppStore.getState().activeCalls).toHaveLength(0);
  });
});
