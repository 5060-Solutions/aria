import { beforeEach, describe, expect, it, vi } from "vitest";
import type { SipAccount } from "../types/sip";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

function memoryStorage(): Storage {
  const data = new Map<string, string>();
  return {
    get length() {
      return data.size;
    },
    clear: () => data.clear(),
    getItem: (k: string) => data.get(k) ?? null,
    key: (i: number) => [...data.keys()][i] ?? null,
    removeItem: (k: string) => void data.delete(k),
    setItem: (k: string, v: string) => void data.set(k, v),
  };
}
vi.stubGlobal("localStorage", memoryStorage());
vi.stubGlobal("window", {
  matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  addEventListener() {},
  removeEventListener() {},
});

const { useAppStore } = await import("../stores/appStore");
const { syncRegistrationStates } = await import("./useSip");

function acct(id: string): SipAccount {
  return {
    id,
    displayName: id,
    username: "1001",
    domain: "pbx.example.com",
    password: "",
    transport: "udp",
    port: 5060,
    enabled: true,
  };
}

describe("syncRegistrationStates", () => {
  beforeEach(() => {
    invoke.mockReset();
    useAppStore.setState({ accounts: [acct("a1"), acct("a2")], accountStates: {} });
  });

  it("puts a chip stuck on Connecting right when the backend is registered", async () => {
    useAppStore.getState().setAccountRegistrationState("a1", "registering");
    invoke.mockResolvedValueOnce([{ accountId: "a1", state: "registered", error: null }]);
    await syncRegistrationStates();
    expect(invoke).toHaveBeenCalledWith("sip_registration_states");
    expect(useAppStore.getState().accountStates.a1?.registrationState).toBe("registered");
  });

  it("leaves an account the backend does not know yet alone", async () => {
    useAppStore.getState().setAccountRegistrationState("a2", "registering");
    invoke.mockResolvedValueOnce([]);
    await syncRegistrationStates();
    expect(useAppStore.getState().accountStates.a2?.registrationState).toBe("registering");
  });

  it("ignores accounts the store no longer has", async () => {
    invoke.mockResolvedValueOnce([{ accountId: "gone", state: "registered", error: null }]);
    await syncRegistrationStates();
    expect(useAppStore.getState().accountStates.gone).toBeUndefined();
  });

  it("keeps a state that arrived while the backend was answering", async () => {
    useAppStore.getState().setAccountRegistrationState("a1", "reconnecting");
    invoke.mockImplementationOnce(async () => {
      useAppStore.getState().setAccountRegistrationState("a1", "registered");
      return [{ accountId: "a1", state: "reconnecting", error: null }];
    });
    await syncRegistrationStates();
    expect(useAppStore.getState().accountStates.a1?.registrationState).toBe("registered");
  });

  it("carries the backend's error", async () => {
    useAppStore.getState().setAccountRegistrationState("a1", "registered");
    invoke.mockResolvedValueOnce([{ accountId: "a1", state: "error", error: "Registration timed out" }]);
    await syncRegistrationStates();
    const st = useAppStore.getState().accountStates.a1;
    expect(st?.registrationState).toBe("error");
    expect(st?.registrationError).toBe("Registration timed out");
  });
});
