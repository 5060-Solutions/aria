import { invoke } from "@tauri-apps/api/core";

/**
 * Sensitive local data (call history, contacts, which texts were read) lives
 * in an encrypted store in the backend rather than in localStorage, where it
 * sat in plain text beside the webview's other files. The key is held by the OS
 * keychain and never reaches the webview; this module only moves JSON text
 * across IPC.
 *
 * It is also where the data is moved over once: an entry found in the old
 * localStorage key is saved to the store, read back, and only then removed.
 */

export type SecureName = "call_history" | "contacts" | "sms_read";

/** The localStorage key each entry used before it was encrypted. */
export const LEGACY_KEYS: Record<SecureName, string> = {
  call_history: "aria_call_history",
  contacts: "aria_contacts",
  sms_read: "aria_sms_read",
};

export type ProblemCode = "keyUnavailable" | "keyLost" | "corrupt" | "io";

export interface AtRestProblem {
  code: ProblemCode;
  message: string;
}

/** The backend's error, as it arrives from `invoke`; anything else is a plain failure. */
export function asProblem(e: unknown): AtRestProblem {
  if (e && typeof e === "object" && "code" in e && "message" in e) {
    const { code, message } = e as { code: unknown; message: unknown };
    if (code === "keyUnavailable" || code === "keyLost" || code === "corrupt" || code === "io") {
      return { code, message: String(message) };
    }
  }
  return { code: "io", message: e instanceof Error ? e.message : String(e) };
}

export interface SecureBackend {
  get(name: SecureName): Promise<string | null>;
  set(name: SecureName, value: string): Promise<void>;
}

export const ipcBackend: SecureBackend = {
  get: async (name) => (await invoke<string | null>("secure_store_get", { name })) ?? null,
  set: async (name, value) => {
    await invoke("secure_store_set", { name, value });
  },
};

type LegacyStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

/**
 * How an entry is being kept right now.
 *
 * - `pending`: not loaded yet.
 * - `encrypted`: in the backend store. The normal state.
 * - `plaintext`: the keychain could not be used and nothing encrypted exists
 *   yet, so the entry stays in localStorage as it always was rather than being
 *   lost; it moves over the next time the keychain works.
 * - `locked`: an encrypted copy exists that cannot be opened (key missing or
 *   keychain out of reach). Nothing is written, so that copy is never
 *   overwritten and nothing is silently dropped; changes live in memory until
 *   the key is back.
 */
export type SecureMode = "pending" | "encrypted" | "plaintext" | "locked";

export interface SecureEntryOptions<T = unknown> {
  backend?: SecureBackend;
  storage?: LegacyStorage | null;
  /** Told once per entry when it cannot be kept encrypted. */
  onProblem?: (problem: AtRestProblem) => void;
  /**
   * Called when an entry that could not be opened or saved works again (the
   * keychain unlocked, or the person chose to start fresh), with what is now
   * in the store. The owner merges it with what it kept in memory meanwhile
   * and saves the result, so nothing changed while locked is lost.
   */
  onRecovered?: (stored: T | null) => void;
  /** The least time between attempts to recover that a save triggers. */
  retryEveryMs?: number;
}

/** Entries of the app itself (not tests), so one call can retry them all. */
const registry = new Set<{ retry(): Promise<void> }>();

/** Try again every entry that could not be opened or saved. Resolves when done. */
export async function retrySecureEntries(): Promise<void> {
  await Promise.all([...registry].map((e) => e.retry()));
}

function defaultStorage(): LegacyStorage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

/**
 * One value in the encrypted store: loads it (moving the old plaintext over),
 * and saves new values without making the caller wait.
 */
export class SecureEntry<T> {
  private mode: SecureMode = "pending";
  private readonly backend: SecureBackend;
  private readonly storage: LegacyStorage | null;
  private readonly onProblem: (p: AtRestProblem) => void;
  private reported = false;
  private readonly onRecovered: ((stored: T | null) => void) | null;
  private readonly retryEveryMs: number;
  private lastTry = 0;
  private retrying = false;
  /** Whether an encrypted copy exists, so there is something a plaintext fallback would fork from. */
  private hasEncryptedCopy = false;
  private latest: string | null = null;
  private writing: Promise<void> | null = null;

  constructor(
    private readonly name: SecureName,
    opts: SecureEntryOptions<T> = {},
  ) {
    this.backend = opts.backend ?? ipcBackend;
    this.storage = opts.storage === undefined ? defaultStorage() : opts.storage;
    this.onProblem = opts.onProblem ?? (() => {});
    this.onRecovered = opts.onRecovered ?? null;
    this.retryEveryMs = opts.retryEveryMs ?? 5000;
    // Only entries on the real backend: a test's fake one is its own business.
    if (opts.backend === undefined) registry.add(this);
  }

  get state(): SecureMode {
    return this.mode;
  }

  private problem(p: AtRestProblem): void {
    if (this.reported) return;
    this.reported = true;
    this.onProblem(p);
  }

  private legacy(): string | null {
    try {
      return this.storage?.getItem(LEGACY_KEYS[this.name]) ?? null;
    } catch {
      return null;
    }
  }

  private dropLegacy(): void {
    try {
      this.storage?.removeItem(LEGACY_KEYS[this.name]);
    } catch {
      // Nothing more can be done; it is only a leftover copy.
    }
  }

  /** The saved value, or null when there is none (or it cannot be opened). */
  async load(): Promise<T | null> {
    let stored: string | null;
    try {
      stored = await this.backend.get(this.name);
    } catch (e) {
      // The backend only fails a read when an encrypted copy exists, so the
      // problem is the key, and writing around it would fork the data.
      this.mode = "locked";
      this.hasEncryptedCopy = true;
      this.problem(asProblem(e));
      return null;
    }

    const old = this.legacy();
    if (stored !== null) {
      this.mode = "encrypted";
      this.hasEncryptedCopy = true;
      // A leftover from a move that was interrupted after the save and before
      // the removal: the store already has it.
      if (old !== null) this.dropLegacy();
      return parse<T>(stored);
    }
    if (old === null) {
      this.mode = "encrypted";
      return null;
    }

    // Move over: save, read back, then remove. The old copy goes only once the
    // new one is proven readable.
    try {
      await this.backend.set(this.name, old);
      if ((await this.backend.get(this.name)) !== old) throw new Error("the saved copy did not read back");
      this.mode = "encrypted";
      this.hasEncryptedCopy = true;
      this.dropLegacy();
    } catch (e) {
      this.mode = "plaintext";
      this.problem(asProblem(e));
    }
    return parse<T>(old);
  }

  /**
   * Save `value`. Returns at once; saves run one at a time and only the newest
   * waiting value is written, so a burst of changes is one write. Ignored until
   * `load` has settled, and while the entry is locked.
   */
  save(value: T): void {
    if (this.mode === "pending") return;
    if (this.mode === "locked") {
      // Not written: the encrypted copy it cannot open must not be replaced.
      // The owner still has the value in memory and saves it once the entry
      // recovers, so this is the moment to see whether that is possible now.
      this.maybeRetry();
      return;
    }
    this.latest = JSON.stringify(value);
    this.writing ??= this.drain();
  }

  /** Separate so a check after an `await` is not narrowed by what came before it. */
  private isEncrypted(): boolean {
    return this.mode === "encrypted";
  }

  private maybeRetry(): void {
    const now = Date.now();
    if (now - this.lastTry < this.retryEveryMs) return;
    this.lastTry = now;
    void this.retry();
  }

  /**
   * Try again an entry that could not be opened (the keychain was locked, the
   * key was lost and has since been restored or replaced) or that is being
   * kept in plaintext. If it works now, `onRecovered` gets what is stored.
   * A keychain that is merely locked is not a permanent state, so this is
   * called on the next save, when the window regains focus, and by a timer.
   */
  async retry(): Promise<void> {
    if (this.retrying || (this.mode !== "locked" && this.mode !== "plaintext")) return;
    this.retrying = true;
    try {
      const value = await this.load();
      if (this.isEncrypted()) {
        // Worth telling about again if it breaks again later.
        this.reported = false;
        this.onRecovered?.(value);
      }
    } finally {
      this.retrying = false;
    }
  }

  /** Resolves when everything saved so far has been written. For tests. */
  async flush(): Promise<void> {
    while (this.writing) await this.writing;
  }

  private async drain(): Promise<void> {
    try {
      while (this.latest !== null) {
        const next = this.latest;
        this.latest = null;
        await this.write(next);
      }
    } finally {
      this.writing = null;
    }
  }

  private async write(json: string): Promise<void> {
    if (this.mode === "plaintext") {
      try {
        this.storage?.setItem(LEGACY_KEYS[this.name], json);
      } catch {
        // Full or blocked: the in-memory value is still right.
      }
      return;
    }
    try {
      await this.backend.set(this.name, json);
      this.hasEncryptedCopy = true;
    } catch (e) {
      const p = asProblem(e);
      this.problem(p);
      // With nothing encrypted yet there is nothing to fork from, and a keychain
      // that is merely out of reach may be back next launch: keep the data
      // where it always was rather than lose it. Otherwise it stays in memory
      // and is never written beside an encrypted copy it could be mistaken for.
      if (p.code === "keyUnavailable" && !this.hasEncryptedCopy) {
        this.mode = "plaintext";
        await this.write(json);
      } else if (this.hasEncryptedCopy) {
        // Lock the entry. The value is still in the owner's memory, and
        // `retry` reloads and hands it back to be merged and saved once the
        // store can be opened.
        this.mode = "locked";
      }
    }
  }
}

function parse<T>(raw: string): T | null {
  try {
    return JSON.parse(raw) as T;
  } catch {
    return null;
  }
}
