/**
 * AgentScreen.tsx — one agent, full screen: see where it is and steer it.
 *
 * The app bar names the agent, its machine and what it is doing. Under it,
 * when the agent asked something or offered next steps (`okena_report_status`),
 * a strip shows the question and one button per suggestion, which sends that
 * instruction to the agent. The body is the agent's Claude chat — transcript,
 * open dialogs and a composer — for a `claude` connected to Okena, else its
 * terminal with the key toolbar; the switch flips between them.
 *
 * The agent may run on any paired machine: everything here takes the open
 * agent's connection, not the workspace's. Android back returns to the list.
 */

import React, { useEffect, useRef, useState } from 'react';
import {
  BackHandler,
  KeyboardAvoidingView,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { ClaudeChat } from '../components/ClaudeChat';
import { Icon } from '../components/Icon';
import { KeyToolbar } from '../components/KeyToolbar';
import { KeyModifiers } from '../components/keyInput';
import { TerminalPane, type TerminalPaneHandle } from '../components/TerminalPane';
import { useTerminalFonts } from '../components/useTerminalFonts';
import { ACTIVITY_LABELS, activityTone, agentSubtitle } from '../models/agentList';
import type { AgentRow, ConnId, OkenaNative, TerminalId } from '../native/okena';
import { getOkenaNative } from '../native/okena';
import { findOpenRow, useAgentsStore } from '../state/agentsStore';
import { OkenaColors } from '../theme';
import { TONE_COLORS } from './AgentsScreen';

/** How often the screen rereads whether the agent is a connected `claude`. */
const CLAUDE_POLL_MS = 2000;

/** Send `text` to the agent as a prompt: through Claude remote when it is a
 * connected `claude`, else typed into its terminal and entered. */
export async function sendToAgent(
  native: Pick<OkenaNative, 'claudeSendPrompt' | 'sendText' | 'sendSpecialKey'>,
  connId: ConnId,
  terminalId: TerminalId,
  text: string,
  claude: boolean,
): Promise<void> {
  if (claude) {
    await native.claudeSendPrompt(connId, terminalId, text);
    return;
  }
  await native.sendText(connId, terminalId, text);
  await native.sendSpecialKey(connId, terminalId, 'Enter');
}

/** Whether `terminalId` runs a `claude` connected to Okena, and its open dialogs. */
function useClaude(
  native: OkenaNative | null,
  connId: ConnId,
  terminalId: TerminalId,
): { claude: boolean; dialogs: number } {
  const [state, setState] = useState({ claude: false, dialogs: 0 });
  useEffect(() => {
    if (!native) return;
    const read = () => {
      const claude = native.getClaudeSessions(connId).includes(terminalId);
      const dialogs = native.getClaudeDialogCounts(connId)[terminalId] ?? 0;
      setState((prev) =>
        prev.claude === claude && prev.dialogs === dialogs ? prev : { claude, dialogs },
      );
    };
    read();
    const timer = setInterval(read, CLAUDE_POLL_MS);
    return () => clearInterval(timer);
  }, [native, connId, terminalId]);
  return state;
}

export const AgentScreen: React.FC = () => {
  const machines = useAgentsStore((s) => s.machines);
  const open = useAgentsStore((s) => s.open);
  const closeAgent = useAgentsStore((s) => s.closeAgent);
  const found = findOpenRow(machines, open);
  // The last row seen: the agent stays on screen while a poll misses it.
  const lastRow = useRef<AgentRow | null>(null);
  if (found) lastRow.current = found.row;
  const row = found?.row ?? lastRow.current;

  useEffect(() => {
    const sub = BackHandler.addEventListener('hardwareBackPress', () => {
      closeAgent();
      return true;
    });
    return () => sub.remove();
  }, [closeAgent]);

  if (!open || !row) return null;
  return (
    <AgentView
      connId={open.connId}
      terminalId={open.terminalId}
      row={row}
      machine={found?.machine.label ?? ''}
      gone={found === null}
      onBack={closeAgent}
    />
  );
};

const AgentView: React.FC<{
  connId: ConnId;
  terminalId: TerminalId;
  row: AgentRow;
  machine: string;
  gone: boolean;
  onBack: () => void;
}> = ({ connId, terminalId, row, machine, gone, onBack }) => {
  const [native] = useState<OkenaNative | null>(() => {
    try {
      return getOkenaNative();
    } catch {
      return null;
    }
  });
  const insets = useSafeAreaInsets();
  const fonts = useTerminalFonts();
  const modifiers = useRef(new KeyModifiers()).current;
  const paneRef = useRef<TerminalPaneHandle>(null);
  const { claude, dialogs } = useClaude(native, connId, terminalId);
  // Chat once it is known to be a connected `claude`, until the user picks.
  const [picked, setPicked] = useState<'chat' | 'terminal' | null>(null);
  const view = picked ?? (claude || dialogs > 0 ? 'chat' : 'terminal');
  const [sent, setSent] = useState<string | null>(null);

  const color = TONE_COLORS[activityTone(row.activity)];
  const subtitle = [machine, agentSubtitle(row)].filter(Boolean).join(' · ');

  const send = (text: string) => {
    if (!native) return;
    setSent(text);
    void sendToAgent(native, connId, terminalId, text, claude)
      .catch(() => setSent(null))
      .finally(() => setTimeout(() => setSent(null), 2500));
  };

  const steer = row.question || row.suggestions.length > 0;

  return (
    <View style={styles.root}>
      <View style={styles.appBar}>
        <Pressable
          hitSlop={8}
          style={styles.back}
          onPress={onBack}
          accessibilityRole="button"
          accessibilityLabel="Back to agents"
        >
          <Icon name="chevronLeft" size={22} color={OkenaColors.textPrimary} />
        </Pressable>
        <View style={styles.titleBlock}>
          <Text style={styles.title} numberOfLines={1}>
            {row.name}
          </Text>
          <View style={styles.metaRow}>
            <View style={[styles.dot, { backgroundColor: gone ? OkenaColors.textTertiary : color }]} />
            <Text style={[styles.activity, { color: gone ? OkenaColors.textTertiary : color }]}>
              {gone ? 'closed' : ACTIVITY_LABELS[row.activity]}
            </Text>
            <Text style={styles.subtitle} numberOfLines={1}>
              {subtitle}
            </Text>
          </View>
        </View>
        {row.tier === 'needs_you' && !gone && native ? (
          <Pressable
            hitSlop={8}
            style={styles.settle}
            onPress={() => {
              native
                .settleAgent(connId, row.sessionId, row.pane ? terminalId : undefined)
                .catch((e: unknown) => console.warn('settle failed', e));
            }}
            accessibilityRole="button"
            accessibilityLabel="Settle"
            accessibilityHint="Out of Needs you until the agent does something new"
          >
            <Text style={styles.settleText}>Settle</Text>
          </Pressable>
        ) : null}
        {claude || dialogs > 0 ? (
          <View style={styles.switch} accessibilityRole="tablist">
            {(['chat', 'terminal'] as const).map((v) => (
              <Pressable
                key={v}
                hitSlop={4}
                style={[styles.segment, view === v && styles.segmentActive]}
                onPress={() => setPicked(v)}
                accessibilityRole="tab"
                accessibilityLabel={v === 'chat' ? 'Chat' : 'Terminal'}
                accessibilityState={{ selected: view === v }}
              >
                <Icon
                  name={v === 'chat' ? 'chat' : 'prompt'}
                  size={16}
                  color={view === v ? OkenaColors.textPrimary : OkenaColors.textTertiary}
                />
              </Pressable>
            ))}
          </View>
        ) : null}
      </View>

      {steer ? (
        <View style={styles.steer}>
          {row.question ? <Text style={styles.question}>{row.question}</Text> : null}
          {row.status && !row.question ? (
            <Text style={styles.status} numberOfLines={2}>
              {row.status}
            </Text>
          ) : null}
          {row.suggestions.length > 0 ? (
            <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={styles.suggestions}>
              {row.suggestions.map((s) => (
                <Pressable
                  key={s.label}
                  style={styles.suggestion}
                  onPress={() => send(s.instruction)}
                  accessibilityRole="button"
                  accessibilityHint={s.instruction}
                >
                  <Text style={styles.suggestionText}>{s.label}</Text>
                </Pressable>
              ))}
            </ScrollView>
          ) : null}
          {sent ? (
            <Text style={styles.sent} numberOfLines={1}>{`Sent: ${sent}`}</Text>
          ) : null}
        </View>
      ) : null}

      <KeyboardAvoidingView
        style={styles.flex}
        behavior={Platform.OS === 'ios' ? 'padding' : undefined}
        keyboardVerticalOffset={insets.top}
      >
        <View style={styles.flex}>
          {view === 'chat' ? (
            <ClaudeChat
              key={terminalId}
              connId={connId}
              terminalId={terminalId}
              onShowTerminal={() => setPicked('terminal')}
            />
          ) : fonts && native ? (
            <TerminalPane
              key={terminalId}
              ref={paneRef}
              connId={connId}
              terminalId={terminalId}
              fonts={fonts}
              modifiers={modifiers}
              selected
              native={native}
            />
          ) : (
            <View style={styles.centered}>
              <Text style={styles.subtitle}>Loading…</Text>
            </View>
          )}
        </View>
        {view === 'terminal' && native ? (
          <KeyToolbar
            connId={connId}
            terminalId={terminalId}
            modifiers={modifiers}
            native={native}
            onHideKeyboard={() => paneRef.current?.blur()}
            onShowKeyboard={() => paneRef.current?.focus()}
            onSelectText={() => paneRef.current?.openSelectText()}
            onInputSent={() => {
              paneRef.current?.resetInput();
              paneRef.current?.scrollToBottom();
            }}
          />
        ) : null}
      </KeyboardAvoidingView>
    </View>
  );
};

const styles = StyleSheet.create({
  settle: {
    paddingHorizontal: 10,
    paddingVertical: 4,
    marginRight: 6,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    borderColor: OkenaColors.textTertiary,
  },
  settleText: {
    color: OkenaColors.textSecondary,
    fontSize: 13,
  },
  root: { flex: 1, backgroundColor: OkenaColors.background },
  flex: { flex: 1 },
  appBar: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    paddingHorizontal: 8,
    paddingVertical: 8,
    backgroundColor: OkenaColors.surface,
    borderBottomWidth: StyleSheet.hairlineWidth,
    borderBottomColor: OkenaColors.border,
  },
  back: { width: 40, height: 40, alignItems: 'center', justifyContent: 'center' },
  titleBlock: { flex: 1, minWidth: 0, gap: 2 },
  title: { color: OkenaColors.textPrimary, fontSize: 17, fontWeight: '600' },
  metaRow: { flexDirection: 'row', alignItems: 'center', gap: 6, minWidth: 0 },
  dot: { width: 7, height: 7, borderRadius: 4 },
  activity: { fontSize: 12 },
  subtitle: { flexShrink: 1, color: OkenaColors.textSecondary, fontSize: 12 },
  switch: {
    flexDirection: 'row',
    borderRadius: 10,
    padding: 2,
    backgroundColor: OkenaColors.surfaceElevated,
  },
  segment: { width: 40, height: 32, alignItems: 'center', justifyContent: 'center', borderRadius: 8 },
  segmentActive: { backgroundColor: OkenaColors.surfaceOverlay },
  steer: {
    gap: 8,
    paddingHorizontal: 12,
    paddingVertical: 10,
    backgroundColor: OkenaColors.surface,
    borderBottomWidth: StyleSheet.hairlineWidth,
    borderBottomColor: OkenaColors.border,
  },
  question: { color: OkenaColors.warning, fontSize: 14 },
  status: { color: OkenaColors.textSecondary, fontSize: 13 },
  suggestions: { gap: 8 },
  suggestion: {
    paddingHorizontal: 12,
    paddingVertical: 8,
    borderRadius: 16,
    backgroundColor: OkenaColors.accentSoft,
  },
  suggestionText: { color: OkenaColors.accent, fontSize: 13, fontWeight: '600' },
  sent: { color: OkenaColors.textTertiary, fontSize: 12 },
  centered: { flex: 1, alignItems: 'center', justifyContent: 'center' },
});

export default AgentScreen;
