/// <reference types="jest" />

import type { AgentGroup, AgentRow, AgentTierName } from '../native/okena';
import { agentSections, agentSubtitle, groupMembers, shortAgo } from './agentList';

function row(name: string, tier: AgentTierName, extra: Partial<AgentRow> = {}): AgentRow {
  return {
    sessionId: name,
    terminalId: `${name}-t`,
    name,
    badge: 'agent',
    tickets: [],
    activity: tier === 'needs_you' ? 'needs_input' : tier === 'working' ? 'working' : 'waiting',
    tier,
    suggestions: [],
    depth: 0,
    pane: false,
    folder: 'okena',
    orchestrator: false,
    spaceId: 'default',
    ...extra,
  };
}

function group(
  root: string,
  tier: AgentTierName,
  at: number,
  members: AgentRow[] = [],
  stale = false,
): AgentGroup {
  return { rootId: root, tier, lastActivityAt: at, stale, members: [row(root, tier), ...members] };
}

describe('agentSections', () => {
  it('merges machines into sections, what needs you first and most recent first', () => {
    const { sections, hidden } = agentSections(
      [
        { key: 'mac', label: 'Mac', groups: [group('a', 'idle', 5), group('b', 'working', 1)] },
        { key: 'dev', label: 'devbox', groups: [group('c', 'needs_you', 2), group('d', 'working', 9)] },
      ],
      false,
    );
    expect(hidden).toBe(0);
    expect(
      sections.map((s) => [s.tier, s.groups.map((g) => `${g.machineLabel}/${g.group.rootId}`)]),
    ).toEqual([
      ['needs_you', ['devbox/c']],
      ['working', ['devbox/d', 'Mac/b']],
      ['idle', ['Mac/a']],
    ]);
  });

  it('hides groups quiet for over a day unless asked', () => {
    const machines = [{ key: 'm', label: 'M', groups: [group('a', 'idle', 1, [], true)] }];
    expect(agentSections(machines, false)).toEqual({ sections: [], hidden: 1 });
    expect(agentSections(machines, true).sections).toHaveLength(1);
  });
});

describe('groupMembers', () => {
  const g = group('lead', 'working', 1, [
    row('asks', 'needs_you', { depth: 1 }),
    row('busy', 'working', { depth: 1 }),
    row('quiet', 'idle', { depth: 1 }),
  ]);

  it('folded, shows only who needs you or works, and says what it hides', () => {
    const { shown, summary } = groupMembers(g, true);
    expect(shown.map((m) => m.name)).toEqual(['asks', 'busy']);
    expect(summary).toBe('3 more agents · 1 need you · 1 quiet hidden');
  });

  it('open, shows every member', () => {
    const { shown, summary } = groupMembers(g, false);
    expect(shown).toHaveLength(3);
    expect(summary).toBe('3 more agents · 1 need you');
  });

  it('a lone agent has no fold row', () => {
    expect(groupMembers(group('solo', 'idle', 1), true)).toEqual({ shown: [], summary: null });
  });
});

describe('labels', () => {
  it('short ago', () => {
    expect(shortAgo(undefined, 0)).toBeNull();
    expect(shortAgo(0, 30_000)).toBe('now');
    expect(shortAgo(0, 5 * 60_000)).toBe('5m');
    expect(shortAgo(0, 3 * 3_600_000)).toBe('3h');
    expect(shortAgo(0, 2 * 86_400_000)).toBe('2d');
  });

  it('subtitle names the ticket, the change and the folder', () => {
    expect(agentSubtitle(row('a', 'idle', { tickets: ['NAC-1', 'NAC-2'], spec: 'add-x' }))).toBe(
      'NAC-1 +1 · add-x · okena',
    );
  });
});
