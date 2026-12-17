import { useState, useEffect } from "react";
import { Box, ListItemButton, ListItemIcon, ListItemText, Divider } from "@mui/material";
import FiberManualRecordIcon from "@mui/icons-material/FiberManualRecord";
import FolderOpenIcon from "@mui/icons-material/FolderOpen";
import { useTranslation } from "react-i18next";
import { openRecordingsFolder, getDefaultRecordingsDir } from "../../hooks/useSip";
import { log } from "../../utils/log";
import { LiveCaptions } from "./LiveCaptions";
import { Transcription } from "./Transcription";

export function RecordingSettings() {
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
      <Transcription />
    </Box>
  );
}
