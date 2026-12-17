import { useEffect, useRef } from "react";
import { Box, Typography, alpha, useTheme } from "@mui/material";
import { useTranslation } from "react-i18next";
import { useCaptionsStore } from "../../stores/captionsStore";
import { captionNotice, type CaptionLine } from "../../utils/liveCaptions";

const EMPTY: CaptionLine[] = [];

/**
 * Live captions for one call. A polite live region: a screen reader reads each
 * new line when it is finished with what it was saying, and does not cut in.
 * Text is the theme's primary text on its own paper, which is the contrast
 * the rest of the call screen already meets.
 */
export function CaptionPanel({ callId }: { callId: string }) {
  const { t } = useTranslation();
  const theme = useTheme();
  const enabled = useCaptionsStore((s) => s.enabled);
  const lines = useCaptionsStore((s) => s.lines[callId]) ?? EMPTY;
  const code = useCaptionsStore((s) => s.notice[callId]);
  const stats = useCaptionsStore((s) => s.stats[callId]);
  const panel = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    // Scroll just the transcript. scrollIntoView can also scroll the caller
    // out of the call screen when the available height changes.
    if (panel.current) panel.current.scrollTop = panel.current.scrollHeight;
  }, [lines]);

  if (!enabled) return null;
  const noticeKey = code ? captionNotice(code) : null;
  const missed = (stats?.droppedFrames ?? 0) > 0 || (stats?.skippedChunks ?? 0) > 0;

  return (
    <Box
      ref={panel}
      role="log"
      aria-live="polite"
      aria-relevant="additions"
      aria-label={t("captions.panelTitle")}
      sx={{
        width: "100%",
        maxWidth: 420,
        flexShrink: 1,
        minHeight: 60,
        maxHeight: 112,
        overflowY: "auto",
        px: 1.5,
        py: 1,
        borderRadius: "12px",
        bgcolor: alpha(theme.palette.background.paper, 0.9),
        border: `1px solid ${theme.palette.divider}`,
      }}
    >
      {noticeKey ? (
        <Typography variant="body2" sx={{ color: "text.primary" }}>
          {t(noticeKey)}
        </Typography>
      ) : lines.length === 0 ? (
        <Typography variant="body2" sx={{ color: "text.secondary" }}>
          {t("captions.listening")}
        </Typography>
      ) : (
        lines.slice(-6).map((line) => (
          <Typography key={line.id} variant="body2" sx={{ color: "text.primary", lineHeight: 1.45 }}>
            <Box component="span" sx={{ color: "text.secondary", fontWeight: 600, mr: 0.75 }}>
              {line.speaker === "local" ? t("captions.you") : t("captions.them")}
            </Box>
            {line.text}
          </Typography>
        ))
      )}
      {missed && !noticeKey && (
        <Typography variant="caption" sx={{ display: "block", color: "text.secondary", mt: 0.5 }}>
          {t("captions.missed")}
        </Typography>
      )}
    </Box>
  );
}
