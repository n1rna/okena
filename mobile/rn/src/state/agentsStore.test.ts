/// <reference types="jest" />

import { create } from 'zustand';

import { createSavedServer, type SavedServer } from '../models/savedServer';
import type { AgentGroup, AgentRow, ConnectionStatus } from '../native/okena';
import type { ConnectionState } from './connectionStore';
import {
  RETRY_AFTER_MS,
  configureAgentsStore,
  findOpenRow,
  useAgentsStore,
  type AgentsNative,
} from './agentsStore';

function row(sessionId: string, terminalId: string): AgentRow {
  return {
    sessionId,
    terminalId,
    name: sessionId,
    badge: 'agent',
    tickets: [],
    activity: 'working',
    tier: 'working',
    suggestions: [],
    depth: 0,
    pane: false,
    folder: 'okena',
    orchestrator: false,
    spaceId: 'default',
  };
}

function group(sessionId: string, terminalId: string): AgentGroup {
  return { rootId: sessionId, tier: 'working', stale: false, members: [row(sessionId, terminalId)] };
}

const mac = createSavedServer({ host: 'mac', port: 1, token: 't-mac', fingerprint: 'f', label: 'Mac' });
const devbox = createSavedServer({ host: 'devbox', port: 2, token: 't-dev', fingerprint: 'f' });
const unpaired = createSavedServer({ host: 'new', port: 3 });

interface Harness {
  native: { [K in keyof AgentsNative]: jest.Mock };
  status: Map<string, ConnectionStatus['kind']>;
  agents: Map<string, AgentGroup[]>;
  updateServer: jest.Mock;
  setActiveAgentTerminal: jest.Mock;
  clock: { now: number };
  dialled: string[];
}

function setup(servers: SavedServer[], active: SavedServer | null): Harness {
  const status = new Map<string, ConnectionStatus['kind']>();
  const agents = new Map<string, AgentGroup[]>();
  const dialled: string[] = [];
  let n = 0;
  const native = {
    connect: jest.fn((host: string) => {
      const id = `${host}-${++n}`;
      dialled.push(id);
      status.set(id, 'connected');
      return id;
    }),
    disconnect: jest.fn(),
    connectionStatus: jest.fn((id: string) => ({ kind: status.get(id) ?? 'disconnected' })),
    getAgents: jest.fn((id: string) => agents.get(id) ?? []),
    setStreamedTerminals: jest.fn(),
    canReportCertFingerprint: jest.fn(() => true),
    getCertFingerprint: jest.fn(() => 'f'),
    getSavedToken: jest.fn(() => undefined),
  };
  const updateServer = jest.fn();
  const connection = create<ConnectionState>(() => ({
    servers,
    activeServer: active,
    connId: active ? 'active-conn' : null,
    status: { kind: 'connected' },
    updateServer,
  }) as unknown as ConnectionState);
  status.set('active-conn', 'connected');
  const setActiveAgentTerminal = jest.fn();
  const clock = { now: 1000 };
  configureAgentsStore({
    native: native as unknown as AgentsNative,
    connection: () => connection,
    setActiveAgentTerminal,
    now: () => clock.now,
  });
  return {
    native: native as unknown as Harness['native'],
    status,
    agents,
    updateServer,
    setActiveAgentTerminal,
    clock,
    dialled,
  };
}

afterEach(() => {
  useAgentsStore.getState().stop();
  useAgentsStore.setState({ showQuiet: false });
});

describe('agentsStore', () => {
  it('reads the active machine over its connection and dials every other paired one', () => {
    const h = setup([mac, devbox, unpaired], mac);
    h.agents.set('active-conn', [group('a', 't1')]);
    useAgentsStore.getState().tick();
    // The devbox gets a connection of its own; the unpaired server none.
    expect(h.dialled).toEqual(['devbox-1']);
    h.agents.set('devbox-1', [group('b', 't2')]);
    useAgentsStore.getState().tick();
    const machines = useAgentsStore.getState().machines;
    expect(machines.map((m) => [m.label, m.active, m.groups.length])).toEqual([
      ['Mac', true, 1],
      ['devbox', false, 1],
    ]);
  });

  it('streams the open agent on its own machine and stops on close', () => {
    const h = setup([mac, devbox], mac);
    useAgentsStore.getState().tick();
    h.agents.set('devbox-1', [group('b', 't2')]);
    useAgentsStore.getState().tick();
    useAgentsStore.getState().openAgent('devbox:2', row('b', 't2'));
    expect(h.native.setStreamedTerminals).toHaveBeenLastCalledWith('devbox-1', ['t2']);
    const { machines, open } = useAgentsStore.getState();
    expect(findOpenRow(machines, open)?.row.sessionId).toBe('b');
    useAgentsStore.getState().closeAgent();
    expect(h.native.setStreamedTerminals).toHaveBeenLastCalledWith('devbox-1', []);
    expect(useAgentsStore.getState().open).toBeNull();
  });

  it('streams an agent on the active machine through the workspace', () => {
    const h = setup([mac], mac);
    h.agents.set('active-conn', [group('a', 't1')]);
    useAgentsStore.getState().tick();
    useAgentsStore.getState().openAgent('mac:1', row('a', 't1'));
    expect(h.setActiveAgentTerminal).toHaveBeenLastCalledWith('t1');
    useAgentsStore.getState().closeAgent();
    expect(h.setActiveAgentTerminal).toHaveBeenLastCalledWith(null);
  });

  it('holds a machine that refused its token until the token changes', () => {
    const h = setup([mac, devbox], mac);
    useAgentsStore.getState().tick();
    h.status.set('devbox-1', 'pairing');
    useAgentsStore.getState().tick();
    useAgentsStore.getState().tick();
    expect(h.dialled).toEqual(['devbox-1']);
    expect(useAgentsStore.getState().machines[1]?.status).toBe('unpaired');
  });

  it('dials a failed machine again after the retry delay', () => {
    const h = setup([mac, devbox], mac);
    useAgentsStore.getState().tick();
    h.status.set('devbox-1', 'error');
    useAgentsStore.getState().tick();
    h.clock.now += RETRY_AFTER_MS - 1;
    useAgentsStore.getState().tick();
    expect(h.dialled).toEqual(['devbox-1']);
    h.clock.now += 1;
    useAgentsStore.getState().tick();
    expect(h.dialled).toEqual(['devbox-1', 'devbox-2']);
  });

  it('saves a token the engine refreshed on its own connection', () => {
    const h = setup([mac, devbox], mac);
    h.native.getSavedToken.mockImplementation((id: string) =>
      id === 'devbox-1' ? { token: 't-new', obtainedAt: 50 } : undefined,
    );
    useAgentsStore.getState().tick();
    expect(h.updateServer).toHaveBeenCalledWith(
      expect.objectContaining({ host: 'devbox', token: 't-new', tokenObtainedAt: 50 }),
    );
  });

  it('drops its connections when stopped', () => {
    const h = setup([mac, devbox], mac);
    useAgentsStore.getState().tick();
    useAgentsStore.getState().stop();
    expect(h.native.disconnect).toHaveBeenCalledWith('devbox-1');
    expect(useAgentsStore.getState().machines).toEqual([]);
  });
});
