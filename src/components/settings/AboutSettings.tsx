import { useState, useEffect } from "react";
import { Box, ListItemButton, ListItemIcon, ListItemText, CircularProgress } from "@mui/material";
import SystemUpdateAltIcon from "@mui/icons-material/SystemUpdateAlt";
import InfoOutlinedIcon from "@mui/icons-material/InfoOutlined";
import BugReportOutlinedIcon from "@mui/icons-material/BugReportOutlined";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";
import { useAppStore } from "../../stores/appStore";
import { useUpdateStore } from "../../stores/updateStore";
import { useAboutStore } from "../../stores/aboutStore";
import { log } from "../../utils/log";

export function AboutSettings() {
  const { t } = useTranslation();
  // Updates — the manual check reports both outcomes, unlike the silent
  // automatic one on launch.
  const updateCheckStatus = useUpdateStore((s) => s.checkStatus);
  const updateAvailableVersion = useUpdateStore((s) => s.availableVersion);
  const updateCurrentVersion = useUpdateStore((s) => s.currentVersion);
  const updateErrorMessage = useUpdateStore((s) => s.errorMessage);
  const checkForUpdate = useUpdateStore((s) => s.checkForUpdate);
  const clearUpdateResult = useUpdateStore((s) => s.clearManualResult);
  const openAbout = useAboutStore((s) => s.openAbout);
  const [appVersion, setAppVersion] = useState<string | null>(null);
  const inCall = useAppStore((s) =>
    s.activeCalls.some((c) => c.state !== "idle" && c.state !== "ended")
  );

  // Drop a stale "up to date" / error result when leaving Settings, so the row
  // reads as a fresh check next time it is opened.
  useEffect(() => clearUpdateResult, [clearUpdateResult]);

  useEffect(() => {
    let cancelled = false;
    getVersion()
      .then((v) => {
        if (!cancelled) setAppVersion(v);
      })
      .catch((e) => log.warn("Could not read the app version:", e));
    return () => {
      cancelled = true;
    };
  }, []);

  const updateChecking = updateCheckStatus === "checking";
  const updateStatusText = (() => {
    switch (updateCheckStatus) {
      case "checking":
        return t("update.checking");
      case "available":
        return inCall
          ? t("update.deferredInCall")
          : t("update.readyToInstall", { version: updateAvailableVersion ?? "" });
      case "upToDate":
        return t("update.upToDate", { version: updateCurrentVersion ?? "" });
      case "error":
        return t("update.checkFailed", { error: updateErrorMessage ?? "" });
      default:
        return t("update.checkNow");
    }
  })();

  return (
    <Box>
      <ListItemButton component="button" type="button"
        onClick={() => void checkForUpdate(true)}
        disabled={updateChecking}
        sx={{ borderRadius: "12px", mb: 0.5, px: 1, width: "100%", textAlign: "left" }}
      >
        <ListItemIcon sx={{ minWidth: 40 }}>
          {updateChecking ? (
            <CircularProgress size={18} />
          ) : (
            <SystemUpdateAltIcon sx={{ fontSize: 20 }} />
          )}
        </ListItemIcon>
        <ListItemText
          primary={t("update.checkForUpdates")}
          secondary={updateStatusText}
          slotProps={{
            primary: { sx: { fontSize: "0.9rem" } },
            secondary: {
              sx: {
                fontSize: "0.7rem",
                ...(updateCheckStatus === "error" ? { color: "error.main" } : {}),
              },
            },
          }}
        />
      </ListItemButton>
      <ListItemButton component="button" type="button"
        onClick={openAbout}
        sx={{ borderRadius: "12px", mb: 0.5, px: 1, width: "100%", textAlign: "left" }}
      >
        <ListItemIcon sx={{ minWidth: 40 }}>
          <InfoOutlinedIcon sx={{ fontSize: 20 }} />
        </ListItemIcon>
        <ListItemText
          primary={t("about.title")}
          secondary={appVersion ? t("about.version", { version: appVersion }) : t("settings.aboutLicense")}
          slotProps={{
            primary: { sx: { fontSize: "0.9rem" } },
            secondary: { sx: { fontSize: "0.7rem" } },
          }}
        />
      </ListItemButton>
      <ListItemButton component="button" type="button"
        onClick={() => invoke("open_debug_window").catch(() => {})}
        sx={{ borderRadius: "12px", mb: 0.5, px: 1, width: "100%", textAlign: "left" }}
      >
        <ListItemIcon sx={{ minWidth: 40 }}>
          <BugReportOutlinedIcon sx={{ fontSize: 20 }} />
        </ListItemIcon>
        <ListItemText
          primary={t("settings.developerDiagnostics")}
          secondary={t("settings.sipTraceRtp")}
          slotProps={{
            primary: { sx: { fontSize: "0.9rem" } },
            secondary: { sx: { fontSize: "0.7rem" } },
          }}
        />
      </ListItemButton>
    </Box>
  );
}
