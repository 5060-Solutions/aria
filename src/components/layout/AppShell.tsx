import { Box } from "@mui/material";
import { AnimatePresence, motion } from "framer-motion";
import { useAppStore } from "../../stores/appStore";
import { useKeyboardShortcuts } from "../../hooks/useKeyboardShortcuts";
import { useUpdateOnLaunch } from "../../hooks/useUpdater";
import { UpdateDialog } from "../update/UpdateDialog";
import { AssistantCallDialog } from "../mcp/AssistantCallDialog";
import { NavRail } from "./NavRail";
import { StatusBar } from "./StatusBar";
import { CallMoveBanner } from "../call/CallMoveBanner";
import { CallFromDeviceBanner } from "../call/CallFromDeviceBanner";
import { Dialer } from "../dialer/Dialer";
import { CallScreen } from "../call/CallScreen";
import { CallHistory } from "../history/CallHistory";
import { ContactList } from "../contacts/ContactList";
import { Voicemail } from "../voicemail/Voicemail";
import { Messages } from "../messages/Messages";
import { Recordings } from "../recordings/Recordings";
import { Settings } from "../settings/Settings";
import { AppLockOverlay } from "../applock/AppLockOverlay";
import { useAppLockIdle } from "../applock/useAppLockIdle";
import { useAppLockStore } from "../../stores/appLockStore";
import { appLockCovers, searchAvailable } from "../../utils/appLock";
import { CommandPalette } from "../search/CommandPalette";

const views = {
  dialer: Dialer,
  history: CallHistory,
  contacts: ContactList,
  voicemail: Voicemail,
  messages: Messages,
  recordings: Recordings,
  settings: Settings,
};

export function AppShell() {
  useKeyboardShortcuts();
  useUpdateOnLaunch();
  useAppLockIdle();

  const currentView = useAppStore((s) => s.currentView);
  const activeCall = useAppStore((s) => s.activeCall);
  const appLocked = useAppLockStore((s) => s.locked);

  const ViewComponent = views[currentView];
  // Over whichever view is open, not only the dialer: a call placed from
  // Contacts or History, or one that comes in while the user is in Settings,
  // has to be visible and hangupable wherever they are. The exception is the
  // diagnostics panel, which exists to watch a call's signalling.
  // A call the phone system refused stays up for a few seconds to say why.
  const showCallScreen =
    activeCall &&
    activeCall.state !== "idle" &&
    (activeCall.state !== "ended" || activeCall.failure !== undefined);

  return (
    <Box
      sx={{
        display: "flex",
        height: "100vh",
        bgcolor: "background.default",
        overflow: "hidden",
      }}
    >
      {appLockCovers({ locked: appLocked, callVisible: Boolean(showCallScreen) }) && (
        <AppLockOverlay />
      )}
      <NavRail />
      <Box
        sx={{
          flex: 1,
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
        }}
      >
        <StatusBar />
        <CallMoveBanner />
        <CallFromDeviceBanner />
        <Box sx={{ flex: 1, overflow: "auto", position: "relative" }}>
          <AnimatePresence mode="wait">
            {showCallScreen ? (
              <motion.div
                key="call"
                initial={{ opacity: 0, y: 20 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -20 }}
                transition={{ duration: 0.25, ease: "easeOut" }}
                style={{ height: "100%" }}
              >
                <CallScreen />
              </motion.div>
            ) : (
              <motion.div
                key={currentView}
                initial={{ opacity: 0, x: 10 }}
                animate={{ opacity: 1, x: 0 }}
                exit={{ opacity: 0, x: -10 }}
                transition={{ duration: 0.2, ease: "easeOut" }}
                style={{ height: "100%" }}
              >
                <ViewComponent />
              </motion.div>
            )}
          </AnimatePresence>
        </Box>
      </Box>
      <UpdateDialog />
      <AssistantCallDialog />
      {searchAvailable({ locked: appLocked }) && <CommandPalette />}
    </Box>
  );
}
