import { describe, expect, it, vi } from "vitest";
import type { MailboxState } from "../stores/voicemailStore";

// The messaging store loads the i18n bundle, which needs browser storage.
// Only the thread id helper is used here.
vi.mock("../stores/messagingStore", () => ({
  threadId: (accountId: string, peer: string) => `${accountId}:${peer}`,
}));

import { localTranscriptKey } from "./voicemailLocal";
import { searchSourcesFrom, type SourceInputs } from "./searchSources";

function mailboxState(accountId: string, messageId: string): MailboxState {
  return {
    mailbox: { accountId, apiUrl: "https://pbx.example", extension: "101", domain: "pbx.example" },
    messages: [
      {
        id: messageId,
        callerId: "+15550100",
        durationSecs: 12,
        read: false,
        createdAt: "2026-11-30T10:00:00Z",
        transcription: null,
      },
    ],
    loading: false,
    error: null,
    loaded: true,
  } as MailboxState;
}

function inputs(localTranscripts: Record<string, string>): SourceInputs {
  return {
    contacts: [],
    callHistory: [],
    messaging: {},
    voicemail: { "acct-a": mailboxState("acct-a", "m1") },
    localTranscripts,
    defaultCountry: "US",
    unknownCaller: "Unknown",
  } as SourceInputs;
}

describe("voicemail transcripts in search", () => {
  it("searches the transcript made for the same account's message", () => {
    const sources = searchSourcesFrom(inputs({ [localTranscriptKey("acct-a", "m1")]: "call me back" }));
    expect(sources.voicemails[0].transcription).toBe("call me back");
  });

  it("does not attach another account's transcript with the same message id", () => {
    const sources = searchSourcesFrom(inputs({ [localTranscriptKey("acct-b", "m1")]: "someone else's" }));
    expect(sources.voicemails[0].transcription).toBeNull();
  });
});

describe("incoming call search privacy", () => {
  it("keeps private numbers and routing hosts out of results", () => {
    const entry = { id: "a", direction: "inbound" as const, accountId: "line", startTime: 1, missed: true, duration: 0 };
    const input = inputs({});
    input.callHistory = [
      { ...entry, remoteUri: "sip:1002@pbx.example", remoteName: "Private" },
      { ...entry, id: "b", remoteUri: "sip:sales@pbx.example", remoteName: "office.example" },
    ];
    const calls = searchSourcesFrom(input).calls;
    expect(calls[0]).toMatchObject({ label: "Unknown", number: "" });
    expect(calls[1]).toMatchObject({ label: "sales", number: "" });
  });
});
