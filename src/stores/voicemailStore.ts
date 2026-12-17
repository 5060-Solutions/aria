import { sameMailbox } from "../utils/pbxServices";
import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import { errorText } from "./toastStore";
import { log } from "../utils/log";
import { ensureBound } from "../utils/pbxBinding";
import { localTranscriptKey } from "../utils/voicemailLocal";
import { isVoicemailError, type Mailbox, type VoicemailError, type VoicemailMessage } from "../utils/voicemail";

export interface MailboxState {
  /** The mailbox these messages came from, so an MWI can refresh it. */
  mailbox: Mailbox;
  messages: VoicemailMessage[];
  loading: boolean;
  /** Stays with an in-flight refresh when a read or delete updates the list. */
  refreshId?: symbol;
  /** The last failure; cleared by a refresh that succeeds. */
  error: VoicemailError | null;
  /** Whether a load has ever finished, so an empty list is not a spinner. */
  loaded: boolean;
}

interface VoicemailStoreState {
  byAccount: Record<string, MailboxState>;
  /**
   * Transcripts made on this device, keyed by `localTranscriptKey` (account and
   * message id), for the messages the user has opened. Only these are
   * searchable: the rest are not read out of the encrypted store just to be
   * searched.
   */
  localTranscripts: Record<string, string>;
  setLocalTranscript: (accountId: string, messageId: string, text: string) => void;
  /** Load (or reload) the mailbox. Errors land in the entry, not a toast. */
  refresh: (mailbox: Mailbox) => Promise<void>;
  /** Mark a message read on the PBX and locally. */
  markRead: (mailbox: Mailbox, messageId: string) => Promise<void>;
  /** Delete a message on the PBX and locally; rejects so the UI can say so. */
  remove: (mailbox: Mailbox, messageId: string) => Promise<void>;
  /** The message's WAV bytes. */
  loadAudio: (mailbox: Mailbox, messageId: string) => Promise<ArrayBuffer>;
  /** The PBX said the message count changed: reload if this mailbox is open. */
  onMwi: (accountId: string) => void;
}

function asVoicemailError(e: unknown): VoicemailError {
  return isVoicemailError(e) ? e : { kind: "network", message: errorText(e) };
}

/**
 * Visual voicemail, per account. Only accounts with a PBX API address
 * (`mailboxFor`) ever get an entry; everyone else keeps the dial-in button.
 */
export const useVoicemailStore = create<VoicemailStoreState>((set, get) => ({
  byAccount: {},
  localTranscripts: {},
  setLocalTranscript: (accountId, messageId, text) =>
    set((s) => ({
      localTranscripts: { ...s.localTranscripts, [localTranscriptKey(accountId, messageId)]: text },
    })),

  refresh: async (mailbox) => {
    const id = mailbox.accountId;
    const cached = get().byAccount[id];
    const refreshId = Symbol();
    const pending: MailboxState = {
      ...(sameMailbox(cached?.mailbox, mailbox) ? cached : { messages: [], error: null, loaded: false }),
      mailbox,
      loading: true,
      refreshId,
    };
    set((s) => ({ byAccount: { ...s.byAccount, [id]: pending } }));
    const finish = (result: Partial<MailboxState>) => set((s) => {
      // Another reload, a lost permission or an account change wins.
      const current = s.byAccount[id];
      if (current?.refreshId !== refreshId) return s;
      const next = { ...current, ...result, loading: false, loaded: true };
      delete next.refreshId;
      if (result.messages && current.messages !== pending.messages) {
        // The server snapshot can predate successful local writes. Preserve
        // those changes while still accepting newly arrived messages.
        const before = new Map(pending.messages.map((m) => [m.id, m]));
        const after = new Map(current.messages.map((m) => [m.id, m]));
        next.messages = result.messages
          .filter((m) => !before.has(m.id) || after.has(m.id))
          .map((m) => before.get(m.id)?.read === false && after.get(m.id)?.read ? { ...m, read: true } : m);
      }
      return { byAccount: { ...s.byAccount, [id]: next } };
    });
    try {
      await ensureBound(mailbox);
      if (get().byAccount[id]?.refreshId !== refreshId) return;
      const messages = await invoke<VoicemailMessage[]>("voicemail_list", { mailbox });
      finish({ messages, error: null });
    } catch (e) {
      const error = asVoicemailError(e);
      log.warn("[voicemail] load failed:", error.kind, error.message);
      finish(error.kind === "noMailbox" ? { messages: [], error } : { error });
    }
  },

  markRead: async (mailbox, messageId) => {
    await invoke("voicemail_mark_read", { mailbox, messageId });
    set((s) => {
      const entry = s.byAccount[mailbox.accountId];
      if (!entry || !sameMailbox(entry.mailbox, mailbox)) return s;
      return {
        byAccount: {
          ...s.byAccount,
          [mailbox.accountId]: {
            ...entry,
            messages: entry.messages.map((m) => (m.id === messageId ? { ...m, read: true } : m)),
          },
        },
      };
    });
  },

  remove: async (mailbox, messageId) => {
    await invoke("voicemail_delete", { mailbox, messageId });
    set((s) => {
      // The deleted message's on-device transcript goes with it, so a later
      // message with the same id cannot inherit it.
      const gone = localTranscriptKey(mailbox.accountId, messageId);
      const localTranscripts = Object.fromEntries(
        Object.entries(s.localTranscripts).filter(([key]) => key !== gone),
      );
      const entry = s.byAccount[mailbox.accountId];
      if (!entry || !sameMailbox(entry.mailbox, mailbox)) return { localTranscripts };
      return {
        localTranscripts,
        byAccount: {
          ...s.byAccount,
          [mailbox.accountId]: { ...entry, messages: entry.messages.filter((m) => m.id !== messageId) },
        },
      };
    });
  },

  loadAudio: async (mailbox, messageId) => {
    return invoke<ArrayBuffer>("voicemail_audio", { mailbox, messageId });
  },

  onMwi: (accountId) => {
    const entry = get().byAccount[accountId];
    if (entry && !entry.loading) void get().refresh(entry.mailbox);
  },
}));
