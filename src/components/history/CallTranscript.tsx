import { useEffect, useMemo, useState } from "react";
import { Box, Button, Chip, Typography, alpha, useTheme } from "@mui/material";
import NotesIcon from "@mui/icons-material/Notes";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/appStore";
import { useMessagingStore } from "../../stores/messagingStore";
import type { CallHistoryEntry } from "../../types/sip";
import {
  actionEntries,
  buildReminderIcs,
  followUpText,
  numberFromUri,
  plainActionText,
  summaryFrom,
  type ActionEntry,
} from "../../utils/insights";
import { threadKey } from "../../utils/messaging";
import { notifyError } from "../../stores/toastStore";
import { log } from "../../utils/log";

interface AiSegment {
  speaker: string;
  startMs: number;
  text: string;
}

interface AiInsight {
  callId: string;
  segments: AiSegment[];
  summaryHeadline: string | null;
  summaryPoints: string[];
  narrowband: boolean;
  actionItems?: unknown;
  degraded?: unknown;
}

/**
 * A call's transcript in its History detail: the summary when the build
 * makes one, the first lines otherwise, and the way to the full text in
 * Recordings. The summary's follow-ups come with one-click actions. Renders
 * nothing for a call without a transcript.
 */
export function CallTranscript({ entry }: { entry: CallHistoryEntry }) {
  const { t } = useTranslation();
  const theme = useTheme();
  const setCurrentView = useAppStore((s) => s.setCurrentView);
  const [insight, setInsight] = useState<AiInsight | null>(null);

  useEffect(() => {
    let live = true;
    const load = async () => {
      const available = await invoke<boolean>("ai_available").catch(() => false);
      if (!available || !live) return null;
      const own = await invoke<AiInsight | null>("ai_insight", { callId: entry.id }).catch(() => null);
      if (own || !entry.sipCallId) return own;
      return invoke<AiInsight | null>("ai_insight", { callId: entry.sipCallId }).catch(() => null);
    };
    load().then((i) => {
      if (live) setInsight(i);
    });
    return () => {
      live = false;
    };
  }, [entry.id, entry.sipCallId]);

  if (!insight) return null;
  const lines = insight.segments.slice(0, 3);
  return (
    <Box sx={{ display: "flex", gap: 2 }}>
      <NotesIcon sx={{ color: "primary.main" }} />
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Typography variant="body2" sx={{ fontWeight: 500 }}>
          {insight.summaryHeadline ?? t("history.transcript")}
        </Typography>
        {insight.summaryPoints.length > 0 ? (
          <Box component="ul" sx={{ m: 0, mt: 0.5, pl: 2.5 }}>
            {insight.summaryPoints.map((p, i) => (
              <Typography key={i} component="li" variant="caption" sx={{ color: "text.secondary", display: "list-item" }}>
                {p}
              </Typography>
            ))}
          </Box>
        ) : (
          <Box sx={{ mt: 0.5, p: 1, borderRadius: "8px", bgcolor: alpha(theme.palette.text.primary, 0.03) }}>
            {lines.length === 0 ? (
              <Typography variant="caption" sx={{ color: "text.disabled" }}>{t("transcription.noSpeech")}</Typography>
            ) : (
              lines.map((seg, i) => (
                <Typography key={i} variant="caption" sx={{ display: "block", color: "text.secondary" }} noWrap>
                  <Box component="span" sx={{ fontWeight: 600, mr: 0.5 }}>
                    {seg.speaker === "local" ? t("recordings.you") : t("recordings.caller")}
                  </Box>
                  {seg.text}
                </Typography>
              ))
            )}
          </Box>
        )}
        <FollowUps entry={entry} insight={insight} />
        <Button size="small" onClick={() => setCurrentView("recordings")} sx={{ mt: 0.5, ml: -1, textTransform: "none" }}>
          {t("history.openInRecordings")}
        </Button>
      </Box>
    </Box>
  );
}

/** The summary's action items, and what can be done with them. */
function FollowUps({ entry, insight }: { entry: CallHistoryEntry; insight: AiInsight }) {
  const { t } = useTranslation();
  const messaging = useMessagingStore((s) => s.byAccount[entry.accountId]);
  const [copied, setCopied] = useState(false);

  const summary = useMemo(() => summaryFrom(insight), [insight]);
  // The call's own day is what "tomorrow" and weekdays are read against.
  const entries = useMemo(
    () => actionEntries(summary.items, new Date(entry.startTime)),
    [summary.items, entry.startTime],
  );
  if (entries.length === 0 && !summary.degraded) return null;

  const number = numberFromUri(entry.remoteUri);
  const inbox = messaging?.inboxes.find((i) => i.enabled);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(plainActionText(entries));
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch (e) {
      log.error("[insights] copy failed:", e);
      notifyError(t("insights.copyFailed"));
    }
  };

  // Opens the composer prefilled. Nothing is sent: the user reads it and sends.
  const sendText = () => {
    if (!inbox || !number) return;
    const key = threadKey(entry.accountId, inbox.did_id, number);
    const app = useAppStore.getState();
    const messagingState = useMessagingStore.getState();
    const existing = messagingState.drafts[key]?.body ?? "";
    const body = followUpText(t("insights.followUpOpening"), entries);
    messagingState.setDraft(key, { body: existing.trim() ? `${existing}\n${body}` : body });
    app.setActiveAccount(entry.accountId);
    messagingState.setRequested({ accountId: entry.accountId, didId: inbox.did_id, number });
    app.setCurrentView("messages");
  };

  const reminder = async (item: ActionEntry, index: number) => {
    try {
      const contents = buildReminderIcs(item, {
        uid: `${entry.id}-${index}@aria.local`,
        now: new Date(),
        description: t("insights.reminderFrom", { date: new Date(entry.startTime).toLocaleDateString() }),
      });
      await invoke("open_calendar_file", { fileName: `aria-${entry.id}-${index}`, contents });
    } catch (e) {
      log.error("[insights] reminder failed:", e);
      notifyError(t("insights.reminderFailed"));
    }
  };

  return (
    <Box sx={{ mt: 1.5 }}>
      <Typography variant="overline" sx={{ color: "text.secondary", display: "block" }}>
        {t("insights.followUps")}
      </Typography>
      {summary.degraded && (
        <Typography variant="caption" sx={{ color: "text.secondary", display: "block", mb: 0.5 }}>
          {t("insights.degraded")}
        </Typography>
      )}
      <Box component="ul" sx={{ m: 0, pl: 2.5 }}>
        {entries.map((item, i) => (
          <Box component="li" key={i} sx={{ display: "list-item", mb: 0.5 }}>
            <Typography variant="caption" sx={{ display: "block", color: "text.primary" }}>
              {item.text}
            </Typography>
            <Box sx={{ display: "flex", gap: 0.5, flexWrap: "wrap", alignItems: "center" }}>
              {item.dueText && <Chip size="small" variant="outlined" label={item.dueText} />}
              {item.phone && <Chip size="small" variant="outlined" label={item.phone} />}
              {item.due && (
                <Button size="small" sx={{ textTransform: "none", minWidth: 0 }} onClick={() => void reminder(item, i)}>
                  {t("insights.addReminder")}
                </Button>
              )}
            </Box>
          </Box>
        ))}
      </Box>
      <Box sx={{ display: "flex", gap: 1, flexWrap: "wrap", mt: 0.5 }}>
        {entries.length > 0 && (
          <Button size="small" variant="outlined" onClick={() => void copy()}>
            {copied ? t("insights.copied") : t("insights.copy")}
          </Button>
        )}
        {entries.length > 0 && number && (
          <Button
            size="small"
            variant="outlined"
            disabled={!inbox}
            title={inbox ? undefined : t("insights.noTexting")}
            onClick={sendText}
          >
            {t("insights.sendText")}
          </Button>
        )}
      </Box>
    </Box>
  );
}
