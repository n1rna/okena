/**
 * agentsStore.ts — every paired machine's agents, for the Agents screen.
 *
 * The phone's connection store holds one connection: the machine it was
 * opened on, which the workspace (projects and terminals) is about. This
 * store adds a connection of its own to every other saved, paired server, so
 * the Agents screen lists the agents of the Mac and the devbox at once. The
 * active machine's agents come over the connection store's connection; no
 * second one is opened to it.
 *
 * Each tick (every {@link AGENTS_POLL_MS}) it reconciles those connections
 * with the saved servers, reads each machine's agent groups (`getAgents`,
 * grouped and ordered in Rust by the desktop's rules), and copies refreshed
 * credentials back onto the saved server, as the connection store does for
 * its own. A connection that ended in an error is dialled again after
 * {@link RETRY_AFTER_MS}; one whose token the server refused (it asks to
 * pair) is left alone until the token changes.
 *
 * It also holds which agent is open. Only the open agent's terminal streams:
 * through the workspace store when it runs on the active machine (which owns
 * that connection's stream filter), directly otherwise.
 */

import { create, type StoreApi, type UseBoundStore } from 'zustand';

import type {
  AgentGroup,
  AgentRow,
  ConnectionStatus,
  ConnId,
  OkenaNative,
  ProjectId,
  TerminalId,
} from '../native/okena';
import { getOkenaNative } from '../native/okena';
import { savedServerEquals, type SavedServer } from '../models/savedServer';
import {
  connectSavedServer,
  connectionStore,
  withConnectionCredentials,
  type ConnectionState,
} from './connectionStore';
import { workspaceStore } from './workspaceStore';

/** How often each machine's agents are read. */
export const AGENTS_POLL_MS = 1500;
/** How long a machine whose connection failed waits before a new dial. */
export const RETRY_AFTER_MS = 30_000;

export type AgentsNative = Pick<
  OkenaNative,
  | 'connect'
  | 'disconnect'
  | 'connectionStatus'
  | 'getAgents'
  | 'setStreamedTerminals'
  | 'canReportCertFingerprint'
  | 'getCertFingerprint'
  | 'getSavedToken'
>;

/** What the store reads and drives besides the native module. */
export interface AgentsDeps {
  native: AgentsNative;
  /** The connection store: the active machine, and the saved servers. */
  connection: () => StoreApi<ConnectionState>;
  /** Streams the open agent's terminal when it is on the active machine. */
  setActiveAgentTerminal: (terminalId: TerminalId | null) => void;
  now: () => number;
}

let injected: Partial<AgentsDeps> = {};
let resolved: AgentsDeps | null = null;

function deps(): AgentsDeps {
  if (!resolved) {
    resolved = {
      native: injected.native ?? getOkenaNative(),
      connection: injected.connection ?? connectionStore,
      setActiveAgentTerminal:
        injected.setActiveAgentTerminal ??
        ((id) => workspaceStore().getState().setAgentTerminal(id)),
      now: injected.now ?? Date.now,
    };
  }
  return resolved;
}

/** Override dependencies (tests). Call before the store is used. */
export function configureAgentsStore(overrides: Partial<AgentsDeps>): void {
  injected = overrides;
  resolved = null;
}

/** A saved server's identity, as the store keys machines by it. */
export function machineKey(server: SavedServer): string {
  return `${server.host}:${server.port}`;
}

export function machineLabel(server: SavedServer): string {
  return server.label?.trim() || server.host;
}

/** One machine on the Agents screen. */
export interface MachineAgents {
  key: string;
  label: string;
  /** The connection the workspace is on. */
  active: boolean;
  connId: ConnId | null;
  /**
   * `connected`, `connecting`, `reconnecting`, `error`, or `unpaired` when the
   * server refused the saved token and wants a new pairing.
   */
  status: ConnectionStatus['kind'] | 'unpaired';
  groups: AgentGroup[];
}

/** The agent shown full screen. */
export interface OpenAgent {
  machine: string;
  connId: ConnId;
  sessionId: ProjectId;
  terminalId: TerminalId;
}

export interface AgentsState {
  machines: MachineAgents[];
  open: OpenAgent | null;
  /** List groups quiet for over a day too. */
  showQuiet: boolean;

  /** Begin reading agents (when the workspace is up). Idempotent. */
  start(): void;
  /** Stop, close the agent and drop the store's own connections. */
  stop(): void;
  /** One reconcile-and-read pass; the timer calls it. */
  tick(): void;
  openAgent(machine: string, row: AgentRow): void;
  closeAgent(): void;
  toggleQuiet(): void;
}

/** The store's own connection to a non-active machine. */
interface Owned {
  connId: ConnId;
  /** The token it was dialled with: a new one ends an `unpaired` hold. */
  token: string | undefined;
  /** When it last failed, so a new dial waits {@link RETRY_AFTER_MS}. */
  failedAt: number | null;
  unpaired: boolean;
}

const owned = new Map<string, Owned>();
let timer: ReturnType<typeof setInterval> | null = null;
/** Groups last read per machine: kept on screen while one reconnects. */
const lastGroups = new Map<string, AgentGroup[]>();

function dial(server: SavedServer): Owned {
  const native = deps().native;
  return {
    connId: connectSavedServer(native, server, native.canReportCertFingerprint()),
    token: server.token,
    failedAt: null,
    unpaired: false,
  };
}

/** Bring the store's own connections in line with the saved servers. */
function reconcile(
  servers: readonly SavedServer[],
  activeKey: string | null,
): void {
  const native = deps().native;
  const wanted = new Set(
    servers
      .filter((s) => s.token !== undefined && machineKey(s) !== activeKey)
      .map(machineKey),
  );
  for (const [key, conn] of owned) {
    if (!wanted.has(key)) {
      native.disconnect(conn.connId);
      owned.delete(key);
      lastGroups.delete(key);
    }
  }
  const now = deps().now();
  for (const server of servers) {
    const key = machineKey(server);
    if (!wanted.has(key)) continue;
    const conn = owned.get(key);
    if (!conn) {
      owned.set(key, dial(server));
      continue;
    }
    if (conn.unpaired) {
      if (server.token !== conn.token) {
        native.disconnect(conn.connId);
        owned.set(key, dial(server));
      }
      continue;
    }
    const kind = native.connectionStatus(conn.connId).kind;
    if (kind === 'pairing') {
      // The token was refused: only a new pairing helps.
      native.disconnect(conn.connId);
      conn.unpaired = true;
    } else if (kind === 'error' || kind === 'disconnected') {
      if (conn.failedAt === null) conn.failedAt = now;
      else if (now - conn.failedAt >= RETRY_AFTER_MS) {
        native.disconnect(conn.connId);
        owned.set(key, dial(server));
      }
    } else {
      conn.failedAt = null;
    }
  }
}

function readGroups(key: string, connId: ConnId, status: string): AgentGroup[] {
  if (status === 'connected') {
    const groups = deps().native.getAgents(connId);
    lastGroups.set(key, groups);
    return groups;
  }
  // Reconnecting: what it showed last, rather than an empty machine.
  return status === 'reconnecting' ? lastGroups.get(key) ?? [] : [];
}

function sameMachines(a: MachineAgents[], b: MachineAgents[]): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

export const useAgentsStore: UseBoundStore<StoreApi<AgentsState>> =
  create<AgentsState>((set, get) => ({
    machines: [],
    open: null,
    showQuiet: false,

    start() {
      if (timer !== null) return;
      timer = setInterval(() => get().tick(), AGENTS_POLL_MS);
      get().tick();
    },

    stop() {
      if (timer === null && owned.size === 0 && get().machines.length === 0) return;
      if (timer !== null) clearInterval(timer);
      timer = null;
      get().closeAgent();
      const native = deps().native;
      for (const conn of owned.values()) native.disconnect(conn.connId);
      owned.clear();
      lastGroups.clear();
      set({ machines: [] });
    },

    tick() {
      const native = deps().native;
      const connection = deps().connection();
      const { servers, activeServer, connId: activeConnId, status } =
        connection.getState();
      const activeKey =
        activeServer && activeConnId ? machineKey(activeServer) : null;
      reconcile(servers, activeKey);

      const machines: MachineAgents[] = [];
      const listed =
        activeServer && activeKey && !servers.some((s) => machineKey(s) === activeKey)
          ? [activeServer, ...servers]
          : servers;
      for (const server of listed) {
        const key = machineKey(server);
        if (key === activeKey && activeConnId) {
          const kind = status.kind;
          machines.push({
            key,
            label: machineLabel(server),
            active: true,
            connId: activeConnId,
            status: kind,
            groups: readGroups(key, activeConnId, kind),
          });
          continue;
        }
        const conn = owned.get(key);
        if (!conn) continue;
        const kind = conn.unpaired
          ? 'unpaired'
          : native.connectionStatus(conn.connId).kind;
        if (kind === 'connected') {
          const updated = withConnectionCredentials(native, conn.connId, server);
          if (updated !== server) {
            conn.token = updated.token;
            connection.getState().updateServer(updated);
          }
        }
        machines.push({
          key,
          label: machineLabel(server),
          active: false,
          connId: conn.connId,
          status: kind,
          groups: kind === 'unpaired' ? [] : readGroups(key, conn.connId, kind),
        });
      }
      machines.sort((a, b) => Number(b.active) - Number(a.active));
      if (!sameMachines(machines, get().machines)) set({ machines });
    },

    openAgent(machine, row) {
      const m = get().machines.find((x) => x.key === machine);
      if (!m?.connId || !row.terminalId) return;
      get().closeAgent();
      const open: OpenAgent = {
        machine,
        connId: m.connId,
        sessionId: row.sessionId,
        terminalId: row.terminalId,
      };
      if (m.active) deps().setActiveAgentTerminal(row.terminalId);
      else deps().native.setStreamedTerminals(m.connId, [row.terminalId]);
      set({ open });
    },

    closeAgent() {
      const { open } = get();
      if (!open) return;
      const m = get().machines.find((x) => x.key === open.machine);
      if (m?.active) deps().setActiveAgentTerminal(null);
      else if ([...owned.values()].some((c) => c.connId === open.connId))
        deps().native.setStreamedTerminals(open.connId, []);
      set({ open: null });
    },

    toggleQuiet() {
      set({ showQuiet: !get().showQuiet });
    },
  }));

export function agentsStore(): StoreApi<AgentsState> {
  return useAgentsStore;
}

/** The open agent's row, read off the latest groups; `null` once it is gone. */
export function findOpenRow(
  machines: readonly MachineAgents[],
  open: OpenAgent | null,
): { machine: MachineAgents; row: AgentRow; group: AgentGroup } | null {
  if (!open) return null;
  const machine = machines.find((m) => m.key === open.machine);
  if (!machine) return null;
  for (const group of machine.groups) {
    const row = group.members.find(
      (r) => r.sessionId === open.sessionId && r.terminalId === open.terminalId,
    );
    if (row) return { machine, row, group };
  }
  return null;
}

/** Re-exported for screens that compare saved servers. */
export { savedServerEquals };
