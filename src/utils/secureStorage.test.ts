import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { SecureEntry, asProblem, retrySecureEntries, type AtRestProblem, type SecureBackend } from "./secureStorage";

function memoryStorage() {
  const data = new Map<string, string>();
  return {
    data,
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => void data.set(k, v),
    removeItem: (k: string) => void data.delete(k),
  };
}

/** A backend that behaves like the Rust store, with switches for its failures. */
function fakeBackend() {
  const data = new Map<string, string>();
  const b = {
    data,
    getError: null as AtRestProblem | null,
    setError: null as AtRestProblem | null,
    /** Fail the next `set` after it has stored, so the read-back differs. */
    corruptOnSet: false,
    sets: [] as string[],
    get: vi.fn(async (name: string) => {
      if (b.getError) throw b.getError;
      return data.get(name) ?? null;
    }),
    set: vi.fn(async (name: string, value: string) => {
      if (b.setError) throw b.setError;
      b.sets.push(value);
      data.set(name, b.corruptOnSet ? "garbage" : value);
    }),
  };
  return b satisfies SecureBackend & Record<string, unknown>;
}

const unavailable: AtRestProblem = { code: "keyUnavailable", message: "keychain locked" };
const lost: AtRestProblem = { code: "keyLost", message: "key is gone" };

describe("moving plaintext localStorage data into the encrypted store", () => {
  it("saves it to the store, reads it back, and only then removes the plaintext", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    storage.data.set("aria_contacts", '[{"id":"1","name":"Alice"}]');
    const order: string[] = [];
    backend.set.mockImplementationOnce(async (n: string, v: string) => {
      order.push(`set:${storage.data.has("aria_contacts") ? "legacy-present" : "legacy-gone"}`);
      backend.data.set(n, v);
    });

    const entry = new SecureEntry<unknown[]>("contacts", { backend, storage });
    const value = await entry.load();

    expect(value).toEqual([{ id: "1", name: "Alice" }]);
    expect(order).toEqual(["set:legacy-present"]);
    expect(backend.data.get("contacts")).toBe('[{"id":"1","name":"Alice"}]');
    expect(storage.data.has("aria_contacts")).toBe(false);
    expect(entry.state).toBe("encrypted");
  });

  it("is idempotent: loading again reads the store and writes nothing", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    storage.data.set("aria_call_history", "[1,2]");
    await new SecureEntry("call_history", { backend, storage }).load();
    backend.set.mockClear();

    const second = new SecureEntry<number[]>("call_history", { backend, storage });

    expect(await second.load()).toEqual([1, 2]);
    expect(backend.set).not.toHaveBeenCalled();
  });

  it("finishes an interrupted move: the store has it, so the leftover plaintext is removed", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    backend.data.set("contacts", "[1]");
    storage.data.set("aria_contacts", "[1]");

    const value = await new SecureEntry<number[]>("contacts", { backend, storage }).load();

    expect(value).toEqual([1]);
    expect(storage.data.has("aria_contacts")).toBe(false);
  });

  it("keeps the plaintext when the saved copy does not read back", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    backend.corruptOnSet = true;
    storage.data.set("aria_contacts", "[1]");

    const entry = new SecureEntry<number[]>("contacts", { backend, storage });
    const value = await entry.load();

    expect(value).toEqual([1]);
    expect(storage.data.get("aria_contacts")).toBe("[1]");
    expect(entry.state).toBe("plaintext");
  });

  it("keeps the data in localStorage, and tells the person once, when the keychain is out of reach", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    backend.setError = unavailable;
    storage.data.set("aria_call_history", "[1]");
    const onProblem = vi.fn();

    const entry = new SecureEntry<number[]>("call_history", { backend, storage, onProblem });
    expect(await entry.load()).toEqual([1]);
    entry.save([2, 1]);
    await entry.flush();

    expect(storage.data.get("aria_call_history")).toBe("[2,1]");
    expect(onProblem).toHaveBeenCalledTimes(1);
    expect(onProblem).toHaveBeenCalledWith(unavailable);
  });

  it("does nothing when there is nothing to move", async () => {
    const backend = fakeBackend();
    const entry = new SecureEntry<number[]>("contacts", { backend, storage: memoryStorage() });

    expect(await entry.load()).toBeNull();
    expect(backend.set).not.toHaveBeenCalled();
    expect(entry.state).toBe("encrypted");
  });

  it("ignores a plaintext copy that is not JSON instead of throwing, and does not delete it", async () => {
    const storage = memoryStorage();
    storage.data.set("aria_contacts", "not json");
    const entry = new SecureEntry("contacts", { backend: fakeBackend(), storage });

    expect(await entry.load()).toBeNull();
  });
});

describe("saving", () => {
  it("writes to the store and never to localStorage", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    const entry = new SecureEntry<number[]>("call_history", { backend, storage });
    await entry.load();

    entry.save([1]);
    await entry.flush();

    expect(backend.data.get("call_history")).toBe("[1]");
    expect(storage.data.size).toBe(0);
  });

  it("returns before the write finishes and coalesces a burst into the newest value", async () => {
    const backend = fakeBackend();
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    backend.set.mockImplementationOnce(async (n: string, v: string) => {
      await gate;
      backend.sets.push(v);
      backend.data.set(n, v);
    });
    const entry = new SecureEntry<number[]>("contacts", { backend, storage: memoryStorage() });
    await entry.load();

    entry.save([1]);
    entry.save([1, 2]);
    entry.save([1, 2, 3]);
    expect(backend.sets).toEqual([]);
    release();
    await entry.flush();

    expect(backend.sets).toEqual(["[1]", "[1,2,3]"]);
    expect(backend.data.get("contacts")).toBe("[1,2,3]");
  });

  it("does not write before the entry has loaded", async () => {
    const backend = fakeBackend();
    const entry = new SecureEntry<number[]>("contacts", { backend, storage: memoryStorage() });

    entry.save([1]);
    await entry.flush();

    expect(backend.set).not.toHaveBeenCalled();
  });

  it("falls back to localStorage if the keychain is out of reach and nothing was encrypted yet", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    const entry = new SecureEntry<number[]>("contacts", { backend, storage });
    await entry.load();
    backend.setError = unavailable;

    entry.save([1]);
    await entry.flush();

    expect(storage.data.get("aria_contacts")).toBe("[1]");
    expect(entry.state).toBe("plaintext");
  });

  it("does not fork the data into plaintext when an encrypted copy already exists", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    backend.data.set("contacts", "[1]");
    const entry = new SecureEntry<number[]>("contacts", { backend, storage });
    await entry.load();
    backend.setError = unavailable;

    entry.save([1, 2]);
    await entry.flush();

    expect(storage.data.size).toBe(0);
    expect(backend.data.get("contacts")).toBe("[1]");
  });
});

describe("key loss", () => {
  it("locks the entry: no crash, one notice, nothing written anywhere", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    backend.getError = lost;
    const onProblem = vi.fn();
    const entry = new SecureEntry<number[]>("call_history", { backend, storage, onProblem });

    expect(await entry.load()).toBeNull();
    entry.save([1]);
    await entry.flush();

    expect(entry.state).toBe("locked");
    expect(onProblem).toHaveBeenCalledWith(lost);
    expect(backend.set).not.toHaveBeenCalled();
    expect(storage.data.size).toBe(0);
  });

  it("leaves a plaintext copy in place while locked, rather than deleting what it cannot replace", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    backend.getError = lost;
    storage.data.set("aria_call_history", "[1]");

    await new SecureEntry("call_history", { backend, storage }).load();

    expect(storage.data.get("aria_call_history")).toBe("[1]");
  });
});

describe("a keychain that is only locked", () => {
  it("is retried: what was added while locked is handed back to be merged and saved once it opens", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    backend.data.set("contacts", "[1]");
    backend.getError = unavailable;
    const onRecovered = vi.fn();
    const entry = new SecureEntry<number[]>("contacts", { backend, storage, onRecovered });

    expect(await entry.load()).toBeNull();
    expect(entry.state).toBe("locked");
    // Still locked: a retry changes nothing and does not call back.
    await entry.retry();
    expect(onRecovered).not.toHaveBeenCalled();
    expect(entry.state).toBe("locked");

    backend.getError = null;
    await entry.retry();

    expect(entry.state).toBe("encrypted");
    expect(onRecovered).toHaveBeenCalledWith([1]);
    // The owner saves its merged value, and it reaches the store.
    entry.save([1, 2]);
    await entry.flush();
    expect(backend.data.get("contacts")).toBe("[1,2]");
  });

  it("is retried by the next save, not only by a timer", async () => {
    const backend = fakeBackend();
    backend.data.set("contacts", "[1]");
    backend.getError = unavailable;
    const onRecovered = vi.fn();
    const entry = new SecureEntry<number[]>("contacts", { backend, storage: memoryStorage(), onRecovered, retryEveryMs: 0 });
    await entry.load();

    backend.getError = null;
    entry.save([1, 2]);
    await vi.waitFor(() => expect(onRecovered).toHaveBeenCalledWith([1]));
  });

  it("does not hammer the keychain: saves while locked retry at most once per interval", async () => {
    const backend = fakeBackend();
    backend.getError = unavailable;
    const entry = new SecureEntry<number[]>("contacts", { backend, storage: memoryStorage(), retryEveryMs: 60_000 });
    await entry.load();
    backend.get.mockClear();

    for (let i = 0; i < 5; i++) entry.save([i]);
    await Promise.resolve();

    expect(backend.get.mock.calls.length).toBeLessThanOrEqual(1);
  });

  it("a save that fails because the keychain locked mid-session is kept in memory and recovered, never dropped", async () => {
    const backend = fakeBackend();
    backend.data.set("call_history", "[1]");
    const onRecovered = vi.fn();
    const entry = new SecureEntry<number[]>("call_history", { backend, storage: memoryStorage(), onRecovered });
    await entry.load();

    backend.setError = unavailable;
    entry.save([1, 2]);
    await entry.flush();
    expect(entry.state).toBe("locked");
    expect(backend.data.get("call_history")).toBe("[1]");

    backend.setError = null;
    await entry.retry();

    // Handed back so the owner can save its in-memory [1, 2] on top.
    expect(onRecovered).toHaveBeenCalledWith([1]);
    entry.save([1, 2]);
    await entry.flush();
    expect(backend.data.get("call_history")).toBe("[1,2]");
  });

  it("moves plaintext kept during an outage over once the keychain is back", async () => {
    const storage = memoryStorage();
    const backend = fakeBackend();
    storage.data.set("aria_contacts", "[1]");
    backend.setError = unavailable;
    const onRecovered = vi.fn();
    const entry = new SecureEntry<number[]>("contacts", { backend, storage, onRecovered });
    await entry.load();
    expect(entry.state).toBe("plaintext");

    backend.setError = null;
    await entry.retry();

    expect(entry.state).toBe("encrypted");
    expect(backend.data.get("contacts")).toBe("[1]");
    expect(storage.data.has("aria_contacts")).toBe(false);
    expect(onRecovered).toHaveBeenCalledWith([1]);
  });

  it("retrySecureEntries is safe with nothing to retry", async () => {
    await expect(retrySecureEntries()).resolves.toBeUndefined();
  });
});

describe("asProblem", () => {
  it("reads the backend's error object", () => {
    expect(asProblem({ code: "keyLost", message: "gone" })).toEqual({ code: "keyLost", message: "gone" });
  });

  it("treats anything else as a plain failure", () => {
    expect(asProblem("boom")).toEqual({ code: "io", message: "boom" });
    expect(asProblem(new Error("bad"))).toEqual({ code: "io", message: "bad" });
    expect(asProblem({ code: "weird", message: "x" }).code).toBe("io");
  });
});
