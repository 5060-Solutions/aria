import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Mailbox, VoicemailMessage } from "../utils/voicemail";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("../utils/pbxBinding", () => ({ ensureBound: vi.fn(async () => {}) }));
vi.mock("../utils/log", () => ({ log: { warn: vi.fn(), error: vi.fn(), info: vi.fn() } }));

import { useVoicemailStore } from "./voicemailStore";
import { localTranscriptKey } from "../utils/voicemailLocal";

function mailbox(accountId: string): Mailbox {
  return { accountId, apiUrl: "https://pbx.example", extension: "101", domain: "pbx.example" } as Mailbox;
}

function message(id: string): VoicemailMessage {
  return {
    id,
    callerId: "+15550100",
    durationSecs: 12,
    read: false,
    createdAt: "2026-11-30T10:00:00Z",
    transcription: null,
  };
}

describe("voicemail local transcripts", () => {
  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
    useVoicemailStore.setState({
      byAccount: {
        "acct-a": { mailbox: mailbox("acct-a"), messages: [message("m1")], loading: false, error: null, loaded: true },
        "acct-b": { mailbox: mailbox("acct-b"), messages: [message("m1")], loading: false, error: null, loaded: true },
      },
      localTranscripts: {},
    });
  });

  it("keeps the same message id on two accounts as two transcripts", () => {
    const { setLocalTranscript } = useVoicemailStore.getState();
    setLocalTranscript("acct-a", "m1", "from account a");
    setLocalTranscript("acct-b", "m1", "from account b");

    const transcripts = useVoicemailStore.getState().localTranscripts;
    expect(transcripts[localTranscriptKey("acct-a", "m1")]).toBe("from account a");
    expect(transcripts[localTranscriptKey("acct-b", "m1")]).toBe("from account b");
  });

  it("drops only the deleted voicemail's transcript", async () => {
    const store = useVoicemailStore.getState();
    store.setLocalTranscript("acct-a", "m1", "to delete");
    store.setLocalTranscript("acct-b", "m1", "keep");

    await store.remove(mailbox("acct-a"), "m1");

    const transcripts = useVoicemailStore.getState().localTranscripts;
    expect(transcripts[localTranscriptKey("acct-a", "m1")]).toBeUndefined();
    expect(transcripts[localTranscriptKey("acct-b", "m1")]).toBe("keep");
  });

  it("keeps a no-speech result as an empty transcript", () => {
    useVoicemailStore.getState().setLocalTranscript("acct-a", "m1", "");
    expect(useVoicemailStore.getState().localTranscripts[localTranscriptKey("acct-a", "m1")]).toBe("");
  });
});
