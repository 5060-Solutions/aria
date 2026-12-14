import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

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
vi.mock("@tauri-apps/plugin-notification", () => ({ isPermissionGranted: vi.fn(async () => true), requestPermission: vi.fn() }));
vi.mock("../i18n", () => ({ default: { t: (k: string) => k } }));
vi.mock("i18next", () => ({ default: { t: (k: string) => k } }));

import { declineIfBusy, notifyIfReturning, showIncomingCall, watchRingingNotifications } from "./useSip";
import { dismissCallNotification, ringingNotificationsForTest } from "../utils/callNotification";
import { useAppStore } from "../stores/appStore";
import { useCallMoveStore } from "../stores/callMoveStore";
import type { ActiveCall } from "../types/sip";

const incoming = (over: Record<string, unknown> = {}) =>
  ({ callId: "r1", accountId: "a", remoteUri: "sip:+13035550100@pbx", remoteName: null, state: "incoming", direction: "inbound", ...over }) as never;

const flush = () => new Promise((r) => setTimeout(r, 0));
const sent = (cmd: string) => invoke.mock.calls.filter(([c]) => c === cmd).map(([, a]) => a);

describe("the coming-back notification", () => {
  beforeEach(async () => {
    for (const id of ringingNotificationsForTest()) dismissCallNotification(id);
    await flush();
    invoke.mockClear();
    notifyText.mockClear();
    useAppStore.setState({ activeCalls: [], activeCall: null } as never);
    useCallMoveStore.setState({ pulling: null });
  });

  it("is sent for each returning INVITE, emergency re-rings included, as the call's own", async () => {
    notifyIfReturning(incoming({ returning: true }));
    notifyIfReturning(incoming({ callId: "r2", returning: true }));
    await flush();
    expect(sent("show_call_notification")).toEqual([
      { key: "r1", title: "call.comingBack", body: expect.stringContaining("555") },
      { key: "r2", title: "call.comingBack", body: expect.stringContaining("555") },
    ]);
    expect(notifyText).not.toHaveBeenCalled();
  });

  it("is not sent for an ordinary call", async () => {
    notifyIfReturning(incoming());
    await flush();
    expect(invoke).not.toHaveBeenCalled();
    expect(notifyText).not.toHaveBeenCalled();
  });

  it("is still sent when the returning call is declined because another call is live", () => {
    useAppStore.getState().setActiveCall({
      id: "live", accountId: "a", remoteUri: "sip:1002@x", state: "connected", direction: "outbound",
      startTime: 0, muted: false, held: false, recording: false, hasEarlyMedia: false,
    } as ActiveCall);
    expect(declineIfBusy(incoming({ returning: true }))).toBe(true);
    // Refused at once, so it never rings here: the notice stays as the only
    // word that the call came back, and is not taken away with a ring.
    expect(notifyText).toHaveBeenCalledTimes(1);
    expect(ringingNotificationsForTest()).toEqual([]);
    expect(declineIfBusy(incoming({ callId: "o1" }))).toBe(true);
    expect(notifyText).toHaveBeenCalledTimes(1);
  });
});

describe("the coming-back notification goes once the call stops ringing", () => {
  let stop: () => void;
  beforeEach(async () => {
    for (const id of ringingNotificationsForTest()) dismissCallNotification(id);
    await flush();
    useAppStore.setState({ activeCalls: [], activeCall: null } as never);
    useCallMoveStore.setState({ pulling: null });
    stop = watchRingingNotifications();
    invoke.mockClear();
  });
  afterEach(() => stop());

  const ring = async (callId = "r1") => {
    showIncomingCall(incoming({ callId, returning: true }));
    await flush();
    expect(sent("show_call_notification")).toEqual([expect.objectContaining({ key: callId })]);
    expect(sent("dismiss_call_notification")).toEqual([]);
  };

  it("when it is answered here", async () => {
    await ring();
    useAppStore.getState().updateCall("r1", { state: "connected" });
    await flush();
    expect(sent("dismiss_call_notification")).toEqual([{ key: "r1" }]);
  });

  it("when the caller hangs up, it is missed, or it is declined", async () => {
    await ring();
    useAppStore.getState().updateCall("r1", { state: "ended" });
    await flush();
    expect(sent("dismiss_call_notification")).toEqual([{ key: "r1" }]);
  });

  it("when it is answered elsewhere, moved, or its round ends", async () => {
    await ring();
    useAppStore.getState().removeCall("r1");
    await flush();
    expect(sent("dismiss_call_notification")).toEqual([{ key: "r1" }]);
  });

  it("only once, and not for another call's change", async () => {
    await ring();
    useAppStore.getState().updateCall("r1", { muted: true });
    await flush();
    expect(sent("dismiss_call_notification")).toEqual([]);
    useAppStore.getState().updateCall("r1", { state: "connected" });
    useAppStore.getState().updateCall("r1", { state: "ended" });
    await flush();
    expect(sent("dismiss_call_notification")).toEqual([{ key: "r1" }]);
  });
});
