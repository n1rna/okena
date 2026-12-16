/**
 * AgentsScreen.tsx — the home screen: every agent on every paired machine.
 *
 * The agents are listed as the desktop's Active view lists them: one card per
 * piece of work (an agent and the agents it started, its pane agents, the
 * agents on the same ticket or change), in sections — Needs you, Working,
 * Recent — whichever machine they run on. A card's quiet members fold behind
 * a summary row; groups quiet for over a day hide behind the footer's switch.
 * A row opens that agent ({@link AgentScreen}).
 *
 * The machines row shows each paired machine and whether it is reachable.
 * The Terminals button opens the workspace (projects and terminals) of the
 * machine the phone connected to.
 */

import React, { useMemo, useState } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';

import { Icon } from '../components/Icon';
import { ReconnectBanner } from '../components/ReconnectBanner';
import { withAlpha } from '../components/StatusIndicator';
import { useNow } from '../components/useNow';
import {
  ACTIVITY_LABELS,
  TIER_LABELS,
  activityTone,
  agentSections,
  agentSubtitle,
  groupMembers,
  shortAgo,
  type ActivityTone,
  type PlacedGroup,
} from '../models/agentList';
import type { AgentRow, AgentTierName } from '../native/okena';
import {
  selectIsReconnecting,
  useConnectionStore,
  useWorkspaceStore,
} from '../state';
import { useAgentsStore, type MachineAgents } from '../state/agentsStore';
import { OkenaColors } from '../theme';

export const TONE_COLORS: Record<ActivityTone, string> = {
  attention: OkenaColors.warning,
  busy: OkenaColors.accent,
  quiet: OkenaColors.success,
  off: OkenaColors.textTertiary,
};

const TIER_COLORS: Record<AgentTierName, string> = {
  needs_you: OkenaColors.warning,
  working: OkenaColors.accent,
  idle: OkenaColors.textSecondary,
};

export const AgentsScreen: React.FC = () => {
  const machines = useAgentsStore((s) => s.machines);
  const showQuiet = useAgentsStore((s) => s.showQuiet);
  const toggleQuiet = useAgentsStore((s) => s.toggleQuiet);
  const openAgent = useAgentsStore((s) => s.openAgent);

  const showWorkspace = useWorkspaceStore((s) => s.showWorkspace);
  const connStatus = useConnectionStore((s) => s.status);
  const reconnecting = useConnectionStore(selectIsReconnecting);
  const connectingSince = useConnectionStore((s) => s.connectingSince);
  const retryNow = useConnectionStore((s) => s.retryNow);

  const nowMs = useNow(15_000) * 1000;
  const { sections, hidden } = useMemo(
    () => agentSections(machines, showQuiet),
    [machines, showQuiet],
  );
  const several = machines.length > 1;
  const total = machines.reduce((n, m) => n + m.groups.length, 0);

  return (
    <View style={styles.root}>
      <View style={styles.appBar}>
        <Text style={styles.title} accessibilityRole="header">
          Agents
        </Text>
        <Pressable
          style={styles.terminalsButton}
          onPress={() => showWorkspace()}
          accessibilityRole="button"
          accessibilityLabel="Projects and terminals"
        >
          <Icon name="prompt" size={18} color={OkenaColors.textPrimary} />
          <Text style={styles.terminalsButtonText}>Terminals</Text>
        </Pressable>
      </View>

      <MachinesRow machines={machines} />

      {reconnecting ? (
        <ReconnectBanner status={connStatus} since={connectingSince} onRetry={retryNow} />
      ) : null}

      <ScrollView contentContainerStyle={styles.content}>
        {sections.length === 0 ? (
          <View style={styles.empty}>
            <Text style={styles.emptyTitle}>
              {total === 0 ? 'No agents running' : 'Nothing recent'}
            </Text>
            <Text style={styles.emptyText}>
              {total === 0
                ? 'Agents started on your machines show up here.'
                : 'Every agent has been quiet for over a day.'}
            </Text>
          </View>
        ) : null}
        {sections.map((section) => (
          <View key={section.tier}>
            <Text
              style={[styles.sectionHeader, { color: TIER_COLORS[section.tier] }]}
              accessibilityRole="header"
            >
              {`${TIER_LABELS[section.tier]} · ${section.groups.length}`.toUpperCase()}
            </Text>
            {section.groups.map((placed) => (
              <GroupCard
                key={`${placed.machine}/${placed.group.rootId}`}
                placed={placed}
                showMachine={several}
                nowMs={nowMs}
                onOpen={(row) => openAgent(placed.machine, row)}
              />
            ))}
          </View>
        ))}
        {hidden > 0 || showQuiet ? (
          <Pressable style={styles.quietToggle} onPress={toggleQuiet} accessibilityRole="button">
            <Text style={styles.quietToggleText}>
              {showQuiet
                ? 'Hide agents quiet for over a day'
                : `${hidden} quiet ${hidden === 1 ? 'agent' : 'agents'} hidden · Show`}
            </Text>
          </Pressable>
        ) : null}
      </ScrollView>
    </View>
  );
};

const MACHINE_STATUS: Record<MachineAgents['status'], { label: string; color: string }> = {
  connected: { label: '', color: OkenaColors.success },
  connecting: { label: 'connecting', color: OkenaColors.warning },
  reconnecting: { label: 'reconnecting', color: OkenaColors.warning },
  pairing: { label: 'pairing', color: OkenaColors.warning },
  disconnected: { label: 'offline', color: OkenaColors.error },
  error: { label: 'offline', color: OkenaColors.error },
  unpaired: { label: 'pair again', color: OkenaColors.error },
};

/** One chip per paired machine: its name, a status dot, its agent count. */
const MachinesRow: React.FC<{ machines: readonly MachineAgents[] }> = ({ machines }) => {
  if (machines.length === 0) return null;
  return (
    <ScrollView
      horizontal
      showsHorizontalScrollIndicator={false}
      style={styles.machines}
      contentContainerStyle={styles.machinesContent}
    >
      {machines.map((m) => {
        const status = MACHINE_STATUS[m.status];
        const count = m.groups.reduce((n, g) => n + g.members.length, 0);
        return (
          <View key={m.key} style={styles.machineChip} accessibilityLabel={`${m.label} ${status.label}`}>
            <View style={[styles.dot, { backgroundColor: status.color }]} />
            <Text style={styles.machineName} numberOfLines={1}>
              {m.label}
            </Text>
            <Text style={styles.machineMeta}>
              {status.label || (count === 1 ? '1 agent' : `${count} agents`)}
            </Text>
          </View>
        );
      })}
    </ScrollView>
  );
};

/** A piece of work: its top agent, then what sits under it, foldable. */
const GroupCard: React.FC<{
  placed: PlacedGroup;
  showMachine: boolean;
  nowMs: number;
  onOpen: (row: AgentRow) => void;
}> = ({ placed, showMachine, nowMs, onOpen }) => {
  const [folded, setFolded] = useState(true);
  const { group } = placed;
  const lead = group.members[0];
  const { shown, summary } = groupMembers(group, folded);
  if (!lead) return null;
  const tone = activityTone(lead.activity);
  return (
    <View style={[styles.card, { borderLeftColor: TONE_COLORS[tone] }]}>
      <LeadRow
        row={lead}
        machine={showMachine ? placed.machineLabel : null}
        nowMs={nowMs}
        onPress={() => onOpen(lead)}
      />
      {summary ? (
        <Pressable
          style={styles.foldRow}
          onPress={() => setFolded(!folded)}
          accessibilityRole="button"
          accessibilityState={{ expanded: !folded }}
        >
          <Icon
            name={folded ? 'chevronRight' : 'chevronDown'}
            size={12}
            color={OkenaColors.textTertiary}
          />
          <Text style={styles.foldText}>{summary}</Text>
        </Pressable>
      ) : null}
      {shown.map((row) => (
        <MemberRow
          key={`${row.sessionId}/${row.terminalId ?? ''}`}
          row={row}
          onPress={() => onOpen(row)}
        />
      ))}
    </View>
  );
};

const LeadRow: React.FC<{
  row: AgentRow;
  machine: string | null;
  nowMs: number;
  onPress: () => void;
}> = ({ row, machine, nowMs, onPress }) => {
  const color = TONE_COLORS[activityTone(row.activity)];
  const ago = shortAgo(row.lastActivityAt, nowMs);
  const subtitle = agentSubtitle(row);
  return (
    <Pressable
      style={styles.lead}
      onPress={onPress}
      disabled={!row.terminalId}
      accessibilityRole="button"
      accessibilityLabel={`${row.name}, ${ACTIVITY_LABELS[row.activity]}`}
    >
      <View style={styles.leadTop}>
        <Text style={styles.leadName} numberOfLines={1}>
          {row.name}
        </Text>
        {ago ? <Text style={styles.ago}>{ago}</Text> : null}
      </View>
      <View style={styles.metaRow}>
        <View style={styles.badge}>
          <Text style={styles.badgeText}>{row.orchestrator ? 'orchestrator' : row.badge}</Text>
        </View>
        <View style={[styles.dot, { backgroundColor: color }]} />
        <Text style={[styles.activity, { color }]}>{ACTIVITY_LABELS[row.activity]}</Text>
        {machine ? (
          <Text style={styles.machineTag} numberOfLines={1}>
            {machine}
          </Text>
        ) : null}
      </View>
      {subtitle ? (
        <Text style={styles.subtitle} numberOfLines={1}>
          {subtitle}
        </Text>
      ) : null}
      {row.question ? (
        <Text style={styles.question} numberOfLines={3}>
          {row.question}
        </Text>
      ) : row.status ? (
        <Text style={styles.status} numberOfLines={2}>
          {row.status}
        </Text>
      ) : null}
    </Pressable>
  );
};

const MemberRow: React.FC<{ row: AgentRow; onPress: () => void }> = ({ row, onPress }) => {
  const color = TONE_COLORS[activityTone(row.activity)];
  return (
    <Pressable
      style={[styles.member, { paddingLeft: 12 + Math.min(row.depth, 3) * 14 }]}
      onPress={onPress}
      disabled={!row.terminalId}
      accessibilityRole="button"
      accessibilityLabel={`${row.name}, ${ACTIVITY_LABELS[row.activity]}`}
    >
      <View style={styles.guide} />
      <View style={[styles.dot, { backgroundColor: color }]} />
      <View style={styles.memberText}>
        <Text style={styles.memberName} numberOfLines={1}>
          {row.tickets[0] ? `${row.tickets[0]} · ${row.name}` : row.name}
        </Text>
        {row.status ? (
          <Text style={styles.memberStatus} numberOfLines={1}>
            {row.status}
          </Text>
        ) : null}
      </View>
      <Text style={[styles.memberActivity, { color }]}>{ACTIVITY_LABELS[row.activity]}</Text>
    </Pressable>
  );
};

const styles = StyleSheet.create({
  root: { flex: 1, backgroundColor: OkenaColors.background },
  appBar: {
    flexDirection: 'row',
    alignItems: 'center',
    paddingHorizontal: 16,
    paddingVertical: 10,
    backgroundColor: OkenaColors.surface,
  },
  title: {
    flex: 1,
    color: OkenaColors.textPrimary,
    fontSize: 22,
    fontWeight: '700',
    letterSpacing: -0.3,
  },
  terminalsButton: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
    minHeight: 44,
    paddingHorizontal: 12,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    borderColor: OkenaColors.borderLight,
  },
  terminalsButtonText: { color: OkenaColors.textPrimary, fontSize: 14, fontWeight: '500' },
  machines: {
    flexGrow: 0,
    backgroundColor: OkenaColors.surface,
    borderBottomWidth: StyleSheet.hairlineWidth,
    borderBottomColor: OkenaColors.border,
  },
  machinesContent: { paddingHorizontal: 16, paddingBottom: 10, gap: 8 },
  machineChip: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
    paddingHorizontal: 10,
    paddingVertical: 6,
    borderRadius: 14,
    backgroundColor: OkenaColors.surfaceElevated,
  },
  machineName: { color: OkenaColors.textPrimary, fontSize: 13, fontWeight: '500', maxWidth: 160 },
  machineMeta: { color: OkenaColors.textTertiary, fontSize: 12 },
  content: { padding: 16, paddingBottom: 32 },
  sectionHeader: {
    fontSize: 12,
    fontWeight: '600',
    letterSpacing: 0.8,
    marginTop: 8,
    marginBottom: 8,
  },
  card: {
    marginBottom: 12,
    borderRadius: 12,
    overflow: 'hidden',
    backgroundColor: OkenaColors.surfaceElevated,
    borderWidth: StyleSheet.hairlineWidth,
    borderColor: OkenaColors.border,
    borderLeftWidth: 3,
  },
  lead: { paddingHorizontal: 12, paddingVertical: 10, gap: 4 },
  leadTop: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  leadName: { flex: 1, color: OkenaColors.textPrimary, fontSize: 16, fontWeight: '600' },
  ago: { color: OkenaColors.textTertiary, fontSize: 12 },
  metaRow: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  badge: {
    paddingHorizontal: 6,
    paddingVertical: 1,
    borderRadius: 5,
    backgroundColor: withAlpha(OkenaColors.warning, 0.14),
  },
  badgeText: { color: OkenaColors.warning, fontSize: 11, fontWeight: '600' },
  dot: { width: 7, height: 7, borderRadius: 4 },
  activity: { fontSize: 12 },
  machineTag: { flexShrink: 1, marginLeft: 'auto', color: OkenaColors.textTertiary, fontSize: 12 },
  subtitle: { color: OkenaColors.textSecondary, fontSize: 12 },
  status: { color: OkenaColors.textSecondary, fontSize: 13 },
  question: { color: OkenaColors.warning, fontSize: 13 },
  foldRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
    paddingHorizontal: 12,
    paddingVertical: 8,
    borderTopWidth: StyleSheet.hairlineWidth,
    borderTopColor: OkenaColors.border,
  },
  foldText: { color: OkenaColors.textSecondary, fontSize: 12 },
  member: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    minHeight: 44,
    paddingRight: 12,
    paddingVertical: 6,
    borderTopWidth: StyleSheet.hairlineWidth,
    borderTopColor: OkenaColors.border,
  },
  guide: { width: 1, alignSelf: 'stretch', backgroundColor: OkenaColors.borderLight },
  memberText: { flex: 1, minWidth: 0 },
  memberName: { color: OkenaColors.textPrimary, fontSize: 14 },
  memberStatus: { color: OkenaColors.textTertiary, fontSize: 12 },
  memberActivity: { fontSize: 12 },
  quietToggle: { alignItems: 'center', paddingVertical: 12 },
  quietToggleText: { color: OkenaColors.textSecondary, fontSize: 13 },
  empty: { alignItems: 'center', paddingVertical: 48, gap: 6 },
  emptyTitle: { color: OkenaColors.textPrimary, fontSize: 16, fontWeight: '600' },
  emptyText: { color: OkenaColors.textSecondary, fontSize: 13, textAlign: 'center' },
});

export default AgentsScreen;
