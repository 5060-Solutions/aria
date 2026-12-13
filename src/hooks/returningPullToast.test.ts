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
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("../utils/pbxBinding", () => ({ ensureBound: vi.fn(async () => {}) }));
vi.mock("../utils/messageNotification", () => ({ notifyText: vi.fn(async () => {}) }));
vi.mock("../audio/handoffChirp", () => ({ playHandoffChirp: vi.fn() }));
vi.mock("../i18n", () => ({ default: { t: (k: string) => k } }));
vi.mock("i18next", () => ({ default: { t: (k: string) => k } }));

import { showIncomingCall } from "./useSip";
import { useAppStore } from "../stores/appStore";
import { useCallMoveStore } from "../stores/callMoveStore";
import { notifyError, useToastStore } from "../stores/toastStore";
import { parseActiveCalls } from "../utils/callMove";

const mailbox = { accountId: "a", apiUrl: "https://api.example.com", extension: "1001", domain: "t.example" };
const [elsewhere] = parseActiveCalls([
  {
    id: "11111111-1111-4111-8111-111111111111",
    state: "active",
    direction: "inbound",
    remote: { number: "+13035550100", name: "Ann" },
    started_at: "2026-11-25T22:00:00Z",
    device: { registration_id: "r-ios", label: "Aria iOS", user_agent: "", transport: "tls" },
    sip_call_id: "leg-1",
  },
]);

const returning = { callId: "r1", accountId: "a", remoteUri: "sip:+13035550100@pbx", remoteName: null, state: "incoming", direction: "inbound", returning: true } as never;
const ordinary = { callId: "o1", accountId: "a", remoteUri: "sip:+13035550111@pbx", remoteName: null, state: "incoming", direction: "inbound" } as never;

/** The pull is refused by the PBX with `status` a moment after it is placed. */
function pullRefused(status: number, before?: () => void) {
  invoke.mockImplementation(async (cmd: string, args?: unknown) => {
    if (cmd === "sip_pull_call") {
      const { callId } = args as { callId: string };
      setTimeout(() => {
        before?.();
        useCallMoveStore.getState().pullEvent(callId, "ended", status);
      }, 0);
      return callId;
    }
    return undefined;
  });
}

const toasts = () => {
  const s = useToastStore.getState();
  return [s.current, ...s.queue].filter((t) => t !== null).map((t) => t.message);
};

describe("a pull failure next to the call coming back", () => {
  beforeEach(() => {
    invoke.mockReset();
    useAppStore.setState({ activeCalls: [], activeCall: null, callHistory: [], accounts: [] } as never);
    useCallMoveStore.setState({ accountId: "a", calls: [elsewhere], pulling: null, requesting: false, pending: null });
    useToastStore.setState({ current: null, queue: [] });
  });

  it("is taken down when the returning call arrives, which rings on its own", async () => {
    pullRefused(488);
    expect(await useCallMoveStore.getState().moveHere(mailbox, elsewhere)).toBe(false);
    expect(toasts()).toEqual(["callMove.errPullMedia"]);

    showIncomingCall(returning);

    expect(useAppStore.getState().activeCall?.returning).toBe(true);
    expect(useAppStore.getState().activeCall?.state).toBe("incoming");
    expect(toasts()).toEqual([]);
  });

  it("is not shown over a returning call already ringing", async () => {
    // The PBX rings the call back before the pull's refusal is read.
    pullRefused(488, () => showIncomingCall(returning));
    expect(await useCallMoveStore.getState().moveHere(mailbox, elsewhere)).toBe(false);
    expect(useAppStore.getState().activeCall?.returning).toBe(true);
    expect(toasts()).toEqual([]);
  });

  it("is not shown once the returning call was answered either", async () => {
    pullRefused(488, () => {
      showIncomingCall(returning);
      useAppStore.getState().updateCall("r1", { state: "connected", connectTime: Date.now() });
    });
    await useCallMoveStore.getState().moveHere(mailbox, elsewhere);
    expect(toasts()).toEqual([]);
  });

  it("leaves other messages alone, and an ordinary call does not take a pull failure down", async () => {
    notifyError("errors.transferFailed");
    pullRefused(403);
    await useCallMoveStore.getState().moveHere(mailbox, elsewhere);
    expect(toasts()).toEqual(["errors.transferFailed", "callMove.errPullForbidden"]);

    showIncomingCall(ordinary);
    expect(toasts()).toEqual(["errors.transferFailed", "callMove.errPullForbidden"]);

    useAppStore.setState({ activeCalls: [], activeCall: null } as never);
    showIncomingCall(returning);
    expect(toasts()).toEqual(["errors.transferFailed"]);
  });
});
