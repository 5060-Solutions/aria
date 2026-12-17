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

describe("voicemail after reconfiguring the same account", () => {
  beforeEach(() => {
    invoke.mockReset();
    useVoicemailStore.setState({ byAccount: {}, localTranscripts: {} });
  });

  it("discards a late response from the old API address", async () => {
    let complete!: (messages: VoicemailMessage[]) => void;
    invoke.mockReturnValueOnce(new Promise((resolve) => { complete = resolve; }));
    const { refresh } = useVoicemailStore.getState();
    const old = mailbox("same");
    const stale = refresh(old);
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledOnce());
    const updated = { ...old, apiUrl: "https://another.example" };
    invoke.mockResolvedValueOnce([message("fresh")]);
    await refresh(updated);
    complete([message("stale")]);
    await stale;
    const current = useVoicemailStore.getState().byAccount.same;
    expect(current.mailbox).toEqual(updated);
    expect(current.messages.map((m) => m.id)).toEqual(["fresh"]);
  });

  it("finishes a refresh without undoing reads or deletes made while waiting", async () => {
    const box = mailbox("same");
    const { refresh, markRead, remove } = useVoicemailStore.getState();
    const old = [message("kept"), message("gone")];
    invoke.mockResolvedValueOnce(old);
    await refresh(box);
    let complete!: (messages: VoicemailMessage[]) => void;
    invoke.mockReturnValueOnce(new Promise((resolve) => { complete = resolve; }));
    const loading = refresh(box);
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
    await markRead(box, "kept");
    await remove(box, "gone");
    complete([...old, message("new")]);
    await loading;
    const entry = useVoicemailStore.getState().byAccount.same;
    expect(entry.loading).toBe(false);
    expect(entry.messages).toEqual([{ ...message("kept"), read: true }, message("new")]);
  });

  it("clears a removed mailbox but preserves messages through a brief outage", async () => {
    const { refresh } = useVoicemailStore.getState();
    const box = mailbox("same");
    invoke.mockResolvedValueOnce([message("first")]);
    await refresh(box);
    invoke.mockRejectedValueOnce({ kind: "network", message: "Offline" });
    await refresh(box);
    expect(useVoicemailStore.getState().byAccount.same.messages).toHaveLength(1);
    invoke.mockRejectedValueOnce({ kind: "noMailbox", message: "Mailbox removed" });
    await refresh(box);
    expect(useVoicemailStore.getState().byAccount.same.messages).toHaveLength(0);
  });
});
