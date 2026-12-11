import { useEffect, useMemo } from "react";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../stores/appStore";
import { photoKey, useDirectoryStore, type AccountDirectory } from "../stores/directoryStore";
import { mailboxFor, type Mailbox } from "../utils/voicemail";
import type { DirectoryPerson, PhotoSize } from "../utils/directory";

const EMPTY: DirectoryPerson[] = [];

/** An account's PBX mailbox (the active account's when not given), stable while its fields are. */
export function useActiveMailbox(accountId?: string | null): Mailbox | null {
  const account = useAppStore((s) => s.accounts.find((a) => a.id === (accountId ?? s.activeAccountId)));
  // By value: the account object is replaced whenever its registration state
  // changes, and that must not refetch.
  const json = JSON.stringify(mailboxFor(account));
  return useMemo<Mailbox | null>(() => JSON.parse(json) as Mailbox | null, [json]);
}

/**
 * Keeps the company directories current: every enabled account with a PBX
 * API is loaded (cached copy, then the PBX) so a call on any of them gets
 * its name; the active account, whose event stream is open, is asked again
 * whenever that stream (re)connects and on its `directory.changed` event.
 */
export function useDirectory(): void {
  const mailbox = useActiveMailbox();
  const load = useDirectoryStore((s) => s.load);
  const refresh = useDirectoryStore((s) => s.refresh);
  const othersJson = useAppStore((s) =>
    JSON.stringify(
      s.accounts
        .filter((a) => a.enabled && a.id !== s.activeAccountId)
        .map((a) => mailboxFor(a))
        .filter((m): m is Mailbox => m !== null),
    ),
  );

  useEffect(() => {
    for (const other of JSON.parse(othersJson) as Mailbox[]) void load(other);
  }, [othersJson, load]);

  useEffect(() => {
    if (!mailbox) return;
    const accountId = mailbox.accountId;
    void load(mailbox);
    const unlisten = [
      listen<{ accountId: string }>("pbx-directory-changed", (e) => {
        if (e.payload.accountId === accountId) void refresh(mailbox);
      }),
      // The stream is opened by useMessaging; each time it comes up, anything
      // missed while it was down is fetched.
      listen<{ accountId: string; live: boolean }>("messaging-live", (e) => {
        if (e.payload.accountId === accountId && e.payload.live) void refresh(mailbox);
      }),
    ];
    return () => unlisten.forEach((p) => void p.then((fn) => fn()));
  }, [mailbox, load, refresh]);
}

/** The directory of an account (the active one when not given). */
export function useAccountDirectory(accountId?: string | null): AccountDirectory | undefined {
  const active = useAppStore((s) => s.activeAccountId);
  const id = accountId ?? active;
  return useDirectoryStore((s) => (id ? s.byAccount[id] : undefined));
}

/** The people of an account's directory; empty while it is not loaded. */
export function useDirectoryPeople(accountId?: string | null): DirectoryPerson[] {
  return useAccountDirectory(accountId)?.people ?? EMPTY;
}

/**
 * The object URL of a person's photo in an account's directory (the active
 * account's when not given), fetched on first use; null while loading or
 * when there is none.
 */
export function useDirectoryPhoto(
  person: DirectoryPerson | null | undefined,
  size: PhotoSize,
  accountId?: string | null,
): string | null {
  const mailbox = useActiveMailbox(accountId);
  const loadPhoto = useDirectoryStore((s) => s.loadPhoto);
  const key = mailbox && person?.photo ? photoKey(mailbox.accountId, person, size) : null;
  const url = useDirectoryStore((s) => (key ? (s.photos[key] ?? null) : null));
  useEffect(() => {
    if (mailbox && person?.photo && key) void loadPhoto(mailbox, person, size);
  }, [mailbox, person, size, key, loadPhoto]);
  return url;
}
