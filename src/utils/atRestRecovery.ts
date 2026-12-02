import { invoke } from "@tauri-apps/api/core";
import { clearSeenAtRestNotice } from "./atRestNotice";
import { asProblem, retrySecureEntries, type AtRestProblem } from "./secureStorage";

/** What the backend moved aside when starting fresh. */
export interface FreshReport {
  storeEntries: number;
  recordings: number;
}

/**
 * Why local data cannot be protected or opened right now, or null when it can.
 * A healthy answer also forgets that a problem was ever announced.
 */
export async function checkAtRest(): Promise<AtRestProblem | null> {
  const problem = await invoke<AtRestProblem | null>("at_rest_problem");
  if (!problem) clearSeenAtRestNotice();
  return problem ?? null;
}

/**
 * Retry after the keychain may have unlocked: entries that were waiting for it
 * reload and save what they held in memory, then the status is checked again.
 */
export async function tryAgain(): Promise<AtRestProblem | null> {
  await retrySecureEntries();
  return checkAtRest();
}

/**
 * Move what cannot be opened aside (the backend never deletes it), make a new
 * key if the old one is gone, and let every waiting entry save what it held
 * in memory under the new key. Throws the backend's problem if it cannot.
 */
export async function startFresh(): Promise<FreshReport> {
  let report: FreshReport;
  try {
    report = await invoke<FreshReport>("at_rest_start_fresh");
  } catch (e) {
    throw asProblem(e);
  }
  await retrySecureEntries();
  clearSeenAtRestNotice();
  return report;
}
