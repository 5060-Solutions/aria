import { useState, useEffect } from "react";
import { Box, ListItemButton, ListItemIcon, ListItemText, Divider, Tab, Tabs } from "@mui/material";
import FiberManualRecordIcon from "@mui/icons-material/FiberManualRecord";
import FolderOpenIcon from "@mui/icons-material/FolderOpen";
import { useTranslation } from "react-i18next";
import { openRecordingsFolder, getDefaultRecordingsDir } from "../../hooks/useSip";
import { log } from "../../utils/log";
import { LiveCaptions } from "./LiveCaptions";
import { Transcription } from "./Transcription";

export function RecordingSettings({ initial }: { initial?: string }) {
  const { t } = useTranslation();
  const [tab, setTab] = useState<"general" | "models" | "transcripts">(
    initial === "models" || initial === "transcripts" ? initial : "general",
  );
  const tabs = [
    ["general", t("settings.menu.general")],
    ["models", t("transcription.models")],
    ["transcripts", t("transcription.transcripts")],
  ] as const;

  return (
    <>
      <Tabs
        value={tab}
        onChange={(_, value) => setTab(value)}
        aria-label={t("settings.menu.recordings")}
        sx={{
          position: "sticky", top: -16, zIndex: 1, mt: -1, mb: 1, pt: 1,
          bgcolor: "background.default", minHeight: 44, borderBottom: 1, borderColor: "divider",
        }}
      >
        {tabs.map(([id, label]) => (
          <Tab key={id} value={id} label={label} id={`recording-tab-${id}`}
            aria-controls={`recording-panel-${id}`}
            sx={{ flex: "1 1 auto", minWidth: 0, minHeight: 40, p: 0.5, fontSize: "0.8rem", textTransform: "none" }}
          />
        ))}
      </Tabs>
      {tabs.map(([id]) => (
        <Box key={id} role="tabpanel" hidden={tab !== id} id={`recording-panel-${id}`} aria-labelledby={`recording-tab-${id}`}>
          {tab === id && (id === "general" ? <RecordingOptions /> : <Transcription view={id} />)}
        </Box>
      ))}
    </>
  );
}

function RecordingOptions() {
  const { t } = useTranslation();
  const [recordingsDir, setRecordingsDir] = useState<string>("");
  useEffect(() => {
    getDefaultRecordingsDir()
      .then(setRecordingsDir)
      .catch((e) => log.error("Failed to get recordings dir:", e));
  }, []);

  return (
    <Box>
      <LiveCaptions />
      <Divider sx={{ my: 1.5 }} />
      <ListItemButton component="button" type="button"
        onClick={() => openRecordingsFolder().catch(() => {})}
        sx={{ borderRadius: "12px", mb: 0.5, px: 1, width: "100%", textAlign: "left" }}
      >
        <ListItemIcon sx={{ minWidth: 40 }}>
          <FiberManualRecordIcon sx={{ fontSize: 20, color: "error.main" }} />
        </ListItemIcon>
        <ListItemText
          primary={t("settings.callRecordings")}
          secondary={recordingsDir ? t("settings.savedTo", { path: recordingsDir.split(/[\\/]/).slice(-2).join("/") }) : t("common.loading")}
          slotProps={{
            primary: { sx: { fontSize: "0.9rem" } },
            secondary: { noWrap: true, sx: { fontSize: "0.7rem" } },
          }}
        />
        <FolderOpenIcon sx={{ fontSize: 20, color: "text.secondary" }} />
      </ListItemButton>
    </Box>
  );
}
