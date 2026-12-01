import { useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useErgonomicsStore } from "../stores/ergonomicsStore";
import { meRequest } from "../stores/callMoveStore";
import { useMoveMailbox } from "./useCallMove";
import { nextDndStep, NOT_OWNED, type DndSyncState, type FocusState } from "../utils/focusDnd";
import { log } from "../utils/log";
import type { Mailbox } from "../utils/voicemail";

/** How often the OS Focus is read while the setting is on. */
export const FOCUS_POLL_MS = 30_000;

/**
 * Remembered across restarts: if the app quits while it owns the account's
 * Do Not Disturb, the next start must still give it back.
 */
export const FOCUS_OWNED_KEY = "aria_focus_dnd_owned";

function readOwned(): DndSyncState {
  try {
    const raw = localStorage.getItem(FOCUS_OWNED_KEY);
    if (!raw) return NOT_OWNED;
    const v = JSON.parse(raw) as Partial<DndSyncState>;
    return v.owned === true ? { owned: true, restoreTo: v.restoreTo === true } : NOT_OWNED;
  } catch {
    return NOT_OWNED;
  }
}

function writeOwned(state: DndSyncState): void {
  try {
    if (state.owned) localStorage.setItem(FOCUS_OWNED_KEY, JSON.stringify(state));
    else localStorage.removeItem(FOCUS_OWNED_KEY);
  } catch {
    // The state still holds for this session.
  }
}

let extensionId: { key: string; id: string } | null = null;

/** The signed-in extension's id, cached for this mailbox. */
async function extensionFor(mailbox: Mailbox): Promise<string> {
  const key = `${mailbox.accountId}|${mailbox.extension}|${mailbox.domain}`;
  if (extensionId?.key === key) return extensionId.id;
  const id = await invoke<string>("pbx_me_extension_id", { mailbox });
  extensionId = { key, id };
  return id;
}

async function readDnd(mailbox: Mailbox): Promise<boolean | null> {
  const id = await extensionFor(mailbox);
  const features = await meRequest<{ do_not_disturb?: unknown }>(
    mailbox,
    "GET",
    `/extensions/${id}/features`,
  );
  return typeof features?.do_not_disturb === "boolean" ? features.do_not_disturb : null;
}

async function writeDnd(mailbox: Mailbox, value: boolean): Promise<void> {
  const id = await extensionFor(mailbox);
  await meRequest(mailbox, "PUT", `/extensions/${id}/features`, { do_not_disturb: value });
}

/**
 * Mirrors the OS Focus to the account's Do Not Disturb while the setting is on,
 * and gives the flag back when Focus ends or the setting is turned off. Checks
 * on mount, every FOCUS_POLL_MS, and when the window is shown. Off by default.
 */
export function useFocusDnd(): void {
  const enabled = useErgonomicsStore((s) => s.focusDnd);
  const mailbox = useMoveMailbox();

  useEffect(() => {
    let cancelled = false;
    let inFlight: Promise<void> | null = null;

    const sync = async () => {
      if (inFlight) return inFlight;
      inFlight = (async () => {
        const prev = readOwned();
        const focus = enabled
          ? await invoke<FocusState>("os_focus_state").catch((): FocusState => "unknown")
          : "unknown";
        // Only read the PBX flag when it can matter.
        let pbxDnd: boolean | null = null;
        if (enabled && mailbox && focus !== "unknown") {
          pbxDnd = await readDnd(mailbox).catch((e) => {
            log.warn("[focus] could not read Do Not Disturb:", e);
            return null;
          });
        }
        const step = nextDndStep(prev, { enabled, focus, pbxDnd });
        // Without a mailbox the change cannot be sent. Keep the state, so the
        // restore happens once the account is back.
        if (step.command) {
          if (!mailbox) return;
          await writeDnd(mailbox, step.command.value);
        }
        if (!cancelled) writeOwned(step.state);
      })()
        .catch((e) => log.warn("[focus] Do Not Disturb sync failed:", e))
        .finally(() => {
          inFlight = null;
        });
      return inFlight;
    };

    void sync();
    const timer = enabled ? setInterval(() => void sync(), FOCUS_POLL_MS) : undefined;
    const onShown = () => {
      if (document.visibilityState !== "hidden") void sync();
    };
    document.addEventListener("visibilitychange", onShown);
    return () => {
      cancelled = true;
      if (timer) clearInterval(timer);
      document.removeEventListener("visibilitychange", onShown);
    };
  }, [enabled, mailbox]);
}
