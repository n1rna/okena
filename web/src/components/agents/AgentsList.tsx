import { useMemo, useState } from "react";
import type { ApiProject, ApiSpace } from "../../api/types";
import { useAction } from "../../hooks/useAction";
import { useApp } from "../../state/store";
import {
  ACTIVITY_LABEL,
  ROLE_BADGE,
  agentRole,
  buildAgentsModel,
  linkedTasks,
  rowWantsAttention,
  sessionActivity,
  sessionAgent,
  sessionGoal,
  sessionTitle,
  subtreeSummary,
  wantsAttention,
  type AgentBucket,
  type AgentRow,
  type AgentSort,
  type LooseAgentPane,
} from "../../utils/agents";
import { formatAgo, formatTokens, snippet } from "../../utils/format";
import { activeSpaceId } from "../../utils/sidebar";
import { LIFECYCLE_COLOR } from "../claudeStyles";
import { Menu, type MenuItem } from "../Menu";
import { ACTIVITY_COLOR, SECTION_LABEL_CLASS } from "./agentStyles";

const SORT_KEY = "okena_agent_sort";
const FOLDS_KEY = "okena_agent_folds";

function readFolds(): Set<string> {
  try {
    return new Set(JSON.parse(window.localStorage.getItem(FOLDS_KEY) ?? "[]") as string[]);
  } catch {
    return new Set();
  }
}

/** Fold state for headings and sub-agent groups, kept across reloads. */
function useFolds(): [Set<string>, (key: string) => void] {
  const [folds, setFolds] = useState(readFolds);
  const toggle = (key: string) =>
    setFolds((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      try {
        window.localStorage.setItem(FOLDS_KEY, JSON.stringify([...next]));
      } catch {
        // Private mode: the fold lasts for this page only.
      }
      return next;
    });
  return [folds, toggle];
}

/**
 * The sidebar's Agents list: every agent session in the active space under a
 * heading per project, sub-agents nested under the session that started them,
 * then the panes that report an agent status without being a session.
 */
export function AgentsList({ isMobile }: { isMobile: boolean }) {
  const { state, dispatch } = useApp();
  const run = useAction();
  const [sort, setSort] = useState<AgentSort>(() =>
    window.localStorage.getItem(SORT_KEY) === "name" ? "name" : "activity",
  );
  const [showClosed, setShowClosed] = useState(false);
  const [folds, toggleFold] = useFolds();
  const [menu, setMenu] = useState<{ x: number; y: number; items: MenuItem[] } | null>(null);
  const model = useMemo(() => buildAgentsModel(state.workspace, sort), [state.workspace, sort]);

  const spaces = state.workspace?.spaces ?? [];
  const activeSpace = activeSpaceId(state.workspace);

  const openSession = (projectId: string) => {
    dispatch({ type: "open_session", projectId });
    if (isMobile) dispatch({ type: "set_sidebar_open", open: false });
  };

  const openPane = (pane: LooseAgentPane) => {
    dispatch({ type: "select_project", projectId: pane.project.id });
    dispatch({ type: "select_terminal", terminalId: pane.terminalId });
    if (isMobile) {
      dispatch({ type: "set_mobile_session_view", view: "terminal" });
      dispatch({ type: "set_sidebar_open", open: false });
    }
  };

  const startOrchestrator = async () => {
    const reply = (await run({ action: "orchestrator_open" }, "Starting the orchestrator")) as
      | { project_id?: string }
      | undefined;
    if (reply?.project_id) openSession(reply.project_id);
  };

  const openMenu = (event: React.MouseEvent, project: ApiProject, running: boolean) => {
    event.preventDefault();
    event.stopPropagation();
    setMenu({
      x: event.clientX,
      y: event.clientY,
      items: sessionMenuItems(project, running, spaces, activeSpace, run),
    });
  };

  const changeSort = () => {
    const next: AgentSort = sort === "activity" ? "name" : "activity";
    setSort(next);
    try {
      window.localStorage.setItem(SORT_KEY, next);
    } catch {
      // Private mode.
    }
  };

  const cardProps = { selectedId: state.selectedProjectId, folds, toggleFold, openSession, openMenu };
  const onlyOrchestrators =
    model.buckets.every((bucket) => bucket.rows.every((row) => row.orchestrator)) && !showClosed;

  return (
    <div className="px-2 py-2">
      <div className="mb-2 flex items-center gap-1 px-1">
        <button
          className="rounded-[3px] px-1.5 py-0.5 text-[10px] text-[var(--ok-text-muted)] hover:bg-[var(--ok-hover)] hover:text-[var(--ok-text)]"
          onClick={() => setShowClosed((prev) => !prev)}
          title={showClosed ? "Back to live agents" : "Closed agents"}
        >
          {showClosed ? "← live agents" : `closed ${model.closed.length}`}
        </button>
        {!showClosed && (
          <button
            className="rounded-[3px] px-1.5 py-0.5 text-[10px] text-[var(--ok-text-muted)] hover:bg-[var(--ok-hover)] hover:text-[var(--ok-text)]"
            onClick={changeSort}
            title="Change the order: most recently active, or by name"
          >
            by {sort}
          </button>
        )}
        <button
          className="icon-button ml-auto"
          title="New agent session"
          aria-label="New agent session"
          onClick={() => dispatch({ type: "set_new_agent_dialog", open: true })}
        >
          +
        </button>
      </div>

      {showClosed ? (
        <ClosedList
          closed={model.closed}
          selectedId={state.selectedProjectId}
          openSession={openSession}
          openMenu={openMenu}
        />
      ) : (
        <div className="space-y-2">
          {model.top.map((row) => (
            <AgentGroup key={row.project.id} row={row} {...cardProps} />
          ))}
          {model.orchestratorMissing && (
            <button
              className="w-full rounded-[var(--ok-radius)] border border-dashed border-[var(--ok-border)] px-2.5 py-2 text-left hover:bg-[var(--ok-hover)]"
              onClick={() => void startOrchestrator()}
            >
              <div className="text-[12px] text-[var(--ok-text-secondary)]">Orchestrator</div>
              <div className="text-[10px] text-[var(--ok-text-muted)]">Not running · click to start</div>
            </button>
          )}
          {onlyOrchestrators && (
            <div className="px-1 py-2 text-[11px] leading-4 text-[var(--ok-text-muted)]">
              No agent sessions. Start one with + above, or start work on a task from the desktop app.
            </div>
          )}
          {model.buckets.map((bucket) => (
            <Bucket key={bucket.repo?.id ?? "none"} bucket={bucket} {...cardProps} />
          ))}
          {model.loosePanes.length > 0 && (
            <div className="pt-1">
              <div className={`px-1 pb-1 ${SECTION_LABEL_CLASS}`} title="Panes that report an agent status and belong to no session">
                agents outside sessions
              </div>
              <div className="space-y-0.5">
                {model.loosePanes.map((pane) => (
                  <LoosePaneRow
                    key={pane.terminalId}
                    pane={pane}
                    selected={pane.terminalId === state.selectedTerminalId}
                    onOpen={() => openPane(pane)}
                  />
                ))}
              </div>
            </div>
          )}
        </div>
      )}
      {menu && <Menu anchor={menu} items={menu.items} onClose={() => setMenu(null)} />}
    </div>
  );
}

function sessionMenuItems(
  project: ApiProject,
  running: boolean,
  spaces: readonly ApiSpace[],
  activeSpace: string,
  run: ReturnType<typeof useAction>,
): MenuItem[] {
  const id = project.id;
  if (project.closed_at != null) {
    return [
      {
        label: "Resume session",
        disabled: project.cwd_missing,
        onSelect: () => void run({ action: "agent_reopen", project_id: id }, "Resuming the session"),
      },
      {
        label: "Start again from its brief",
        disabled: project.cwd_missing,
        onSelect: () => void run({ action: "agent_reopen", project_id: id, fresh: true }, "Starting the session"),
      },
    ];
  }
  const items: MenuItem[] = [
    {
      label: project.pinned ? "Unpin" : "Pin to top",
      onSelect: () => void run({ action: "toggle_project_pinned", project_id: id }, "Pinning"),
    },
    {
      label: "Rename",
      onSelect: () => {
        const name = window.prompt("Rename agent session", project.name)?.trim();
        if (name && name !== project.name) {
          void run({ action: "rename_project", project_id: id, name }, "Renaming");
        }
      },
    },
  ];
  for (const space of spaces) {
    if (space.id === activeSpace) continue;
    items.push({
      label: `Move to ${space.name}`,
      onSelect: () => void run({ action: "agent_move_to_space", project_id: id, space: space.id }, "Moving the session"),
    });
  }
  if (running && wantsAttention(sessionActivity(project, null))) {
    items.push({
      label: "Settle",
      separated: true,
      onSelect: () => void run({ action: "agent_settle", project_id: id }, "Settling the agent"),
    });
  }
  items.push(
    {
      label: "Stop agent",
      separated: true,
      disabled: !running,
      onSelect: () => void run({ action: "agent_stop", project_id: id }, "Stopping the agent"),
    },
    {
      label: "Close session",
      danger: true,
      onSelect: () => void run({ action: "agent_close", project_id: id }, "Closing the session"),
    },
  );
  return items;
}

interface CardProps {
  selectedId: string | null;
  folds: Set<string>;
  toggleFold: (key: string) => void;
  openSession: (projectId: string) => void;
  openMenu: (event: React.MouseEvent, project: ApiProject, running: boolean) => void;
}

function Bucket({ bucket, ...props }: { bucket: AgentBucket } & CardProps) {
  const key = `bucket:${bucket.repo?.id ?? "none"}`;
  const folded = props.folds.has(key);
  return (
    <section>
      <button
        className="flex w-full items-center gap-1.5 px-1 py-1 text-left"
        onClick={() => props.toggleFold(key)}
        aria-expanded={!folded}
      >
        <span className="w-2.5 text-[9px] text-[var(--ok-text-muted)]">{folded ? "▸" : "▾"}</span>
        <span
          className={`min-w-0 truncate text-[11px] font-bold ${
            folded && bucket.attention ? "text-[var(--ok-yellow)]" : "text-[var(--ok-text-secondary)]"
          }`}
        >
          {bucket.name}
        </span>
        <span className="ml-auto text-[10px] text-[var(--ok-text-muted)]">{bucket.rows.length}</span>
      </button>
      {!folded && (
        <div className="space-y-1.5">
          {bucket.rows.map((row) => (
            <AgentGroup key={row.project.id} row={row} {...props} />
          ))}
        </div>
      )}
    </section>
  );
}

/** A top-level agent's card with its sub-agents listed under it. */
function AgentGroup({ row, ...props }: { row: AgentRow } & CardProps) {
  const key = `subs:${row.project.id}`;
  const folded = props.folds.has(key);
  return (
    <div>
      <AgentCard row={row} {...props} />
      {row.children.length > 0 && (
        <div className="ml-2.5 border-l border-[var(--ok-border)] pl-1.5 pt-0.5">
          <button
            className={`w-full px-1 py-0.5 text-left text-[10px] hover:text-[var(--ok-text-secondary)] ${
              folded && row.children.some(rowWantsAttention)
                ? "text-[var(--ok-yellow)]"
                : "text-[var(--ok-text-muted)]"
            }`}
            onClick={() => props.toggleFold(key)}
            aria-expanded={!folded}
          >
            {folded ? "▸" : "▾"} {subtreeSummary(row)}
          </button>
          {!folded && <SubAgents rows={row.children} depth={0} {...props} />}
        </div>
      )}
    </div>
  );
}

function SubAgents({ rows, depth, ...props }: { rows: AgentRow[]; depth: number } & CardProps) {
  return (
    <>
      {rows.map((row) => (
        <div key={row.project.id}>
          <SubAgentLine row={row} depth={depth} {...props} />
          {row.children.length > 0 && <SubAgents rows={row.children} depth={depth + 1} {...props} />}
        </div>
      ))}
    </>
  );
}

/** One line for a sub-agent: state dot, ticket key, name, state. Its last status on hover. */
function SubAgentLine({ row, depth, selectedId, openSession, openMenu }: { row: AgentRow; depth: number } & CardProps) {
  const { project, activity } = row;
  const key = project.task_ref?.display_key;
  const agent = sessionAgent(project);
  const title = sessionTitle(project);
  return (
    <button
      className={`flex w-full items-center gap-1.5 rounded-[3px] px-1 py-1 text-left text-[11px] pointer-coarse:py-2 ${
        project.id === selectedId
          ? "bg-[var(--ok-selection)] text-white"
          : "text-[var(--ok-text-secondary)] hover:bg-[var(--ok-hover)]"
      }`}
      style={{ paddingLeft: 4 + depth * 10 }}
      title={project.agent?.status ? snippet(project.agent.status, 300) : title}
      onClick={() => openSession(project.id)}
      onContextMenu={(event) => openMenu(event, project, activity !== "stopped")}
    >
      <span className="h-1.5 w-1.5 flex-shrink-0 rounded-full" style={{ backgroundColor: ACTIVITY_COLOR[activity] }} />
      {key && <span className="flex-shrink-0 text-[10px] text-[var(--ok-text-muted)]">{key}</span>}
      <span className="min-w-0 flex-1 truncate">{title}</span>
      {agent && <span className="flex-shrink-0 font-mono text-[10px] text-[var(--ok-text-muted)]">{agent}</span>}
      <span className="flex-shrink-0 text-[10px]" style={{ color: ACTIVITY_COLOR[activity] }}>
        {ACTIVITY_LABEL[activity]}
      </span>
    </button>
  );
}

function AgentCard({ row, selectedId, openSession, openMenu }: { row: AgentRow } & CardProps) {
  const { project, activity } = row;
  const selected = project.id === selectedId;
  const attention = wantsAttention(activity);
  const tasks = linkedTasks(project);
  const agent = sessionAgent(project);
  const badge = row.orchestrator
    ? "orchestrator"
    : (tasks[0]?.display_key ?? (row.role === "custom" && agent ? agent : ROLE_BADGE[row.role]));
  const extraAgent = agent && badge !== agent ? agent : null;
  const body = project.agent?.status?.trim() || sessionGoal(project) || (tasks[0] && tasks[0].title !== sessionTitle(project) ? tasks[0].title : "");
  const tokens = project.agent_usage?.tokens;
  const question = attention ? project.agent?.question?.trim() : undefined;

  return (
    <div
      role="button"
      tabIndex={0}
      className={`group w-full cursor-pointer rounded-[var(--ok-radius)] border px-2.5 py-2 text-left transition-colors ${
        selected ? "bg-[var(--ok-selection)]/60" : "bg-[var(--ok-canvas)]/40 hover:bg-[var(--ok-hover)]"
      } ${row.pinned && !attention ? "border-[var(--ok-blue)]/50" : ""}`}
      style={{ borderColor: attention ? ACTIVITY_COLOR[activity] : row.pinned ? undefined : "var(--ok-border)" }}
      onClick={() => openSession(project.id)}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          openSession(project.id);
        }
      }}
      onContextMenu={(event) => openMenu(event, project, activity !== "stopped")}
    >
      <div className="flex items-center gap-1.5">
        <span
          className="flex-shrink-0 rounded-[3px] border border-[var(--ok-border)] px-1 text-[10px] leading-4 text-[var(--ok-text-secondary)]"
          title={tasks.length > 0 ? tasks.map((t) => `${t.display_key} ${t.title}`).join("\n") : undefined}
        >
          {badge}
          {tasks.length > 1 && <span className="text-[var(--ok-text-muted)]"> +{tasks.length - 1}</span>}
        </span>
        {extraAgent && (
          <span className="flex-shrink-0 font-mono text-[10px] text-[var(--ok-text-muted)]">
            {extraAgent}
          </span>
        )}
        <span className="min-w-0 flex-1 truncate text-[12px] font-bold text-[var(--ok-text)]">
          {sessionTitle(project)}
        </span>
        {row.pinned && <span className="flex-shrink-0 text-[10px] text-[var(--ok-blue)]" title="Pinned">pin</span>}
        <button
          className="icon-button h-[18px] w-[18px] flex-shrink-0 opacity-0 focus:opacity-100 group-hover:opacity-100 pointer-coarse:h-7 pointer-coarse:w-7 pointer-coarse:opacity-100"
          title="Session actions"
          aria-label="Session actions"
          onClick={(event) => openMenu(event, project, activity !== "stopped")}
        >
          ⋯
        </button>
      </div>
      {row.repos.length > 1 && (
        <div className="mt-0.5 truncate text-[10px] text-[var(--ok-text-muted)]">
          {row.repos.map((repo) => repo.name).join(" · ")}
        </div>
      )}
      {question ? (
        <div className="mt-1 line-clamp-2 text-[11px] leading-4 text-[var(--ok-text)]">{question}</div>
      ) : (
        body && <div className="mt-1 line-clamp-2 text-[11px] leading-4 text-[var(--ok-text-secondary)]">{body}</div>
      )}
      <div className="mt-1.5 flex items-center gap-2 text-[10px] text-[var(--ok-text-muted)]">
        <span
          className="inline-flex items-center gap-1 rounded-full px-1.5 leading-4"
          style={
            attention
              ? { backgroundColor: ACTIVITY_COLOR[activity], color: "var(--ok-canvas)" }
              : { color: ACTIVITY_COLOR[activity], border: "1px solid var(--ok-border)" }
          }
        >
          {!attention && (
            <span className="h-1.5 w-1.5 rounded-full" style={{ backgroundColor: ACTIVITY_COLOR[activity] }} />
          )}
          {ACTIVITY_LABEL[activity]}
        </span>
        {project.agent?.loop && <span title={`Loop until ${project.agent.loop.goal}`}>loop</span>}
        {tokens != null && tokens > 0 && <span className="ml-auto">{formatTokens(tokens)} tok</span>}
      </div>
    </div>
  );
}

function ClosedList({
  closed,
  selectedId,
  openSession,
  openMenu,
}: {
  closed: ApiProject[];
  selectedId: string | null;
  openSession: (projectId: string) => void;
  openMenu: (event: React.MouseEvent, project: ApiProject, running: boolean) => void;
}) {
  if (closed.length === 0) {
    return <div className="px-1 py-2 text-[11px] text-[var(--ok-text-muted)]">No closed agent sessions.</div>;
  }
  return (
    <div className="space-y-0.5">
      {closed.map((project) => {
        const role = agentRole(project);
        const key = project.task_ref?.display_key;
        return (
          <button
            key={project.id}
            className={`w-full rounded-[3px] px-2 py-1.5 text-left pointer-coarse:py-2.5 ${
              project.id === selectedId ? "bg-[var(--ok-selection)]" : "hover:bg-[var(--ok-hover)]"
            }`}
            onClick={() => openSession(project.id)}
            onContextMenu={(event) => openMenu(event, project, false)}
          >
            <div className="flex items-center gap-1.5">
              <span className="flex-shrink-0 rounded-[3px] border border-[var(--ok-border)] px-1 text-[10px] leading-4 text-[var(--ok-text-muted)]">
                {key ?? (role ? ROLE_BADGE[role] : "agent")}
              </span>
              <span className="min-w-0 flex-1 truncate text-[12px] text-[var(--ok-text-secondary)]">
                {sessionTitle(project)}
              </span>
            </div>
            <div className="mt-0.5 text-[10px] text-[var(--ok-text-muted)]">
              closed {formatAgo(project.closed_at ?? 0)}
              {formatAgo(project.closed_at ?? 0) === "just now" ? "" : " ago"}
              {project.cwd_missing ? " · worktree removed" : ""}
            </div>
          </button>
        );
      })}
    </div>
  );
}

function LoosePaneRow({ pane, selected, onOpen }: { pane: LooseAgentPane; selected: boolean; onOpen: () => void }) {
  const custom = pane.status.custom ? snippet(pane.status.custom) : "";
  return (
    <button
      className={`flex w-full items-start gap-1.5 rounded-[3px] px-2 py-1.5 text-left pointer-coarse:py-2.5 ${
        selected ? "bg-[var(--ok-selection)]" : "hover:bg-[var(--ok-hover)]"
      }`}
      title={`${pane.status.lifecycle}${custom ? ` · ${custom}` : ""}`}
      onClick={onOpen}
    >
      <span
        className="mt-1 h-1.5 w-1.5 flex-shrink-0 rounded-full"
        style={{ backgroundColor: LIFECYCLE_COLOR[pane.status.lifecycle] ?? LIFECYCLE_COLOR.unknown }}
      />
      <span className="min-w-0 flex-1">
        <span className="block truncate text-[12px] text-[var(--ok-text)]">{pane.name}</span>
        <span className="block truncate text-[10px] text-[var(--ok-text-muted)]">
          {pane.project.name}
          {custom ? ` · ${custom}` : ""}
        </span>
      </span>
    </button>
  );
}
