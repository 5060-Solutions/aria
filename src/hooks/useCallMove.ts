import { useEffect, useMemo } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../stores/appStore";
import { useErgonomicsStore } from "../stores/ergonomicsStore";
import { meRequest, useCallMoveStore } from "../stores/callMoveStore";
import { messagingMailboxFor } from "../utils/messaging";
import { POLL_MS, contextToReport, parseCallEvent, proximityBody, withSipInstance, type BleSeen, type ContextKind } from "../utils/callMove";
import { log } from "../utils/log";
import type { Mailbox } from "../utils/voicemail";

/** How often the computer's lock and idle state is read during a call. */
export const CONTEXT_POLL_MS = 5_000;

/**
 * How often Bluetooth sightings are reported while scanning. The PBX allows one
 * report with tokens per 10 s and wants one at least every 60; the backend
 * holds back a report that would come sooner than 10 s after the last.
 */
export const BLE_REPORT_MS = 12_000;

/** The active account's PBX mailbox, by value so it does not churn. */
export function useMoveMailbox(): Mailbox | null {
  const accounts = useAppStore((s) => s.accounts);
  const activeAccountId = useAppStore((s) => s.activeAccountId);
  const json = JSON.stringify(messagingMailboxFor(accounts.find((a) => a.id === activeAccountId)));
  return useMemo(() => JSON.parse(json) as Mailbox | null, [json]);
}

/** What the scanner heard that is due to be reported; none when a read fails. */
async function readSightings(): Promise<BleSeen[]> {
  try {
    return await invoke<BleSeen[]>("ble_sightings");
  } catch (e) {
    log.warn("[callMove] Bluetooth sightings not read:", e);
    return [];
  }
}

/** Report only the Bluetooth sightings, when there are any due. */
export async function reportSightings(mailbox: Mailbox): Promise<void> {
  const heard = await readSightings();
  if (heard.length === 0) return;
  const urn = await invoke<string>("sip_instance_urn");
  await meRequest(mailbox, "POST", withSipInstance("/me/devices/current/proximity", urn), proximityBody(null, heard));
}

/**
 * Report where this computer is: the network it is on, as a hash, and the
 * Bluetooth tokens it has heard lately. A failed Bluetooth read costs only
 * those tokens; the network still goes.
 */
export async function reportProximity(mailbox: Mailbox): Promise<void> {
  const hash = await invoke<string | null>("network_fingerprint", { mailbox });
  const heard = await readSightings();
  if (!hash && heard.length === 0) return;
  const urn = await invoke<string>("sip_instance_urn");
  await meRequest(mailbox, "POST", withSipInstance("/me/devices/current/proximity", urn), proximityBody(hash, heard));
}

/**
 * Advertise this computer's token and hear nearby devices' tokens only while
 * the person has opted in (on the account and on this computer) and this
 * computer can. Both are off whenever there is no account to report for.
 * Turning them on is what makes the OS ask for Bluetooth permission.
 */
export async function syncBle(mailbox: Mailbox | null, bleOn: boolean, bleAvailable: boolean): Promise<void> {
  if (!bleAvailable) return;
  const on = Boolean(mailbox) && bleOn;
  try {
    await invoke("ble_set_scanning", { on });
  } catch (e) {
    log.warn("[callMove] Bluetooth scanning not changed:", e);
  }
  try {
    await invoke("ble_set_advertising", { on, mailbox: on ? mailbox : null });
  } catch (e) {
    log.warn("[callMove] Bluetooth advertising not changed:", e);
  }
}

/**
 * Keeps call moving current: the PBX's call events (carried by the backend's
 * WebSocket, see useMessaging), a poll of the active calls on focus and every
 * 15 s, this device's proximity, and the lock and idle context of a call
 * held here.
 */
export function useCallMove(): void {
  const mailbox = useMoveMailbox();

  useEffect(() => {
    // Another account's calls, devices and registration id are not this one's.
    useCallMoveStore.getState().forAccount(mailbox?.accountId ?? null);
    if (!mailbox) return;
    const store = useCallMoveStore.getState();
    const unlisten = listen<{ accountId: string; event: unknown }>("pbx-call-event", (e) => {
      if (e.payload.accountId !== mailbox.accountId) return;
      const event = parseCallEvent(e.payload.event);
      if (event) useCallMoveStore.getState().applyEvent(event, mailbox);
    });

    // A hidden window does not poll: it refreshes when it is shown again.
    const refresh = () => {
      if (document.visibilityState === "hidden") return;
      void store.refreshCalls(mailbox);
    };
    const proximity = () => {
      void useCallMoveStore
        .getState()
        .ensureCurrent(mailbox)
        .then((id) => (id ? reportProximity(mailbox) : undefined))
        .catch((e) => log.warn("[callMove] proximity not reported:", e));
    };
    refresh();
    proximity();
    void store.loadDevices(mailbox);
    void store.loadHandoff(mailbox);
    void store.loadBle();
    const onFocus = () => {
      refresh();
      proximity();
    };
    const onVisible = () => {
      if (document.visibilityState === "visible") onFocus();
    };
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("focus", onFocus);
    window.addEventListener("online", proximity);
    const poll = setInterval(refresh, POLL_MS);
    // About every 60 s while the window is visible.
    const proximityPoll = setInterval(() => {
      if (document.visibilityState !== "hidden") proximity();
    }, 60_000);
    return () => {
      void unlisten.then((fn) => fn());
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("online", proximity);
      clearInterval(poll);
      clearInterval(proximityPoll);
    };
  }, [mailbox]);

  // On the account (the PBX's `ble_opt_in`) and on this computer, which only
  // its own switch sets, so an opt-in made on a phone never makes this
  // computer ask the OS for Bluetooth by itself.
  const bleAccountOn = useCallMoveStore((s) => s.handoff.bleOptIn);
  const bleLocalOn = useErgonomicsStore((s) => s.bleProximity);
  const bleOn = bleAccountOn && bleLocalOn;
  const bleAvailable = useCallMoveStore((s) => s.bleAvailable);
  useEffect(() => {
    void syncBle(mailbox, bleOn, bleAvailable);
    if (!mailbox || !bleOn || !bleAvailable) return;
    // Sightings go out as they come, every BLE_REPORT_MS, whether or not the
    // window is showing.
    const timer = setInterval(() => {
      void useCallMoveStore
        .getState()
        .ensureCurrent(mailbox)
        .then((id) => (id ? reportSightings(mailbox) : undefined))
        .catch((e) => log.warn("[callMove] Bluetooth sightings not reported:", e));
    }, BLE_REPORT_MS);
    return () => clearInterval(timer);
  }, [mailbox, bleOn, bleAvailable]);

  // A suggestion is about the call held here: once no call is, it is stale.
  const hasLive = useAppStore((s) => s.activeCalls.some((c) => c.state !== "ended"));
  useEffect(() => {
    if (!hasLive && useCallMoveStore.getState().suggestion) useCallMoveStore.getState().dismissSuggestion();
  }, [hasLive]);

  // Context: while a call is up on this device, say when the computer locks
  // or the person has gone idle. Once per kind per call.
  const connected = useAppStore((s) => s.activeCalls.some((c) => c.state === "connected" && !c.held));
  useEffect(() => {
    if (!mailbox || !connected) return;
    const sent = new Set<ContextKind>();
    let stopped = false;
    const tick = async () => {
      try {
        const ctx = await invoke<{ locked: boolean; idleSecs: number }>("desktop_context");
        const kind = contextToReport(ctx, sent);
        if (stopped || !kind) return;
        sent.add(kind);
        await useCallMoveStore.getState().reportContext(mailbox, kind);
      } catch (e) {
        log.warn("[callMove] context not reported:", e);
      }
    };
    const timer = setInterval(() => void tick(), CONTEXT_POLL_MS);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  }, [mailbox, connected]);
}
