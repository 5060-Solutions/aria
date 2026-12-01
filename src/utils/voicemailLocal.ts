import { invoke } from "@tauri-apps/api/core";
import type { Mailbox } from "./voicemail";
import { hasSpeechModel, transcriptText } from "./insights";

/**
 * The on-device transcript of a voicemail, through the desktop's Tauri
 * commands. The insight store keys it under a `voicemail:` prefix so it never
 * shows up as a call recording.
 */

export function voicemailInsightId(messageId: string): string {
  return `voicemail:${messageId}`;
}

interface StoredInsight {
  segments: ReadonlyArray<{ text: string }>;
}

/** Whether this build, with the speech model on disk, can transcribe here. */
export async function canTranscribeHere(): Promise<boolean> {
  try {
    if (!(await invoke<boolean>("ai_available"))) return false;
    const models = await invoke<ReadonlyArray<{ kind: string; installed: boolean }>>("ai_models");
    return hasSpeechModel(models);
  } catch {
    return false;
  }
}

/** The transcript already made on this device, or null. Never fetches audio. */
export async function storedTranscriptHere(messageId: string): Promise<string | null> {
  try {
    const insight = await invoke<StoredInsight | null>("ai_insight", {
      callId: voicemailInsightId(messageId),
    });
    return insight ? transcriptText(insight) : null;
  } catch {
    return null;
  }
}

/**
 * Transcribe the message on this device, fetching its audio from the PBX the
 * same way playback does. Slow (seconds to minutes); the caller shows progress.
 * Rejects with the backend's message when transcription cannot run.
 */
export async function transcribeHere(mailbox: Mailbox, messageId: string): Promise<string | null> {
  const insight = await invoke<StoredInsight>("voicemail_transcribe_local", { mailbox, messageId });
  return transcriptText(insight);
}
