import { invoke } from "@tauri-apps/api/core";
import type { Mailbox } from "./voicemail";
import { hasSpeechModel, transcriptText } from "./insights";

/**
 * The on-device transcript of a voicemail, through the desktop's Tauri
 * commands. The backend keys it by account and message, under a `voicemail:`
 * prefix, so it never shows up as a call recording.
 */

/**
 * The key a voicemail's transcript is held under on the device. Message ids are
 * only unique within a mailbox, so the account is part of the key. JSON keeps a
 * colon in either id from making two keys collide.
 */
export function localTranscriptKey(accountId: string, messageId: string): string {
  return JSON.stringify([accountId, messageId]);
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

/**
 * The transcript already made on this device: the text, "" when the device
 * found no speech, or null when it has not transcribed this message. Never
 * fetches audio.
 */
export async function storedTranscriptHere(mailbox: Mailbox, messageId: string): Promise<string | null> {
  try {
    const insight = await invoke<StoredInsight | null>("voicemail_stored_transcript", { mailbox, messageId });
    if (!insight) return null;
    return transcriptText(insight) ?? "";
  } catch {
    return null;
  }
}

/**
 * Transcribe the message on this device, fetching its audio from the PBX the
 * same way playback does. Slow (seconds to minutes); the caller shows progress.
 * Resolves null when the device found no speech. Rejects with the backend's
 * message when transcription cannot run.
 */
export async function transcribeHere(mailbox: Mailbox, messageId: string): Promise<string | null> {
  const insight = await invoke<StoredInsight>("voicemail_transcribe_local", { mailbox, messageId });
  return transcriptText(insight);
}
