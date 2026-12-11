import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import { ensureBound } from "../utils/pbxBinding";
import { log } from "../utils/log";
import type { Mailbox } from "../utils/voicemail";
import { photoProblem, type DirectoryPerson, type DirectoryReply, type PhotoSize } from "../utils/directory";

/**
 * - `loading`: nothing known yet for the account.
 * - `ready`: a directory to show (possibly the cached copy while offline).
 * - `unsupported`: the PBX has no directory route; the Company list hides.
 * - `error`: never loaded and the last try failed; hidden too, tried again
 *   on the next connect or change.
 */
export type DirectoryStatus = "loading" | "ready" | "unsupported" | "error";

export interface AccountDirectory {
  status: DirectoryStatus;
  version: string;
  people: DirectoryPerson[];
  ownExtensionId?: string;
}

/** A photo's key: the account, the person, the size and the photo's version. */
export function photoKey(accountId: string, person: Pick<DirectoryPerson, "extension_id" | "photo">, size: PhotoSize): string {
  return `${accountId}|${person.extension_id}|${size}|${person.photo?.etag ?? ""}`;
}

interface DirectoryState {
  byAccount: Record<string, AccountDirectory>;
  /** Object URLs by `photoKey`; null for a photo that is not there. */
  photos: Record<string, string | null>;
  load: (mailbox: Mailbox) => Promise<void>;
  refresh: (mailbox: Mailbox) => Promise<void>;
  loadPhoto: (mailbox: Mailbox, person: DirectoryPerson, size: PhotoSize) => Promise<void>;
  uploadPhoto: (mailbox: Mailbox, file: File) => Promise<void>;
  removePhoto: (mailbox: Mailbox) => Promise<void>;
}

const inFlight = new Map<string, Promise<void>>();
const photoInFlight = new Set<string>();

function applyReply(prev: AccountDirectory | undefined, reply: DirectoryReply): AccountDirectory {
  if (!reply.supported) return { status: "unsupported", version: "", people: [] };
  if (prev?.status === "ready" && prev.version === reply.version && prev.ownExtensionId === reply.ownExtensionId) return prev;
  return { status: "ready", version: reply.version, people: reply.people, ownExtensionId: reply.ownExtensionId };
}

/** Release the object URLs of photos whose version is gone. */
function prunePhotos(photos: Record<string, string | null>, accountId: string, people: ReadonlyArray<DirectoryPerson>) {
  const live = new Set(people.map((p) => `${accountId}|${p.extension_id}|`));
  const etags = new Map(people.map((p) => [p.extension_id, p.photo?.etag ?? ""]));
  const next: Record<string, string | null> = {};
  let changed = false;
  for (const [key, url] of Object.entries(photos)) {
    const [acct, ext, , etag] = key.split("|");
    const keep = acct !== accountId || (live.has(`${acct}|${ext}|`) && etags.get(ext) === etag);
    if (keep) {
      next[key] = url;
    } else {
      changed = true;
      if (url) URL.revokeObjectURL(url);
    }
  }
  return changed ? next : photos;
}

export const useDirectoryStore = create<DirectoryState>()((set, get) => ({
  byAccount: {},
  photos: {},

  load: async (mailbox) => {
    const id = mailbox.accountId;
    if (!get().byAccount[id]) {
      set((s) => ({ byAccount: { ...s.byAccount, [id]: { status: "loading", version: "", people: [] } } }));
      try {
        await ensureBound(mailbox);
        const cached = await invoke<DirectoryReply | null>("directory_cached", { mailbox });
        if (cached && get().byAccount[id]?.status === "loading") {
          set((s) => ({ byAccount: { ...s.byAccount, [id]: applyReply(undefined, cached) } }));
        }
      } catch (e) {
        log.warn("[directory] cached copy unavailable:", e);
      }
    }
    await get().refresh(mailbox);
  },

  refresh: (mailbox) => {
    const id = mailbox.accountId;
    const running = inFlight.get(id);
    if (running) return running;
    const run = (async () => {
      try {
        await ensureBound(mailbox);
        const reply = await invoke<DirectoryReply>("directory_refresh", { mailbox });
        set((s) => {
          const entry = applyReply(s.byAccount[id], reply);
          return {
            byAccount: { ...s.byAccount, [id]: entry },
            photos: prunePhotos(s.photos, id, entry.people),
          };
        });
      } catch (e) {
        // Quietly: the PBX may be down or still without the route. What was
        // shown stays; with nothing shown the Company list stays hidden.
        log.warn("[directory] refresh failed:", e);
        set((s) => {
          const prev = s.byAccount[id];
          if (prev && prev.status !== "loading") return s;
          return { byAccount: { ...s.byAccount, [id]: { status: "error", version: "", people: [] } } };
        });
      } finally {
        inFlight.delete(id);
      }
    })();
    inFlight.set(id, run);
    return run;
  },

  loadPhoto: async (mailbox, person, size) => {
    if (!person.photo) return;
    const key = photoKey(mailbox.accountId, person, size);
    if (key in get().photos || photoInFlight.has(key)) return;
    photoInFlight.add(key);
    try {
      const bytes = await invoke<ArrayBuffer>("directory_photo", {
        mailbox,
        extensionId: person.extension_id,
        size,
      });
      const url = bytes && bytes.byteLength > 0 ? URL.createObjectURL(new Blob([bytes], { type: "image/jpeg" })) : null;
      // The directory may have moved on while this was fetched: a photo for
      // a version it no longer lists is not kept.
      const now = get().byAccount[mailbox.accountId]?.people.find((p) => p.extension_id === person.extension_id);
      if (now && photoKey(mailbox.accountId, now, size) !== key) {
        if (url) URL.revokeObjectURL(url);
        return;
      }
      set((s) => ({ photos: { ...s.photos, [key]: url } }));
    } catch (e) {
      log.warn("[directory] photo unavailable:", e);
    } finally {
      photoInFlight.delete(key);
    }
  },

  uploadPhoto: async (mailbox, file) => {
    const problem = photoProblem(file);
    if (problem) throw new Error(problem);
    await ensureBound(mailbox);
    const bytes = new Uint8Array(await file.arrayBuffer());
    await invoke("me_photo_upload", bytes, {
      headers: { "x-mailbox": JSON.stringify(mailbox), "x-content-type": file.type },
    });
    await get().refresh(mailbox);
  },

  removePhoto: async (mailbox) => {
    await ensureBound(mailbox);
    await invoke("me_photo_remove", { mailbox });
    await get().refresh(mailbox);
  },
}));
