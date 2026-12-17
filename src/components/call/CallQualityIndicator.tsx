/**
 * The call screen's quality indicator and the stats panel it opens: the same
 * figures, warnings and "Copy stats" as the phones' in-call stats sheet,
 * including the warning that the computer is too busy for clean audio.
 */
import { useState } from "react";
import {
  Box,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Tooltip,
  Typography,
  alpha,
  useTheme,
  type Theme,
} from "@mui/material";
import SignalCellularAltIcon from "@mui/icons-material/SignalCellularAlt";
import SignalCellularAlt2BarIcon from "@mui/icons-material/SignalCellularAlt2Bar";
import SignalCellularAlt1BarIcon from "@mui/icons-material/SignalCellularAlt1Bar";
import SignalCellularConnectedNoInternet0BarIcon from "@mui/icons-material/SignalCellularConnectedNoInternet0Bar";
import WarningAmberRoundedIcon from "@mui/icons-material/WarningAmberRounded";
import ContentCopyIcon from "@mui/icons-material/ContentCopy";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import {
  hasWarning,
  hints,
  kilohertz,
  oneDecimal,
  sinceLastPacket,
  snapshotText,
  warns,
  whole,
  duration,
  type CallHealth,
  type CallQuality,
  type StatsHint,
  type StatsRow,
} from "../../utils/callHealth";
import type { CallHealthReading } from "../../hooks/useCallHealth";

function qualityColor(theme: Theme, quality: CallQuality): string {
  const dark = theme.palette.mode === "dark";
  switch (quality) {
    case "good":
      return dark ? theme.palette.success.main : theme.palette.success.dark;
    case "fair":
      return dark ? theme.palette.warning.main : theme.palette.warning.dark;
    case "poor":
      return dark ? theme.palette.error.main : theme.palette.error.dark;
    default:
      return theme.palette.text.secondary;
  }
}

function QualityIcon({ quality, color }: { quality: CallQuality; color: string }) {
  const sx = { fontSize: 14, color };
  switch (quality) {
    case "good":
      return <SignalCellularAltIcon sx={sx} />;
    case "fair":
      return <SignalCellularAlt2BarIcon sx={sx} />;
    case "poor":
      return <SignalCellularAlt1BarIcon sx={sx} />;
    default:
      return <SignalCellularConnectedNoInternet0BarIcon sx={sx} />;
  }
}

/** "Good (MOS 4.3)", or "Not rated yet". */
function useQualityLabel() {
  const { t, i18n } = useTranslation();
  return (health: CallHealth) => {
    if (health.quality === "unknown") return t("callStats.quality.unknown");
    const name = t(`callStats.quality.${health.quality}`);
    return health.mos != null
      ? t("callStats.qualityMos", { quality: name, mos: oneDecimal(health.mos, i18n.language) })
      : name;
  };
}

/**
 * The pill beside the encryption one: bars for the rating, and a warning
 * mark when something needs attention (the computer is busy, loss is high).
 * Opens the stats panel. Shows "Waiting for audio stats" until the first read.
 */
export function CallQualityIndicator({ reading }: { reading: CallHealthReading | null }) {
  const { t } = useTranslation();
  const theme = useTheme();
  const [open, setOpen] = useState(false);
  const qualityLabel = useQualityLabel();

  const health = reading?.health ?? null;
  const quality: CallQuality = health?.quality ?? "unknown";
  const list = health ? hints(health, reading?.recentMicGaps ?? null, reading?.busy) : [];
  const warning = hasWarning(list);
  const color = qualityColor(theme, quality);
  const label = health ? qualityLabel(health) : t("callStats.waiting");
  // The first fault, so a glance at the tooltip says what is wrong.
  const firstFault = list.find((h) => h !== "notEncrypted" && h !== "audioPaused");
  const tooltip = firstFault ? t(`callStats.hint.${firstFault}`) : t("callStats.open");
  const amber = theme.palette.mode === "dark" ? theme.palette.warning.main : theme.palette.warning.dark;

  return (
    <>
      <Tooltip title={tooltip} placement="bottom">
        <Box
          component="button"
          type="button"
          onClick={() => setOpen(true)}
          aria-label={`${t("callStats.open")}: ${label}${firstFault ? `. ${t(`callStats.hint.${firstFault}`)}` : ""}`}
          data-quality={quality}
          data-warning={warning ? "true" : undefined}
          sx={{
            display: "inline-flex",
            alignItems: "center",
            gap: 0.5,
            px: 1.2,
            py: 0.3,
            borderRadius: "12px",
            minHeight: 24,
            font: "inherit",
            cursor: "pointer",
            bgcolor: alpha(color, 0.1),
            border: "1px solid",
            borderColor: alpha(warning ? amber : color, 0.3),
            color,
            flexShrink: 0,
            transition: "all 0.2s ease",
            "&:hover": { bgcolor: alpha(color, 0.18) },
            "&:focus-visible": { outline: `2px solid ${theme.palette.primary.main}`, outlineOffset: 2 },
          }}
        >
          <QualityIcon quality={quality} color={color} />
          <Typography
            variant="caption"
            sx={{ fontSize: "0.68rem", fontWeight: 600, letterSpacing: "0.02em", lineHeight: 1.2, color }}
          >
            {health && health.quality !== "unknown"
              ? t(`callStats.quality.${health.quality}`)
              : t("callStats.title")}
          </Typography>
          {warning && <WarningAmberRoundedIcon sx={{ fontSize: 13, color: amber }} aria-hidden />}
        </Box>
      </Tooltip>
      <CallStatsDialog open={open} onClose={() => setOpen(false)} reading={reading} />
    </>
  );
}

function Row({ row, label, value, warn }: { row: StatsRow; label: string; value: string; warn?: boolean }) {
  const theme = useTheme();
  const amber = theme.palette.mode === "dark" ? theme.palette.warning.main : theme.palette.warning.dark;
  return (
    <Box
      sx={{ display: "flex", justifyContent: "space-between", alignItems: "baseline", gap: 2, py: 0.6 }}
      data-row={row}
      data-warn={warn ? "true" : undefined}
    >
      <Typography variant="body2" sx={{ color: "text.secondary", fontSize: "0.8rem", flexShrink: 0 }}>
        {label}
      </Typography>
      <Typography
        variant="body2"
        sx={{
          fontSize: "0.8rem",
          fontWeight: 500,
          textAlign: "right",
          fontVariantNumeric: "tabular-nums",
          color: warn ? amber : "text.primary",
          wordBreak: "break-word",
        }}
      >
        {value}
      </Typography>
    </Box>
  );
}

/** The rows, in the phones' order, as (row, label, value). */
function useRows() {
  const { t, i18n } = useTranslation();
  const qualityLabel = useQualityLabel();
  const lang = i18n.language;
  return (h: CallHealth, busy: boolean): Array<[StatsRow, string, string]> => {
    const ms = (v: number) => t("callStats.ms", { value: oneDecimal(v, lang) });
    const since = sinceLastPacket(h.msSinceLastPacket, lang);
    const measuring = t("callStats.measuring");
    return [
      ["quality", t("callStats.row.quality"), qualityLabel(h)],
      ["codec", t("callStats.row.codec"), t("callStats.codecValue", { codec: h.codec, khz: kilohertz(h.clockRate, lang) })],
      ["encrypted", t("callStats.row.encrypted"), h.encrypted ? t("callStats.yes") : t("callStats.no")],
      [
        "lossIn",
        t("callStats.row.lossIn"),
        t("callStats.lossInValue", {
          recent: oneDecimal(h.recentLossPercent, lang),
          whole: oneDecimal(h.lossPercent, lang),
        }),
      ],
      [
        "lossOut",
        t("callStats.row.lossOut"),
        h.remoteLossPercent != null
          ? t("callStats.lossOutValue", { percent: oneDecimal(h.remoteLossPercent, lang) })
          : t("callStats.notMeasured"),
      ],
      ["jitter", t("callStats.row.jitter"), ms(h.jitterMs)],
      [
        "packetRate",
        t("callStats.row.packetRate"),
        t("callStats.packetRateValue", {
          sent: h.sentPerSecond != null ? whole(h.sentPerSecond, lang) : measuring,
          received: h.receivedPerSecond != null ? whole(h.receivedPerSecond, lang) : measuring,
        }),
      ],
      [
        "lastPacket",
        t("callStats.row.lastPacket"),
        since == null
          ? t("callStats.noneYet")
          : since.seconds
            ? t("callStats.secondsAgo", { value: since.value })
            : t("callStats.msAgo", { value: since.value }),
      ],
      [
        "micGaps",
        t("callStats.row.micGaps"),
        t("callStats.micGapsValue", { gaps: whole(h.micGaps, lang), frames: whole(h.packetsSent, lang) }),
      ],
      [
        "deviceLoad",
        t("callStats.row.deviceLoad"),
        h.cpuPercent != null
          ? t("callStats.deviceLoadValue", {
              state: busy ? t("callStats.deviceBusy") : t("callStats.deviceNormal"),
              late: whole(h.lateSends, lang),
              cpu: whole(h.cpuPercent, lang),
            })
          : t("callStats.deviceLoadValueNoCpu", {
              state: busy ? t("callStats.deviceBusy") : t("callStats.deviceNormal"),
              late: whole(h.lateSends, lang),
            }),
      ],
      ["roundTrip", t("callStats.row.roundTrip"), h.rttMs != null ? ms(h.rttMs) : t("callStats.notMeasured")],
      [
        "mediaServer",
        t("callStats.row.mediaServer"),
        t("callStats.mediaServerValue", { address: h.remoteAddress, port: h.localPort }),
      ],
      ["duration", t("callStats.row.duration"), duration(h.durationSecs)],
    ];
  };
}

function HintList({ list }: { list: StatsHint[] }) {
  const { t } = useTranslation();
  const theme = useTheme();
  if (list.length === 0) return null;
  return (
    <Box role="status" sx={{ display: "flex", flexDirection: "column", gap: 0.75, mb: 1.5 }}>
      {list.map((hint) => {
        const info = hint === "audioPaused";
        const palette = info ? theme.palette.info : theme.palette.warning;
        const color = theme.palette.mode === "dark" ? palette.main : palette.dark;
        return (
          <Box
            key={hint}
            data-hint={hint}
            sx={{
              display: "flex",
              gap: 1,
              alignItems: "flex-start",
              px: 1.25,
              py: 0.75,
              borderRadius: "10px",
              bgcolor: alpha(palette.main, 0.1),
              border: `1px solid ${alpha(palette.main, 0.25)}`,
            }}
          >
            <WarningAmberRoundedIcon sx={{ fontSize: 16, color, mt: "1px" }} aria-hidden />
            <Typography variant="body2" sx={{ fontSize: "0.8rem", color }}>
              {t(`callStats.hint.${hint}`)}
            </Typography>
          </Box>
        );
      })}
    </Box>
  );
}

/** The panel's content: the warnings and every figure, or a wait message. */
export function CallStatsBody({ reading }: { reading: CallHealthReading | null }) {
  const { t } = useTranslation();
  const rows = useRows();
  const health = reading?.health ?? null;
  if (!health) {
    return (
      <Typography variant="body2" sx={{ color: "text.secondary", py: 2 }}>
        {t("callStats.waiting")}
      </Typography>
    );
  }
  const busy = reading?.busy ?? false;
  const list = hints(health, reading?.recentMicGaps ?? null, busy);
  return (
    <>
      <HintList list={list} />
      {rows(health, busy).map(([row, label, value]) => (
        <Row key={row} row={row} label={label} value={value} warn={warns(row, health, list)} />
      ))}
      <Typography variant="caption" sx={{ display: "block", color: "text.secondary", mt: 1.5 }}>
        {t("callStats.footnote")}
      </Typography>
    </>
  );
}

/** The stats panel: warnings, every figure, and "Copy stats" for support. */
export function CallStatsDialog({
  open,
  onClose,
  reading,
}: {
  open: boolean;
  onClose: () => void;
  reading: CallHealthReading | null;
}) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const health = reading?.health ?? null;
  const busy = reading?.busy ?? false;
  const recentMicGaps = reading?.recentMicGaps ?? null;

  const copy = async () => {
    if (!health) return;
    let appVersion = "unknown";
    let os = "unknown";
    try {
      const info = await invoke<{ version: string; os: string; arch: string }>("get_app_info");
      appVersion = info.version;
      os = `${info.os} ${info.arch}`;
    } catch {
      // The snapshot is still worth having without the version.
    }
    const text = snapshotText(health, {
      recentMicGaps,
      busy,
      takenAt: new Date().toISOString(),
      appVersion,
      os,
    });
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 2_000);
    } catch {
      // Clipboard refused; nothing to undo.
    }
  };

  return (
    <Dialog open={open} onClose={onClose} fullWidth maxWidth="xs" aria-labelledby="call-stats-title">
      <DialogTitle id="call-stats-title" sx={{ pb: 1 }}>
        {t("callStats.title")}
      </DialogTitle>
      <DialogContent dividers sx={{ py: 1.5 }}>
        <CallStatsBody reading={reading} />
      </DialogContent>
      <DialogActions>
        <Button startIcon={<ContentCopyIcon />} onClick={() => void copy()} disabled={!health}>
          {copied ? t("callStats.copied") : t("callStats.copy")}
        </Button>
        <Button onClick={onClose}>{t("common.close")}</Button>
      </DialogActions>
    </Dialog>
  );
}
