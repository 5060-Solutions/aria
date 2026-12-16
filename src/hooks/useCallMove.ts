import { useEffect, useMemo } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../stores/appStore";
import { useErgonomicsStore } from "../stores/ergonomicsStore";
import { meRequest, useCallMoveStore } from "../stores/callMoveStore";
import { messagingMailboxFor } from "../utils/messaging";
import { POLL_MS, contextToReport, parseBleStatus, parseCallEvent, proximityBody, withSipInstance, type BleSeen, type ContextKind } from "../utils/callMove";
import { log } from "../utils/log";
import type { Mailbox } from "../utils/voicemail";

/** How often the computer's lock and idle state is read during a call. */
export const CONTEXT_POLL_MS = 5_000;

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

/**
 * Report where this computer is: the network it is on, as a hash, and the
 * Bluetooth tokens it has heard lately. A failed Bluetooth read costs only
 * those tokens; the network still goes. This is the report of a window coming
 * back or the network returning; the regular ones (every 12 s with tokens,
 * every minute without) are sent by the backend on its own timer, which a
 * hidden window cannot slow. The ten-second gap on reports with tokens is used
 * up only once the PBX took one.
 */
export async function reportProximity(mailbox: Mailbox): Promise<void> {
  const hash = await invoke<string | null>("network_fingerprint", { mailbox });
  const heard = await readSightings();
  if (!hash && heard.length === 0) return;
  const urn = await invoke<string>("sip_instance_urn");
  await meRequest(mailbox, "POST", withSipInstance("/me/devices/current/proximity", urn), proximityBody(hash, heard));
  if (heard.length > 0) await invoke("ble_mark_reported");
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
    // The OS said no (permission, no radio): the settings hint says so, from
    // the status the backend keeps.
    log.warn("[callMove] Bluetooth scanning not changed:", e);
  }
  try {
    // The backend sends the reports itself, on its own timer, so a hidden
    // window or an idle app does not slow them.
    await invoke("ble_set_reporting", { on, mailbox: on ? mailbox : null });
  } catch (e) {
    log.warn("[callMove] Bluetooth reporting not changed:", e);
  }
  try {
    await invoke("ble_set_advertising", { on, mailbox: on ? mailbox : null });
  } catch (e) {
    log.warn("[callMove] Bluetooth advertising not changed:", e);
  }
  await useCallMoveStore.getState().loadBleStatus();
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
    // The radio's status changes: a refusal, an advertisement Windows aborted,
    // or the PBX saying (403) the person opted out, which is read again at once.
    const unlistenBle = listen<unknown>("ble-status", (e) => {
      const status = parseBleStatus(e.payload);
      useCallMoveStore.getState().setBleStatus(status);
      if (status.optedOut) void useCallMoveStore.getState().loadHandoff(mailbox);
    });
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
      // An opt-out made on another device is seen at once, not at the next
      // token rotation.
      void store.loadHandoff(mailbox);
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
      void unlistenBle.then((fn) => fn());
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
  }, [mailbox, bleOn, bleAvailable]);

  // A suggestion is about the call held here: once no call is, it is stale.
  const hasLive = useAppStore((s) => s.activeCalls.some((c) => !c.directSip && c.state !== "ended"));
  useEffect(() => {
    if (!hasLive && useCallMoveStore.getState().suggestion) useCallMoveStore.getState().dismissSuggestion();
  }, [hasLive]);

  // Context: while a call is up on this device, say when the computer locks
  // or the person has gone idle. Once per kind per call.
  const connected = useAppStore((s) => s.activeCalls.some((c) => !c.directSip && c.state === "connected" && !c.held));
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
