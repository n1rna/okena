import { useApp } from "../state/store";
import { SidebarProject } from "./SidebarProject";
import { SpaceSelector } from "./SpaceSelector";
import { buildSidebarItems } from "../utils/sidebar";
import { AgentsList } from "./agents/AgentsList";
import { ResidentsDock } from "./agents/ResidentsDock";
import { buildAgentsModel, isAgentSession } from "../utils/agents";
import type { SidebarTab } from "../state/store";
import { blockingCount } from "../utils/setup";

/** The Setup entry's count: rows that are `todo` or `error`; nothing when none are. */
export function SetupCount({ left }: { left: number }) {
  if (left <= 0) return null;
  return (
    <span
      className="rounded-full bg-[var(--ok-yellow)] px-1.5 text-[10px] leading-4 text-[var(--ok-canvas)]"
      title={`${left} left to do`}
    >
      {left}
    </span>
  );
}

export function Sidebar({ isMobile = false }: { isMobile?: boolean }) {
  const { state, dispatch } = useApp();
  // Agent sessions have their own list; here they would bury the repos.
  const items = buildSidebarItems(state.workspace)
    .filter((item) => item.type === "folder" || !isAgentSession(item.project))
    .map((item) =>
      item.type === "folder"
        ? { ...item, projects: item.projects.filter((node) => !isAgentSession(node.project)) }
        : item,
    );
  const waiting = buildAgentsModel(state.workspace).attention.length;
  const setupLeft = blockingCount(state.setupStatus);
  const tab = state.sidebarTab;
  const tabButton = (id: SidebarTab, label: string, badge?: number) => (
    <button
      role="tab"
      aria-selected={tab === id}
      className={`flex flex-1 items-center justify-center gap-1.5 border-b-2 px-2 py-2 text-[11px] font-bold uppercase tracking-wide pointer-coarse:py-3 ${
        tab === id
          ? "border-[var(--ok-blue)] text-[var(--ok-text)]"
          : "border-transparent text-[var(--ok-text-muted)] hover:text-[var(--ok-text-secondary)]"
      }`}
      onClick={() => dispatch({ type: "set_sidebar_tab", tab: id })}
    >
      {label}
      {badge != null && badge > 0 && (
        <span
          className="rounded-full bg-[var(--ok-yellow)] px-1.5 text-[10px] leading-4 text-[var(--ok-canvas)]"
          title={`${badge} waiting on you`}
        >
          {badge}
        </span>
      )}
    </button>
  );

  return (
    <div className="h-full overflow-y-auto bg-[var(--ok-panel)]">
      <SpaceSelector workspace={state.workspace} />
      <div className="flex items-center gap-2 border-b border-[var(--ok-border)] px-3 py-3">
        <div className="min-w-0 flex-1">
          <div className="text-[13px] font-bold leading-4 text-[var(--ok-text)]">Okena</div>
          <div className="mt-1 text-[10px] text-[var(--ok-text-muted)]">remote workspace</div>
        </div>
        <button
          aria-pressed={state.setupOpen}
          className={`flex flex-shrink-0 items-center gap-1.5 rounded-[3px] border px-2 py-1 text-[11px] hover:bg-[var(--ok-hover)] pointer-coarse:py-2 ${
            state.setupOpen
              ? "border-[var(--ok-blue)] text-[var(--ok-text)]"
              : "border-[var(--ok-border)] text-[var(--ok-text-secondary)]"
          }`}
          title="What is set up on this machine, and what is left"
          onClick={() => {
            dispatch({ type: "set_setup_open", open: !state.setupOpen });
            dispatch({ type: "set_sidebar_open", open: false });
          }}
        >
          Setup
          <SetupCount left={setupLeft} />
        </button>
      </div>
      <ResidentsDock isMobile={isMobile} />
      <div role="tablist" className="flex border-b border-[var(--ok-border)]">
        {tabButton("agents", "Agents", waiting)}
        {tabButton("projects", "Projects")}
      </div>
      {tab === "agents" ? (
        <AgentsList isMobile={isMobile} />
      ) : (
      <div className="px-2 py-2">
        <div className="space-y-0.5">
          {items.map((item) => {
            if (item.type === "folder") {
              return (
                <div key={item.folder.id} className="space-y-0.5">
                  <div className="flex items-center gap-1.5 px-2 py-1 text-[11px] font-medium text-[var(--ok-text-secondary)]">
                    <span className="truncate">{item.folder.name}</span>
                    <span className="ml-auto text-[var(--ok-text-muted)]">{item.projects.length}</span>
                  </div>
                  {item.projects.map((node) => (
                    <SidebarProject
                      key={node.project.id}
                      project={node.project}
                      worktrees={node.worktrees}
                      selected={node.project.id === state.selectedProjectId}
                      isMobile={isMobile}
                      depth={1}
                    />
                  ))}
                </div>
              );
            }

            return (
              <SidebarProject
                key={item.project.id}
                project={item.project}
                worktrees={item.worktrees}
                selected={item.project.id === state.selectedProjectId}
                isMobile={isMobile}
              />
            );
          })}
        </div>
      </div>
      )}
    </div>
  );
}
