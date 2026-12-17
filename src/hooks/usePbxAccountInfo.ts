import { useEffect, useMemo } from "react";
import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import { useAppStore } from "../stores/appStore";
import { useMessagingStore } from "../stores/messagingStore";
import { useVoicemailStore } from "../stores/voicemailStore";
import { log } from "../utils/log";
import { ensureBound } from "../utils/pbxBinding";
import { mailboxFor, type Mailbox } from "../utils/voicemail";
import { sameMailbox, type PbxAccountInfo } from "../utils/pbxServices";

function withoutAccount<T>(data: Record<string, T>, id: string): Record<string, T> {
  return Object.fromEntries(Object.entries(data).filter(([key]) => key !== id));
}

type Current = { mailbox: Mailbox; info: PbxAccountInfo | null };
const useProfile = create<{ current: Current | null }>(() => ({ current: null }));

/** Read the country and service flags in one /me request. The PBX still
 * authorizes every operation. Keep all access hints in memory, per binding. */
export function usePbxAccountInfo(): void {
  const account = useAppStore((s) => s.accounts.find((a) => a.id === s.activeAccountId));
  const setPbxCountry = useAppStore((s) => s.setPbxCountry);
  const key = JSON.stringify(account?.enabled ? mailboxFor(account) : null);
  const mailbox = useMemo<Mailbox | null>(() => JSON.parse(key) as Mailbox | null, [key]);

  useEffect(() => {
    if (!mailbox) {
      useProfile.setState({ current: null });
      return;
    }
    let cancelled = false;
    let pending = false;
    let last = 0;
    const refresh = async () => {
      if (pending || (last && Date.now() - last < 30_000)) return;
      pending = true;
      last = Date.now();
      try {
        await ensureBound(mailbox);
        if (cancelled) return;
        const info = await invoke<PbxAccountInfo | null>("pbx_account_info", { mailbox });
        if (cancelled) return;
        if (info?.country) setPbxCountry(info.country);
        useProfile.setState({ current: { mailbox, info } });
        // Discard cached lists if the same account ID now belongs to a
        // different mailbox, or if the user lost access. Clear a stale
        // no-mailbox result when the PBX confirms a new box.
        const id = mailbox.accountId;
        const inbox = useVoicemailStore.getState().byAccount[id];
        if (inbox && (!sameMailbox(inbox.mailbox, mailbox) || info?.visualVoicemail === false ||
            (info?.visualVoicemail && inbox.error?.kind === "noMailbox"))) {
          useVoicemailStore.setState((s) => ({ byAccount: withoutAccount(s.byAccount, id) }));
        }
        const messages = useMessagingStore.getState().byAccount[id];
        if (messages && (!sameMailbox(messages.mailbox, mailbox) || info?.messaging === false)) {
          useMessagingStore.setState((s) => ({ byAccount: withoutAccount(s.byAccount, id) }));
        }
      } catch (error) {
        if (cancelled) return;
        const previous = useProfile.getState().current;
        if (!sameMailbox(previous?.mailbox, mailbox)) {
          useProfile.setState({ current: { mailbox, info: null } });
        }
        log.info("[calling] Account services could not be checked", error);
      } finally {
        pending = false;
      }
    };
    const onFocus = () => void refresh();
    void refresh();
    window.addEventListener("focus", onFocus);
    window.addEventListener("online", onFocus);
    return () => {
      cancelled = true;
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("online", onFocus);
    };
  }, [mailbox, setPbxCountry]);
}

export function useAccountServices() {
  const account = useAppStore((s) => s.accounts.find((a) => a.id === s.activeAccountId));
  const current = useProfile((s) => s.current);
  const entry = useVoicemailStore((s) => account ? s.byAccount[account.id] : undefined);
  const mailbox = account?.enabled ? mailboxFor(account) : null;
  const matches = sameMailbox(current?.mailbox, mailbox);
  const info = matches ? current?.info : null;
  const pending = !!mailbox && !matches;
  const noBox = sameMailbox(entry?.mailbox, mailbox) && entry?.error?.kind === "noMailbox";
  const voicemail = !!account?.enabled && !pending && !noBox && info?.voicemail !== false;
  return {
    pending,
    voicemail,
    visualVoicemail: voicemail && !!mailbox && info?.visualVoicemail !== false,
    messaging: !!mailbox && !pending && info?.messaging !== false,
  };
}
