import type { CountryCode } from "libphonenumber-js";
import type { CallHistoryEntry, Contact, SipAccount } from "../types/sip";
import type { AccountMessaging } from "../stores/messagingStore";
import { threadId } from "../stores/messagingStore";
import type { MailboxState } from "../stores/voicemailStore";
import { callerDisplay } from "./callerDisplay";
import { personLabel } from "./messaging";
import { callerLabel } from "./voicemail";
import type { CallSource, SearchSources, ThreadSource, VoicemailSource } from "./search";
import { MAX_CALLS_SCANNED } from "./search";
import { numberFromUri } from "./insights";
import { localTranscriptKey } from "./voicemailLocal";

/** Loaded text of one thread is capped so one long thread cannot dominate the scan. */
const MAX_THREAD_TEXT = 4000;

export interface SourceInputs {
  contacts: ReadonlyArray<Contact>;
  accounts?: ReadonlyArray<Pick<SipAccount, "id" | "domain">>;
  callHistory: ReadonlyArray<CallHistoryEntry>;
  messaging: Record<string, AccountMessaging>;
  voicemail: Record<string, MailboxState>;
  localTranscripts: Record<string, string>;
  defaultCountry: CountryCode;
  unknownCaller: string;
}

/**
 * The palette's sources from what the stores already hold. Nothing is fetched
 * or decrypted here: a call transcript, or a voicemail transcript that was not
 * made or opened on this device, is simply not in the list.
 */
export function searchSourcesFrom(input: SourceInputs): SearchSources {
  const contacts = input.contacts.map((c) => ({
    id: c.id,
    name: c.name,
    phone: c.phone ?? "",
    uri: c.uri,
  }));

  const newest = [...input.callHistory]
    .sort((a, b) => b.startTime - a.startTime)
    .slice(0, MAX_CALLS_SCANNED);
  const calls: CallSource[] = newest.map((entry) => {
    const domain = input.accounts?.find((account) => account.id === entry.accountId)?.domain;
    const who = callerDisplay(entry, input.contacts, input.defaultCountry, input.unknownCaller, [], domain);
    // Search subtitles and the index must respect the same privacy decision as the ring.
    const number = numberFromUri(entry.remoteUri) || (entry.direction === "outbound" ? entry.remoteUri : "");
    return {
      id: entry.id,
      label: who.primary,
      number: who.withheld ? "" : who.secondary ?? number,
      startTime: entry.startTime,
    };
  });

  const threads: ThreadSource[] = [];
  for (const [accountId, account] of Object.entries(input.messaging)) {
    for (const [didId, conversations] of Object.entries(account.conversations)) {
      for (const conv of conversations) {
        const loaded = account.threads[threadId(didId, conv.remote_number)];
        const loadedText = (loaded?.messages ?? [])
          .map((m) => m.body)
          .join(" ")
          .slice(0, MAX_THREAD_TEXT);
        threads.push({
          accountId,
          didId,
          number: conv.remote_number,
          label: personLabel(conv.remote_number, input.contacts, input.defaultCountry),
          preview: [conv.last_body, loadedText].filter(Boolean).join(" "),
        });
      }
    }
  }

  const voicemails: VoicemailSource[] = [];
  for (const [accountId, entry] of Object.entries(input.voicemail)) {
    for (const m of entry.messages) {
      voicemails.push({
        accountId,
        messageId: m.id,
        callerLabel: callerLabel(m.callerId, input.contacts) ?? input.unknownCaller,
        transcription: m.transcription ?? input.localTranscripts[localTranscriptKey(accountId, m.id)] ?? null,
        createdAt: m.createdAt,
      });
    }
  }

  return { contacts, calls, threads, voicemails };
}
