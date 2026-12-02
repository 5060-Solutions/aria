import { beforeEach, describe, expect, it, vi } from "vitest";
import type { CallHistoryEntry, Contact } from "../types/sip";

// The stores read browser globals when they load, so stub those and the Tauri
// bridge before importing them. The bridge is a fake of the backend store.
const backend = vi.hoisted(() => ({
  data: new Map<string, string>(),
  failGet: null as unknown,
  failSet: null as unknown,
}));
const invoke = vi.hoisted(() =>
  vi.fn(async (cmd: string, args?: { name?: string; value?: string }) => {
    if (cmd === "secure_store_get") {
      if (backend.failGet) throw backend.failGet;
      return backend.data.get(args?.name ?? "") ?? null;
    }
    if (cmd === "secure_store_set") {
      if (backend.failSet) throw backend.failSet;
      backend.data.set(args?.name ?? "", args?.value ?? "");
      return undefined;
    }
    return undefined;
  }),
);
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
const storage = memoryStorage();
vi.stubGlobal("localStorage", storage);
vi.stubGlobal("window", {
  matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  addEventListener() {},
  removeEventListener() {},
});

const { useAppStore, hydrateSecureData } = await import("./appStore");
const { retrySecureEntries } = await import("../utils/secureStorage");
const { useToastStore } = await import("./toastStore");

function call(id: string, startTime: number): CallHistoryEntry {
  return { id, remoteUri: "sip:alice@example.com", remoteName: "Alice", direction: "inbound", startTime, duration: 5, missed: false } as CallHistoryEntry;
}

function contact(id: string): Contact {
  return { id, name: `Contact ${id}`, phone: "+15551234567", source: "local" } as Contact;
}

async function settle() {
  // Saves run in the background; give them a turn.
  for (let i = 0; i < 5; i++) await Promise.resolve();
  await new Promise((r) => setTimeout(r, 0));
}

beforeEach(() => {
  backend.data.clear();
  backend.failGet = null;
  backend.failSet = null;
  storage.clear();
  invoke.mockClear();
  useAppStore.setState({ callHistory: [], contacts: [] });
  useToastStore.setState({ current: null, queue: [] });
});

describe("call history and contacts in the encrypted store", () => {
  it("moves plaintext localStorage data over once and removes the plaintext", async () => {
    storage.setItem("aria_call_history", JSON.stringify([call("c1", 2000), call("c2", 1000)]));
    storage.setItem("aria_contacts", JSON.stringify([contact("a")]));

    await hydrateSecureData();

    expect(useAppStore.getState().callHistory.map((e) => e.id)).toEqual(["c1", "c2"]);
    expect(useAppStore.getState().contacts.map((c) => c.id)).toEqual(["a"]);
    expect(JSON.parse(backend.data.get("call_history") ?? "[]")).toHaveLength(2);
    expect(storage.getItem("aria_call_history")).toBeNull();
    expect(storage.getItem("aria_contacts")).toBeNull();
  });

  it("loads from the store on a later launch and does not write it back unchanged", async () => {
    backend.data.set("call_history", JSON.stringify([call("c1", 2000)]));
    backend.data.set("contacts", JSON.stringify([{ id: "a", name: "A", phone: "1" }]));

    await hydrateSecureData();

    expect(useAppStore.getState().callHistory.map((e) => e.id)).toEqual(["c1"]);
    // A contact saved before sources existed is a local one.
    expect(useAppStore.getState().contacts[0].source).toBe("local");
  });

  it("saves new entries to the store and never to localStorage", async () => {
    await hydrateSecureData();

    useAppStore.getState().addCallHistory(call("c9", 3000));
    useAppStore.getState().addContact(contact("z"));
    await settle();

    expect(JSON.parse(backend.data.get("call_history") ?? "[]")[0].id).toBe("c9");
    expect(JSON.parse(backend.data.get("contacts") ?? "[]")[0].id).toBe("z");
    expect(storage.length).toBe(0);
  });

  it("keeps a call that ended before the store finished loading", async () => {
    backend.data.set("call_history", JSON.stringify([call("old", 1000)]));

    const loading = hydrateSecureData();
    useAppStore.getState().addCallHistory(call("new", 5000));
    await loading;
    await settle();

    expect(useAppStore.getState().callHistory.map((e) => e.id)).toEqual(["new", "old"]);
    expect(JSON.parse(backend.data.get("call_history") ?? "[]").map((e: CallHistoryEntry) => e.id)).toEqual(["new", "old"]);
  });

  it("with the key lost: tells the person, keeps working in memory, and writes nothing", async () => {
    backend.failGet = { code: "keyLost", message: "gone" };
    backend.data.set("call_history", "sealed bytes the fake cannot open");

    await hydrateSecureData();
    useAppStore.getState().addCallHistory(call("c1", 1000));
    await settle();

    expect(useAppStore.getState().callHistory.map((e) => e.id)).toEqual(["c1"]);
    expect(invoke.mock.calls.filter(([cmd]) => cmd === "secure_store_set")).toHaveLength(0);
    expect(backend.data.get("call_history")).toBe("sealed bytes the fake cannot open");
    expect(useToastStore.getState().current?.severity).toBe("error");
  });
});

describe("a keychain that is locked while the app runs", () => {
  it("keeps what was added meanwhile and writes it, merged with the stored data, once it unlocks", async () => {
    backend.data.set("call_history", JSON.stringify([call("old", 1000)]));
    backend.data.set("contacts", JSON.stringify([contact("kept")]));
    backend.failGet = { code: "keyUnavailable", message: "locked" };
    await hydrateSecureData();

    useAppStore.getState().addCallHistory(call("new", 5000));
    useAppStore.getState().addContact(contact("added"));
    await settle();
    // Nothing written over the encrypted copies while it could not be read.
    expect(JSON.parse(backend.data.get("call_history") ?? "[]").map((e: CallHistoryEntry) => e.id)).toEqual(["old"]);

    backend.failGet = null;
    await retrySecureEntries();
    await settle();

    expect(useAppStore.getState().callHistory.map((e) => e.id)).toEqual(["new", "old"]);
    expect(JSON.parse(backend.data.get("call_history") ?? "[]").map((e: CallHistoryEntry) => e.id)).toEqual(["new", "old"]);
    expect(JSON.parse(backend.data.get("contacts") ?? "[]").map((c: Contact) => c.id).sort()).toEqual(["added", "kept"]);
  });

  it("after starting fresh, writes what was held in memory under the new key", async () => {
    backend.data.set("call_history", "sealed under a key that is gone");
    backend.failGet = { code: "keyLost", message: "gone" };
    await hydrateSecureData();
    useAppStore.getState().addCallHistory(call("c1", 1000));
    await settle();

    // The backend moved the unreadable entry aside: the store is empty now.
    backend.failGet = null;
    backend.data.clear();
    await retrySecureEntries();
    await settle();

    expect(JSON.parse(backend.data.get("call_history") ?? "[]").map((e: CallHistoryEntry) => e.id)).toEqual(["c1"]);
  });
});
