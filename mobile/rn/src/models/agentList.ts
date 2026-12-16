/**
 * agentList.ts — how the Agents screen lays out every machine's agent groups.
 *
 * The groups arrive grouped and ordered per machine by the Rust core (the
 * desktop's own rules). This merges the machines into the desktop Active
 * view's sections — Needs you, Working, Recent — so what needs you comes
 * first whichever machine it runs on, and folds a group's quiet members the
 * way the desktop does (`agent_groups::shown_members` / `fold_summary`).
 */

import type {
  AgentActivityName,
  AgentGroup,
  AgentRow,
  AgentTierName,
} from '../native/okena';

/** The sections in the order they are listed. */
export const TIER_ORDER: readonly AgentTierName[] = ['needs_you', 'working', 'idle'];

export const TIER_LABELS: Record<AgentTierName, string> = {
  needs_you: 'Needs you',
  working: 'Working',
  idle: 'Recent',
};

/** A group with the machine it runs on. */
export interface PlacedGroup {
  machine: string;
  machineLabel: string;
  group: AgentGroup;
}

export interface AgentSection {
  tier: AgentTierName;
  groups: PlacedGroup[];
}

/** What {@link agentSections} needs of a machine. */
export interface MachineGroups {
  key: string;
  label: string;
  groups: readonly AgentGroup[];
}

/**
 * Every machine's groups in sections, most recent first within a section.
 * Stale groups (quiet over a day) are left out and counted unless
 * `showQuiet`.
 */
export function agentSections(
  machines: readonly MachineGroups[],
  showQuiet: boolean,
): { sections: AgentSection[]; hidden: number } {
  let hidden = 0;
  const byTier = new Map<AgentTierName, PlacedGroup[]>();
  for (const machine of machines) {
    for (const group of machine.groups) {
      if (group.stale && !showQuiet) {
        hidden += 1;
        continue;
      }
      const list = byTier.get(group.tier) ?? [];
      list.push({ machine: machine.key, machineLabel: machine.label, group });
      byTier.set(group.tier, list);
    }
  }
  const sections: AgentSection[] = [];
  for (const tier of TIER_ORDER) {
    const groups = byTier.get(tier);
    if (!groups?.length) continue;
    // Stable: a machine's own order (the desktop's) holds on a tie.
    groups.sort((a, b) => (b.group.lastActivityAt ?? -1) - (a.group.lastActivityAt ?? -1));
    sections.push({ tier, groups });
  }
  return { sections, hidden };
}

/**
 * The members a group lists under its top agent: all of them when open;
 * folded, only those that need you or are working. With what the fold row
 * says, or `null` when there is nothing under the top agent.
 */
export function groupMembers(
  group: AgentGroup,
  folded: boolean,
): { shown: AgentRow[]; summary: string | null } {
  const rest = group.members.slice(1);
  if (rest.length === 0) return { shown: [], summary: null };
  const shown = rest.filter((m) => !folded || m.tier !== 'idle');
  const hidden = rest.length - shown.length;
  const needs = rest.filter((m) => m.tier === 'needs_you').length;
  let summary = `${rest.length} more ${rest.length === 1 ? 'agent' : 'agents'}`;
  if (needs > 0) summary += ` · ${needs} need you`;
  if (hidden > 0) summary += ` · ${hidden} quiet hidden`;
  return { shown, summary };
}

export const ACTIVITY_LABELS: Record<AgentActivityName, string> = {
  working: 'working',
  waiting: 'waiting',
  needs_input: 'needs input',
  ready_for_review: 'ready for review',
  blocked: 'blocked',
  done: 'done',
  stopped: 'stopped',
  unknown: 'needs you',
};

/** The tone an activity is drawn in. */
export type ActivityTone = 'attention' | 'busy' | 'quiet' | 'off';

export function activityTone(activity: AgentActivityName): ActivityTone {
  switch (activity) {
    case 'needs_input':
    case 'ready_for_review':
    case 'blocked':
    case 'unknown':
      return 'attention';
    case 'working':
      return 'busy';
    case 'stopped':
      return 'off';
    default:
      return 'quiet';
  }
}

/** "now", "5m", "3h", "2d" since `at` (Unix millis). */
export function shortAgo(at: number | undefined, nowMs: number): string | null {
  if (at === undefined) return null;
  const s = Math.max(0, Math.floor((nowMs - at) / 1000));
  if (s < 60) return 'now';
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}

/** The line under an agent's name: its ticket, its change, its folder. */
export function agentSubtitle(row: AgentRow): string {
  const parts: string[] = [];
  if (row.tickets.length > 0)
    parts.push(row.tickets.length > 1 ? `${row.tickets[0]} +${row.tickets.length - 1}` : row.tickets[0]);
  if (row.spec) parts.push(row.spec);
  if (row.folder) parts.push(row.folder);
  return parts.join(' · ');
}
