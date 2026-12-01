import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useErgonomicsStore } from "../stores/ergonomicsStore";
import { meRequest } from "../stores/callMoveStore";
import { useMoveMailbox } from "./useCallMove";
import {
  NOT_OWNED,
  OWNERSHIP_PREFIX,
  createSerialRunner,
  syncDnd,
  type DndOwnership,
  type DndSyncDeps,
  type DndSyncState,
} from "../utils/focusDnd";
import { askFocusAccess, readOsFocus, turnedOn } from "../utils/focusOs";
import { log } from "../utils/log";
import type { Mailbox } from "../utils/voicemail";

/** How often the OS Focus is read while the setting is on. */
export const FOCUS_POLL_MS = 30_000;

/**
 * The ownership record is kept per account in localStorage, so a restart
 * during Focus still gives the flag back, and a record made on one account
 * is never restored on another. The key is built by `ownershipKey`.
 */
export const FOCUS_OWNED_KEY = OWNERSHIP_PREFIX;

/** Records are only ever written by `syncDnd` (see `utils/focusDnd.ts`). */
const storedOwnership: DndOwnership = {
  load(key) {
    try {
      const raw = localStorage.getItem(key);
      if (!raw) return NOT_OWNED;
      const v = JSON.parse(raw) as Partial<DndSyncState>;
      return v.owned === true ? { owned: true, restoreTo: v.restoreTo === true } : NOT_OWNED;
    } catch {
      return NOT_OWNED;
    }
  },
  save(key, state) {
    try {
      if (state.owned) localStorage.setItem(key, JSON.stringify(state));
      else localStorage.removeItem(key);
    } catch {
      // The state still holds for this session.
    }
  },
};

let extensionId: { key: string; id: string } | null = null;

/** The signed-in extension's id, cached for this mailbox. */
async function extensionFor(mailbox: Mailbox): Promise<string> {
  const key = `${mailbox.accountId}|${mailbox.extension}|${mailbox.domain}`;
  if (extensionId?.key === key) return extensionId.id;
  const id = await invoke<string>("pbx_me_extension_id", { mailbox });
  extensionId = { key, id };
  return id;
}

const pbxDeps: Pick<DndSyncDeps, "readPbxDnd" | "writePbxDnd"> = {
  async readPbxDnd(mailbox) {
    try {
      const id = await extensionFor(mailbox);
      const features = await meRequest<{ do_not_disturb?: unknown }>(
        mailbox,
        "GET",
        `/extensions/${id}/features`,
      );
      return typeof features?.do_not_disturb === "boolean" ? features.do_not_disturb : null;
    } catch (e) {
      log.warn("[focus] could not read Do Not Disturb:", e);
      return null;
    }
  },
  async writePbxDnd(mailbox, value) {
    const id = await extensionFor(mailbox);
    await meRequest(mailbox, "PUT", `/extensions/${id}/features`, { do_not_disturb: value });
  },
};

/**
 * Every sync runs through one queue, so a sync started by an effect that has
 * since been torn down still finishes and saves its record, and the next sync
 * reads that record rather than a stale one.
 */
const runSerially = createSerialRunner();

/**
 * Mirrors the OS Focus to the account's Do Not Disturb while the setting is on,
 * and gives the flag back when Focus ends or the setting is turned off. Checks
 * on mount, every FOCUS_POLL_MS, and when the window is shown. Off by default.
 */
export function useFocusDnd(): void {
  const enabled = useErgonomicsStore((s) => s.focusDnd);
  const mailbox = useMoveMailbox();
  // Bumped when the permission prompt is answered, so the sync runs again
  // with the answer.
  const [accessAnswered, setAccessAnswered] = useState(0);
  const wasEnabled = useRef(enabled);

  // The permission prompt is asked for only when the person turns the setting
  // on, and never inside the sync queue: it can wait minutes for an answer,
  // and turning the setting off must not wait behind it.
  useEffect(() => {
    const was = wasEnabled.current;
    wasEnabled.current = enabled;
    if (!turnedOn(was, enabled)) return;
    let live = true;
    void askFocusAccess().then(() => {
      if (live) setAccessAnswered((n) => n + 1);
    });
    return () => {
      live = false;
    };
  }, [enabled]);

  useEffect(() => {
    // Without an account the change cannot be sent, and no record can be
    // keyed. The record waits for the account to come back.
    if (!mailbox) return;
    const account: Mailbox = mailbox;

    const sync = () =>
      runSerially(() =>
        syncDnd({
          mailbox: account,
          enabled,
          deps: {
            ownership: storedOwnership,
            // syncDnd reads Focus only while the setting is on. This only
            // reads: it never shows the permission prompt.
            readFocus: readOsFocus,
            ...pbxDeps,
          },
        }).catch((e) => log.warn("[focus] Do Not Disturb sync failed:", e)),
      );

    void sync();
    const timer = enabled ? setInterval(() => void sync(), FOCUS_POLL_MS) : undefined;
    const onShown = () => {
      if (document.visibilityState !== "hidden") void sync();
    };
    document.addEventListener("visibilitychange", onShown);
    return () => {
      if (timer) clearInterval(timer);
      document.removeEventListener("visibilitychange", onShown);
    };
  }, [enabled, mailbox, accessAnswered]);
}
