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

import { useAppStore } from "../stores/appStore";
import { FAILED_DISPLAY_MS, finishCall, placeCall } from "./useSip";
import type { SipAccount } from "../types/sip";

const account: SipAccount = {
  id: "account", displayName: "Desk", username: "1001", domain: "acme.invalid",
  password: "private", transport: "udp", port: 5060, enabled: true,
};

describe("an outgoing call the phone system refused", () => {
  beforeEach(() => {
    invoke.mockClear();
    vi.useFakeTimers();
    useAppStore.setState({
      accounts: [account], activeAccountId: account.id, activeCalls: [], activeCall: null, callHistory: [],
    });
  });
  afterEach(() => vi.useRealTimers());

  it("stays on screen with its failure long enough to read, and files it in history", async () => {
    const id = await placeCall({ uri: "sip:99612974118@zoomcrc.com", accountId: account.id });
    finishCall(id, { failure: { status: 484, reason: "Address Incomplete" } });
    const failure = { status: 484, reason: "Address Incomplete" };
    expect(useAppStore.getState().activeCall).toMatchObject({ id, state: "ended", failure });
    expect(useAppStore.getState().callHistory[0]).toMatchObject({ id, failure, missed: false });
    vi.advanceTimersByTime(FAILED_DISPLAY_MS - 100);
    expect(useAppStore.getState().activeCall?.id).toBe(id);
    vi.advanceTimersByTime(200);
    expect(useAppStore.getState().activeCall).toBeNull();
  });

  it("does not mark an ordinary hangup as failed", async () => {
    const id = await placeCall({ uri: "sip:2001@acme.invalid", accountId: account.id });
    finishCall(id);
    expect(useAppStore.getState().activeCall?.failure).toBeUndefined();
    expect(useAppStore.getState().callHistory[0].failure).toBeUndefined();
    vi.advanceTimersByTime(1300);
    expect(useAppStore.getState().activeCall).toBeNull();
  });

  it("does not mark a call that connected first as failed", async () => {
    const id = await placeCall({ uri: "sip:2001@acme.invalid", accountId: account.id });
    useAppStore.getState().updateCall(id, { state: "connected", connectTime: Date.now() });
    finishCall(id, { failure: { status: 503 } });
    expect(useAppStore.getState().callHistory[0].failure).toBeUndefined();
  });
});
