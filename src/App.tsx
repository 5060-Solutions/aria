import { useMemo, useEffect } from "react";
import { useVideoCalling } from "./video/useVideoCalling";
import { VideoDialogs } from "./video/VideoDialogs";
import { ThemeProvider, CssBaseline } from "@mui/material";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { onOpenUrl } from "@tauri-apps/plugin-deep-link";
import { useAppStore, hydrateSecureData } from "./stores/appStore";
import { hydrateReadAt } from "./stores/messagingStore";
import { reportAtRestProblem } from "./utils/atRestNotice";
import { checkAtRest } from "./utils/atRestRecovery";
import { retrySecureEntries } from "./utils/secureStorage";
import { lightTheme, darkTheme } from "./theme";
import { AppShell } from "./components/layout/AppShell";
import { SetupWizard } from "./components/wizard/SetupWizard";
import { DiagnosticPanel } from "./components/diagnostics/DiagnosticPanel";
import { useSipEvents, useAutoRegister } from "./hooks/useSip";
import { useNetworkMonitor } from "./hooks/useNetworkMonitor";
import { log } from "./utils/log";
import { pushAudioDevices } from "./utils/audioDevices";
import { deepLinkTarget } from "./utils/deepLink";
import { allowLocalSetupLinks, isProvisionLink, parseProvisionLink } from "./utils/provisionLink";
import { ProvisionLinkDialog } from "./components/provision/ProvisionLinkDialog";
import { AboutDialog } from "./components/about/AboutDialog";
import { AppToast } from "./components/layout/AppToast";
import { useAppMenu } from "./hooks/useAppMenu";
import { useMessaging } from "./hooks/useMessaging";
import { useDirectory } from "./hooks/useDirectory";
import { useCallMove } from "./hooks/useCallMove";
import { useFocusDnd } from "./hooks/useFocusDnd";
import { useHeadsetControl } from "./hooks/useHeadsetControl";
import { useLiveCaptions } from "./hooks/useLiveCaptions";
import { usePbxAccountInfo } from "./hooks/usePbxAccountInfo";
import { provisionFlow } from "./components/provision/provisionApi";
import i18n from "./i18n";
import { notifyError } from "./stores/toastStore";

const isDebugWindow = getCurrentWebviewWindow().label === "debug";

/** How long a runtime copy of the launch link is treated as a duplicate. */
const LAUNCH_DUPLICATE_MS = 5000;

/**
 * The links Aria was launched with. Read once at load, not per effect run:
 * the backend hands them out only once per run, and a StrictMode re-run must
 * not lose them.
 */
const launchLinks: Promise<string[]> = isDebugWindow
  ? Promise.resolve([])
  : invoke<string[]>("take_launch_links").catch((e) => {
      log.warn("[DeepLink] Could not read the launch link:", e);
      return [];
    });

/** Main app — only rendered in the primary window. Holds all SIP hooks. */
function MainApp() {
  const setupComplete = useAppStore((s) => s.setupComplete);
  const setDialInput = useAppStore((s) => s.setDialInput);
  const setCurrentView = useAppStore((s) => s.setCurrentView);
  useSipEvents();
  useVideoCalling();
  useAutoRegister();
  useNetworkMonitor();
  useAppMenu();
  useMessaging();
  useDirectory();
  useCallMove();
  useHeadsetControl();
  useFocusDnd();
  useLiveCaptions();
  usePbxAccountInfo();

  const directSipEnabled = useAppStore((s) => s.directSipEnabled);
  useEffect(() => {
    let current = true;
    void invoke("sip_set_direct_enabled", { enabled: directSipEnabled }).catch(() => {
      if (!current || !directSipEnabled) return;
      useAppStore.getState().setDirectSipEnabled(false);
      notifyError(i18n.t("dialer.directUnavailable"));
    });
    return () => { current = false; };
  }, [directSipEnabled]);

  // Call history, contacts and read marks are in the encrypted store. Read
  // them once, which also moves over anything still in plain localStorage, and
  // tell the person if the keychain cannot be used. The lists fill in a moment
  // after the window opens.
  useEffect(() => {
    void hydrateSecureData();
    void hydrateReadAt();
    checkAtRest()
      .then((problem) => {
        if (problem) reportAtRestProblem(problem);
      })
      .catch((e) => log.warn("[at-rest] status check failed:", e));

    // A keychain that was locked at startup is not a permanent state. Entries
    // waiting on it try again when the window regains focus (which is when it
    // has most likely just been unlocked) and every half minute, and write
    // what they held in memory once they can.
    const retry = () => {
      void retrySecureEntries().catch((e) => log.warn("[at-rest] retry failed:", e));
    };
    window.addEventListener("focus", retry);
    const timer = window.setInterval(retry, 30_000);
    return () => {
      window.removeEventListener("focus", retry);
      window.clearInterval(timer);
    };
  }, []);

  // The engine's audio processing setting lives in memory and resets with the
  // process, so the saved preference has to be pushed down on every launch.
  // Without this, echo cancellation would silently be off until the user
  // opened Settings and toggled something.
  //
  // Read imperatively rather than subscribing: later changes are pushed by the
  // Settings screen itself, and subscribing here would send each one twice.
  useEffect(() => {
    const { voiceProcessing: settings, selectedInputDevice, selectedOutputDevice } = useAppStore.getState();
    invoke("set_voice_processing", { settings }).catch((e) => {
      log.warn("[Audio] Could not apply voice processing settings:", e);
    });
    // The device choice is in memory in the backend too: without this, calls
    // after a restart used the system default while Settings showed the
    // saved headset as selected.
    pushAudioDevices(invoke, selectedInputDevice, selectedOutputDevice).catch((e) => {
      log.warn("[Audio] Could not apply the saved audio devices:", e);
    });
  }, []);

  // Handle tel:, sip:, sips: and aria://provision deep links
  useEffect(() => {
    const handle = (urls: string[]) => {
      for (const url of urls) {
        // aria://provision?v=1&url=… — a one-click setup link. It only opens
        // a confirm dialog; nothing is added until the user says so. Neither
        // the link nor its URL is logged: the URL carries a one-time token.
        if (isProvisionLink(url)) {
          const parsed = parseProvisionLink(url, { allowLocalHttp: allowLocalSetupLinks });
          if (!parsed.ok) {
            log.warn("[DeepLink] Ignored a setup link:", parsed.reason);
          } else if (provisionFlow.getState().open(parsed.link)) {
            log.info("[DeepLink] Setup link from", parsed.link.serverHost);
          } else {
            log.info("[DeepLink] Ignored a setup link: another one is open");
          }
          continue;
        }
        // tel:+1234567890 or sip:user@domain.com. The link comes from any web
        // page, so it is only ever put in the dialer, never dialled.
        const target = deepLinkTarget(url);
        if (target === null) continue;
        setDialInput(target);
        setCurrentView("dialer");
        log.info("[DeepLink] Filled the dialer");
      }
    };

    // The launch link can arrive both ways, in either order: from the
    // backend (asked once per run, so a webview reload does not replay it)
    // and as a runtime event. Each copy is handled once.
    const launchHandled = new Set<string>();
    const timers: ReturnType<typeof setTimeout>[] = [];
    const seenBeforeLaunch = new Set<string>();
    let launchRead = false;
    const unlisten = onOpenUrl((urls) => {
      const fresh = urls.filter((u) => !launchHandled.delete(u));
      if (!launchRead) fresh.forEach((u) => seenBeforeLaunch.add(u));
      handle(fresh);
    });

    let cancelled = false;
    void launchLinks.then((urls) => {
      launchRead = true;
      if (cancelled) return;
      const fresh = urls.filter((u) => !seenBeforeLaunch.has(u));
      fresh.forEach((u) => {
        launchHandled.add(u);
        // The runtime copy, if any, comes at once. After that an identical
        // link is the user clicking again and must go through.
        timers.push(setTimeout(() => launchHandled.delete(u), LAUNCH_DUPLICATE_MS));
      });
      handle(fresh);
    });

    return () => {
      cancelled = true;
      timers.forEach(clearTimeout);
      unlisten.then((fn) => fn());
    };
  }, [setDialInput, setCurrentView]);

  return (
    <>
      {setupComplete ? <AppShell /> : <SetupWizard />}
      {/* Outside both, so a setup link works on first run too. */}
      <ProvisionLinkDialog />
      {setupComplete && <VideoDialogs />}
      {/* Likewise: the app menu's About works before setup is done. */}
      <AboutDialog />
      <AppToast />
    </>
  );
}

export function App() {
  const darkMode = useAppStore((s) => s.darkMode);
  const theme = useMemo(() => (darkMode ? darkTheme : lightTheme), [darkMode]);

  return (
    <ThemeProvider theme={theme}>
      <CssBaseline />
      {isDebugWindow ? <DiagnosticPanel /> : <MainApp />}
    </ThemeProvider>
  );
}
