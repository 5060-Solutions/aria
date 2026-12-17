import { useState, useMemo } from "react";
import { Box, Typography, Switch, Button, CircularProgress, IconButton } from "@mui/material";
import PhoneIphoneIcon from "@mui/icons-material/PhoneIphone";
import SyncIcon from "@mui/icons-material/Sync";
import CloudIcon from "@mui/icons-material/Cloud";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/appStore";
import { fetchSystemContacts, openContactsPrivacySettings } from "../../hooks/useSip";
import { describeContactsError, mapSystemContacts } from "../../utils/systemContacts";
import { log } from "../../utils/log";

export function ContactSettings() {
  const { t, i18n } = useTranslation();
  const [syncingSystemContacts, setSyncingSystemContacts] = useState(false);
  const [systemContactsError, setSystemContactsError] = useState<{ message: string; denied: boolean } | null>(null);

  // Contacts sync state from store
  const googleConnected = useAppStore((s) => s.googleConnected);
  const googleLastSync = useAppStore((s) => s.googleLastSync);
  const systemContactsEnabled = useAppStore((s) => s.systemContactsEnabled);
  const systemLastSync = useAppStore((s) => s.systemLastSync);
  const setSystemContactsEnabled = useAppStore((s) => s.setSystemContactsEnabled);
  const setSystemLastSync = useAppStore((s) => s.setSystemLastSync);
  const importContacts = useAppStore((s) => s.importContacts);
  const removeContactsBySource = useAppStore((s) => s.removeContactsBySource);
  const contacts = useAppStore((s) => s.contacts);

  /** Resolves to whether the sync succeeded; the failure is shown in place. */
  const handleSyncSystemContacts = async (): Promise<boolean> => {
    setSyncingSystemContacts(true);
    setSystemContactsError(null);
    try {
      const systemContacts = await fetchSystemContacts();
      importContacts(mapSystemContacts(systemContacts), "system");
      setSystemLastSync(Date.now());
      return true;
    } catch (e) {
      log.error("Failed to sync system contacts:", e);
      setSystemContactsError(describeContactsError(e, t));
      return false;
    } finally {
      setSyncingSystemContacts(false);
    }
  };

  const handleToggleSystemContacts = async (enabled: boolean) => {
    setSystemContactsEnabled(enabled);
    if (enabled) {
      // A switch that stays on after a refused or failed sync would claim
      // "0 contacts" forever; the error text says what to do instead.
      if (!(await handleSyncSystemContacts())) setSystemContactsEnabled(false);
    } else {
      removeContactsBySource("system");
      setSystemLastSync(null);
      setSystemContactsError(null);
    }
  };

  const dateTimeFormatter = useMemo(() => {
    return new Intl.DateTimeFormat(i18n.language, {
      month: "short",
      day: "numeric",
      hour: "numeric",
      minute: "2-digit",
    });
  }, [i18n.language]);

  const formatLastSync = (timestamp: number | null) => {
    if (!timestamp) return t("common.never");
    return dateTimeFormatter.format(timestamp);
  };

  const systemContactCount = contacts.filter((c) => c.source === "system").length;
  const googleContactCount = contacts.filter((c) => c.source === "google").length;

  return (
    <Box>
      {/* System Contacts (macOS only for now) */}
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          py: 1,
        }}
      >
        <Box sx={{ display: "flex", alignItems: "center", gap: 1.5 }}>
          <PhoneIphoneIcon sx={{ fontSize: 20, color: "text.secondary" }} />
          <Box>
            <Typography variant="body2">{t("settings.systemContacts")}</Typography>
            <Typography variant="caption" sx={{ color: "text.secondary" }}>
              {systemContactsEnabled
                ? t("settings.contactsSyncStatus", { count: systemContactCount, date: formatLastSync(systemLastSync) })
                : t("settings.importFromDevice")}
            </Typography>
          </Box>
        </Box>
        <Box sx={{ display: "flex", alignItems: "center", gap: 1 }}>
          {systemContactsEnabled && (
            <IconButton
              size="small"
              onClick={handleSyncSystemContacts}
              disabled={syncingSystemContacts}
              aria-label={t("settings.syncNow")}
            >
              {syncingSystemContacts ? (
                <CircularProgress size={18} />
              ) : (
                <SyncIcon sx={{ fontSize: 18 }} />
              )}
            </IconButton>
          )}
          <Switch
            slotProps={{ input: { "aria-label": t("settings.systemContacts") } }}
            checked={systemContactsEnabled}
            onChange={(e) => handleToggleSystemContacts(e.target.checked)}
            size="small"
            disabled={syncingSystemContacts}
          />
        </Box>
      </Box>
      {systemContactsError && (
        <Box sx={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 1, pb: 1 }}>
          <Typography variant="caption" sx={{ color: "error.main" }}>
            {systemContactsError.message}
          </Typography>
          {systemContactsError.denied && (
            <Button size="small" variant="text" onClick={() => void openContactsPrivacySettings()}>
              {t("settings.openSystemSettings")}
            </Button>
          )}
        </Box>
      )}

      {googleConnected && (
        <Box sx={{ display: "flex", alignItems: "center", gap: 1.5, py: 1 }}>
          <CloudIcon sx={{ fontSize: 20, color: "text.secondary" }} />
          <Box>
            <Typography variant="body2">{t("settings.googleContacts")}</Typography>
            <Typography variant="caption" sx={{ color: "text.secondary" }}>
              {t("settings.contactsSyncStatus", { count: googleContactCount, date: formatLastSync(googleLastSync) })}
            </Typography>
          </Box>
        </Box>
      )}

      <Typography variant="caption" sx={{ display: "block", mt: 1, color: "text.secondary" }}>
        {t("settings.contactsSyncNote")}
      </Typography>
    </Box>
  );
}
