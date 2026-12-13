import { beforeEach, describe, expect, it, vi } from "vitest";

vi.hoisted(() => {
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: { matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }), addEventListener: () => {}, removeEventListener: () => {} },
  });
  const mem = new Map<string, string>();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: { getItem: (k: string) => mem.get(k) ?? null, setItem: (k: string, v: string) => void mem.set(k, v), removeItem: (k: string) => void mem.delete(k), clear: () => mem.clear() },
  });
});
const invoke = vi.hoisted(() => vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>(async () => undefined));
const notifyText = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("../utils/pbxBinding", () => ({ ensureBound: vi.fn(async () => {}) }));
vi.mock("../utils/messageNotification", () => ({ notifyText }));
vi.mock("../i18n", () => ({ default: { t: (k: string) => k } }));
vi.mock("i18next", () => ({ default: { t: (k: string) => k } }));

import { declineIfBusy, notifyIfReturning } from "./useSip";
import { useAppStore } from "../stores/appStore";
import { useCallMoveStore } from "../stores/callMoveStore";
import type { ActiveCall } from "../types/sip";

const incoming = (over: Record<string, unknown> = {}) =>
  ({ callId: "r1", accountId: "a", remoteUri: "sip:+13035550100@pbx", remoteName: null, state: "incoming", direction: "inbound", ...over }) as never;

describe("the coming-back notification", () => {
  beforeEach(() => {
    notifyText.mockClear();
    useAppStore.setState({ activeCalls: [], activeCall: null } as never);
    useCallMoveStore.setState({ pulling: null });
  });

  it("is sent for each returning INVITE, emergency re-rings included", () => {
    notifyIfReturning(incoming({ returning: true }));
    notifyIfReturning(incoming({ callId: "r2", returning: true }));
    expect(notifyText).toHaveBeenCalledTimes(2);
    expect(notifyText).toHaveBeenLastCalledWith("call.comingBack", expect.stringContaining("555"));
  });

  it("is not sent for an ordinary call", () => {
    notifyIfReturning(incoming());
    expect(notifyText).not.toHaveBeenCalled();
  });

  it("is still sent when the returning call is declined because another call is live", () => {
    useAppStore.getState().setActiveCall({
      id: "live", accountId: "a", remoteUri: "sip:1002@x", state: "connected", direction: "outbound",
      startTime: 0, muted: false, held: false, recording: false, hasEarlyMedia: false,
    } as ActiveCall);
    expect(declineIfBusy(incoming({ returning: true }))).toBe(true);
    expect(notifyText).toHaveBeenCalledTimes(1);
    expect(declineIfBusy(incoming({ callId: "o1" }))).toBe(true);
    expect(notifyText).toHaveBeenCalledTimes(1);
  });
});
