import { useState, useEffect, useCallback, useMemo } from "react";
import {
  Box,
  Typography,
  Button,
  LinearProgress,
  ListItemButton,
  CircularProgress,
  IconButton,
  Dialog,
  DialogTitle,
  DialogContent,
  DialogActions,
} from "@mui/material";
import DeleteIcon from "@mui/icons-material/Delete";
import DownloadIcon from "@mui/icons-material/Download";
import CloseIcon from "@mui/icons-material/Close";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useTranslation } from "react-i18next";
import { SettingsSwitch } from "./SettingsSwitch";
import { log } from "../../utils/log";

/** The standard downloads, which are built with transcription. */
const STANDARD_DOWNLOAD_URL = "https://aria-softphone.com";

interface AiModel {
  id: string;
  displayName: string;
  kind: string;
  sizeBytes: number;
  available: boolean;
  unavailableReason: string | null;
  installed: boolean;
}

interface AiDownloadProgress {
  modelId: string;
  downloadedBytes: number;
  totalBytes: number;
  state: string;
  error: string | null;
}

interface AiSegment {
  speaker: string;
  startMs: number;
  endMs: number;
  text: string;
}

interface AiInsight {
  callId: string;
  createdAt: number;
  durationSecs: number;
  segments: AiSegment[];
  language: string | null;
  summaryHeadline: string | null;
  summaryPoints: string[];
  status: string;
  narrowband: boolean;
}

interface AiInsightSummary {
  callId: string;
  createdAt: number;
  durationSecs: number;
  status: string;
}

function humanBytes(n: number): string {
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(1)} GB`;
  if (n >= 1_000_000) return `${Math.round(n / 1_000_000)} MB`;
  return `${Math.round(n / 1000)} KB`;
}

/**
 * On-device transcription: manage models, opt in, and read past transcripts.
 *
 * Transcription runs on this machine against the call recording that is already
 * written to disk, so nothing is uploaded and nothing extra happens during a
 * call.
 */
export function Transcription({ view }: { view: "models" | "transcripts" }) {
  const { t, i18n } = useTranslation();
  const dateTime = useMemo(() => new Intl.DateTimeFormat(i18n.language, {
    dateStyle: "medium", timeStyle: "short",
  }), [i18n.language]);
  const formatTimestamp = (seconds: number) => dateTime.format(seconds * 1000);

  const [supported, setSupported] = useState<boolean | null>(null);
  const [models, setModels] = useState<AiModel[]>([]);
  const [progress, setProgress] = useState<Record<string, AiDownloadProgress>>({});
  const [autoTranscribe, setAutoTranscribe] = useState(false);
  const [insights, setInsights] = useState<AiInsightSummary[]>([]);
  const [open, setOpen] = useState<AiInsight | null>(null);
  const [removing, setRemoving] = useState<AiInsightSummary | null>(null);
  const [error, setError] = useState<string | null>(null);

  const sttInstalled = models.some((m) => m.kind === "stt" && m.installed);

  const refresh = useCallback(async () => {
    try {
      // Reading past calls is separate from changing a download preference.
      if (view === "transcripts") {
        setInsights(await invoke<AiInsightSummary[]>("ai_insights", { limit: 100, offset: 0 }));
      } else {
        const [m, a] = await Promise.all([
          invoke<AiModel[]>("ai_models"),
          invoke<boolean>("ai_auto_transcribe"),
        ]);
        setModels(m);
        setAutoTranscribe(a);
      }
    } catch (e) {
      setError(String(e));
    }
  }, [view]);

  useEffect(() => {
    let cancelled = false;
    invoke<boolean>("ai_available")
      .then((ok) => {
        if (cancelled) return;
        setSupported(ok);
        if (ok) void refresh();
      })
      .catch(() => { if (!cancelled) setSupported(false); });
    return () => { cancelled = true; };
  }, [refresh]);

  // Downloads report progress by polling rather than pushing, so this is the
  // UI's own timer. It stops as soon as nothing is in flight.
  useEffect(() => {
    if (!supported || view !== "models") return;
    const pending = models.filter((m) => !m.installed);
    if (pending.length === 0) return;

    const timer = setInterval(() => {
      void (async () => {
        const next: Record<string, AiDownloadProgress> = {};
        let anyCompleted = false;
        for (const m of pending) {
          const p = await invoke<AiDownloadProgress | null>("ai_download_progress", {
            modelId: m.id,
          }).catch(() => null);
          if (p) {
            next[m.id] = p;
            if (p.state === "completed") anyCompleted = true;
          }
        }
        setProgress(next);
        if (anyCompleted) void refresh();
      })();
    }, 1000);
    return () => clearInterval(timer);
  }, [supported, models, refresh, view]);

  const toggleAuto = async (on: boolean) => {
    setAutoTranscribe(on);
    try {
      await invoke("ai_set_auto_transcribe", { enabled: on });
    } catch (e) {
      setError(String(e));
      setAutoTranscribe(!on);
    }
  };

  const deleteModel = async (id: string) => {
    try {
      await invoke("ai_delete_model", { modelId: id });
      const m = await invoke<AiModel[]>("ai_models");
      setModels(m);
      // Without a speech model there is nothing to transcribe with, so leaving
      // the switch on would be a promise the app cannot keep.
      if (!m.some((x) => x.kind === "stt" && x.installed) && autoTranscribe) {
        await toggleAuto(false);
      }
    } catch (e) {
      setError(String(e));
    }
  };

  if (supported === null) {
    return <CircularProgress size={24} sx={{ m: 3 }} />;
  }

  if (!supported) {
    return (
      <Box sx={{ p: 2, display: "flex", flexDirection: "column", gap: 1.5, alignItems: "flex-start" }}>
        <Typography variant="body2" sx={{ color: "text.secondary" }}>
          {t("transcription.unsupported")}
        </Typography>
        <Typography variant="body2" sx={{ color: "text.secondary" }}>
          {t("transcription.unsupportedWhy")}
        </Typography>
        <Button
          size="small"
          variant="outlined"
          onClick={() => {
            openUrl(STANDARD_DOWNLOAD_URL).catch((e) => log.error("[Transcription] Could not open link:", e));
          }}
        >
          {t("transcription.unsupportedFollow")}
        </Button>
      </Box>
    );
  }

  if (view === "models") {
    return (
      <Box sx={{ display: "flex", flexDirection: "column", gap: 1.5, pt: 1 }}>
        <Typography variant="body2" sx={{ color: "text.secondary" }}>
          {t("transcription.intro")}
        </Typography>

        {error && (
          <Typography variant="body2" color="error">
            {error}
          </Typography>
        )}

        <SettingsSwitch
          id="transcribe-recordings"
          label={t("transcription.autoTitle")}
          hint={sttInstalled ? t("transcription.autoNote") : t("transcription.autoNeedsModel")}
          checked={autoTranscribe && sttInstalled}
          disabled={!sttInstalled}
          onChange={(on) => void toggleAuto(on)}
        />

        <Typography variant="subtitle2">{t("transcription.models")}</Typography>
        {models.map((m) => {
          const p = progress[m.id];
          const downloading = p && (p.state === "downloading" || p.state === "queued" || p.state === "verifying");
          return (
            <Box key={m.id} sx={{ display: "flex", flexDirection: "column", gap: 0.5 }}>
              <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                <Box sx={{ minWidth: 0, overflowWrap: "anywhere" }}>
                  <Typography variant="body2">{m.displayName}</Typography>
                  <Typography variant="caption" sx={{ color: "text.secondary" }}>
                    {(m.kind === "llm" ? t("transcription.kindSummaries") : t("transcription.kindSpeech")) +
                      " · " +
                      humanBytes(m.sizeBytes)}
                    {m.unavailableReason ? ` · ${m.unavailableReason}` : ""}
                  </Typography>
                </Box>
                {m.installed ? (
                  <IconButton size="small" aria-label={`${t("common.delete")} ${m.displayName}`} onClick={() => void deleteModel(m.id)}>
                    <DeleteIcon fontSize="small" />
                  </IconButton>
                ) : downloading ? (
                  <Button
                    size="small"
                    onClick={() => void invoke("ai_cancel_download", { modelId: m.id })}
                  >
                    {t("transcription.cancel")}
                  </Button>
                ) : (
                  <Button
                    size="small"
                    startIcon={<DownloadIcon />}
                    disabled={!m.available}
                    onClick={() => void invoke("ai_start_download", { modelId: m.id })}
                  >
                    {t("transcription.download")}
                  </Button>
                )}
              </Box>
              {downloading && p.totalBytes > 0 && (
                <LinearProgress
                  aria-label={m.displayName}
                  variant="determinate"
                  value={(p.downloadedBytes / p.totalBytes) * 100}
                />
              )}
              {p?.error && (
                <Typography variant="caption" color="error">
                  {p.error}
                </Typography>
              )}
            </Box>
          );
        })}
      </Box>
    );
  }

  return (
    <Box sx={{ display: "flex", flexDirection: "column", gap: 1, pt: 1 }}>
      {error && <Typography variant="body2" color="error">{error}</Typography>}
      {insights.length === 0 && !error && (
        <Typography variant="caption" color="text.secondary">
          {t("transcription.noTranscripts")}
        </Typography>
      )}
      {insights.map((row) => (
        <Box key={row.callId} sx={{ display: "flex", alignItems: "center", gap: 0.5 }}>
          <ListItemButton
            component="button"
            type="button"
            sx={{ px: 1, py: 0.75, borderRadius: "10px", flexDirection: "column", alignItems: "flex-start" }}
            onClick={() => {
              void invoke<AiInsight | null>("ai_insight", { callId: row.callId })
                .then(setOpen)
                .catch(e => setError(String(e)));
            }}
          >
            <Typography component="span" variant="body2">{formatTimestamp(row.createdAt)}</Typography>
            <Typography component="span" variant="caption" color="text.secondary">
              {Math.floor(row.durationSecs / 60)}:{String(row.durationSecs % 60).padStart(2, "0")}
              {row.status !== "complete" && ` · ${row.status}`}
            </Typography>
          </ListItemButton>
          <IconButton
            size="small"
            color="default"
            aria-label={`${t("common.delete")} ${formatTimestamp(row.createdAt)}`}
            onClick={() => setRemoving(row)}
          >
            <DeleteIcon fontSize="small" />
          </IconButton>
        </Box>
      ))}
      <Dialog open={!!removing} onClose={() => setRemoving(null)} aria-labelledby="delete-transcript">
        <DialogTitle id="delete-transcript">{t("transcription.deleteTitle")}</DialogTitle>
        <DialogContent>{removing && formatTimestamp(removing.createdAt)}</DialogContent>
        <DialogActions>
          <Button autoFocus onClick={() => setRemoving(null)}>{t("common.cancel")}</Button>
          <Button color="error" onClick={() => {
            if (!removing) return;
            void invoke("ai_delete_insight", { callId: removing.callId })
              .then(() => refresh())
              .catch(e => setError(String(e)));
            setRemoving(null);
          }}>{t("common.delete")}</Button>
        </DialogActions>
      </Dialog>

      <Dialog open={open !== null} onClose={() => setOpen(null)} fullWidth maxWidth="sm">
        <DialogTitle sx={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          {open ? formatTimestamp(open.createdAt) : ""}
          <IconButton size="small" aria-label={t("transcription.close")} onClick={() => setOpen(null)}>
            <CloseIcon fontSize="small" />
          </IconButton>
        </DialogTitle>
        <DialogContent dividers>
          {/* An 8 kHz call is materially less accurate, and the user has to be
              told rather than left to wonder why the text is rough. */}
          {open?.narrowband && (
            <Typography variant="caption" sx={{ color: "text.secondary", display: "block", mb: 1 }}>
              {t("transcription.narrowband")}
            </Typography>
          )}
          {open?.summaryHeadline && (
            <Box sx={{ mb: 2 }}>
              <Typography variant="body2" sx={{ fontWeight: 600 }}>
                {open.summaryHeadline}
              </Typography>
              {open.summaryPoints.map((pt, i) => (
                <Typography key={i} variant="body2">
                  • {pt}
                </Typography>
              ))}
            </Box>
          )}
          {open?.segments.length === 0 && (
            <Typography variant="body2" sx={{ color: "text.secondary" }}>
              {t("transcription.noSpeech")}
            </Typography>
          )}
          {open?.segments.map((s, i) => (
            <Typography key={i} variant="body2" sx={{ mb: 0.5 }}>
              {s.text}
            </Typography>
          ))}
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setOpen(null)}>{t("transcription.close")}</Button>
        </DialogActions>
      </Dialog>
    </Box>
  );
}
