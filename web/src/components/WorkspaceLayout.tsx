import { useEffect, useRef, useState } from "react";
import { useApp } from "../state/store";
import { postAction } from "../api/client";
import type { ApiProject, StateResponse } from "../api/types";
import { useIsMobile } from "../hooks/useIsMobile";
import { useAgentAttention } from "../hooks/useAgentAttention";
import { useSessionShortcuts } from "../hooks/useSessionShortcuts";
import { useSetupStatus } from "../hooks/useSetupStatus";
import { collectTerminalIds } from "../utils/layout";
import { Sidebar } from "./Sidebar";
import { TerminalArea } from "./TerminalArea";
import { TerminalPane } from "./TerminalPane";
import { StatusBar } from "./StatusBar";
import { GitPanel } from "./GitPanel";
import { FileViewerModal } from "./FileViewerModal";
import { ClaudePanelHost } from "./ClaudePanel";
import { Toasts } from "./Toasts";
import { AgentSessionPanel } from "./agents/AgentSessionPanel";
import { NewAgentDialogHost } from "./agents/NewAgentDialog";
import { SetupPage } from "./setup/SetupPage";
import { ACTIVITY_COLOR } from "./agents/agentStyles";
import { ACTIVITY_LABEL, agentPane, isAgentSession, liveTerminals, sessionActivity, sessionTitle } from "../utils/agents";
import { activeSpaceId, inSpace } from "../utils/sidebar";

export function WorkspaceLayout() {
  const isMobile = useIsMobile();
  useAgentAttention();
  useSessionShortcuts();
  useSetupStatus();
  return (
    <>
      {isMobile ? <MobileLayout /> : <DesktopLayout />}
      <ClaudePanelHost />
      <NewAgentDialogHost />
      <Toasts />
    </>
  );
}

function DesktopLayout() {
  const { state } = useApp();
  const [fileViewerProjectId, setFileViewerProjectId] = useState<string | null>(null);
  // A focused project is shown alone; one that is gone falls back to the columns.
  const focused = state.focusedProjectId
    ? state.workspace?.projects.find((project) => project.id === state.focusedProjectId)
    : undefined;
  const projects = focused
    ? [focused]
    : resolveOverviewProjects(state.workspace, state.selectedProjectId);
  const fileViewerProject = state.workspace?.projects.find((project) => project.id === fileViewerProjectId);
  useRequestGitPollForVisibleProjects(projects, state.selectedProjectId);

  return (
    <div className="app-shell flex h-screen flex-col">
      <div className="flex flex-1 min-h-0">
        <aside className="app-sidebar w-64 flex-shrink-0 border-r">
          <Sidebar />
        </aside>
        <main className="project-overview flex min-w-0 flex-1 flex-col">
          {state.setupOpen ? (
            <SetupPage />
          ) : (
          <div className="project-strip">
            {state.workspace ? (
              projects.length > 0 ? (
                projects.map((project) => (
                  <ProjectColumn
                    key={project.id}
                    project={project}
                    selected={project.id === state.selectedProjectId}
                    focused={project.id === focused?.id}
                    onOpenFiles={() => setFileViewerProjectId(project.id)}
                  />
                ))
              ) : (
                <OverviewEmptyState label="No projects in this workspace" />
              )
            ) : (
              <OverviewEmptyState label="Loading workspace..." />
            )}
          </div>
          )}
        </main>
      </div>
      <StatusBar />
      {fileViewerProject && (
        <FileViewerModal
          project={fileViewerProject}
          onClose={() => setFileViewerProjectId(null)}
        />
      )}
    </div>
  );
}

function useRequestGitPollForVisibleProjects(
  projects: readonly ApiProject[],
  selectedProjectId: string | null,
): void {
  const previousVisibleProjectIds = useRef<Set<string>>(new Set());

  useEffect(() => {
    const nextVisibleProjectIds = new Set(projects.map((project) => project.id));
    for (const project of projects) {
      if (previousVisibleProjectIds.current.has(project.id)) {
        continue;
      }
      requestGitPoll(project.id);
    }
    previousVisibleProjectIds.current = nextVisibleProjectIds;
  }, [projects]);

  useEffect(() => {
    if (selectedProjectId) {
      requestGitPoll(selectedProjectId);
    }
  }, [selectedProjectId]);
}

function requestGitPoll(projectId: string): void {
  postAction({ action: "git_status", project_id: projectId }).catch(() => {});
}

function ProjectColumn({
  project,
  selected,
  focused,
  onOpenFiles,
}: {
  project: ApiProject;
  selected: boolean;
  focused: boolean;
  onOpenFiles: () => void;
}) {
  const { state, dispatch } = useApp();
  const accent = folderAccent(project.folder_color);
  const terminalCount = collectTerminalIds(project.layout).length;
  const session = isAgentSession(project);
  const closed = project.closed_at != null;
  const activity = session ? sessionActivity(project, liveTerminals(state.workspace)) : null;
  const dot = activity ? (closed ? "var(--ok-text-muted)" : ACTIVITY_COLOR[activity]) : accent;
  // A closed session has nothing to run: its info is all there is to show.
  const infoOpen = session && (state.sessionInfoOpen || closed);
  const ref = useRef<HTMLElement>(null);

  // Picked in the sidebar, it may be a column far off to the side.
  useEffect(() => {
    if (selected) ref.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [selected]);

  return (
    <section
      ref={ref}
      className="project-column flex min-h-0 flex-col"
      data-selected={selected && !focused}
      data-focused={focused}
      data-session-info={infoOpen && !closed}
      onMouseDown={() => dispatch({ type: "select_project", projectId: project.id })}
    >
      <div className="h-px flex-shrink-0" style={{ backgroundColor: dot }} />
      <header className="project-header flex min-h-[44px] flex-shrink-0 items-center gap-3 border-b px-3 py-2">
        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 items-center gap-2">
            <span
              className="h-2 w-2 flex-shrink-0 rounded-full"
              style={{ backgroundColor: dot }}
            />
            <h2 className="truncate text-[13px] font-bold leading-4 text-[var(--ok-text)]">
              {session ? sessionTitle(project) : project.name}
            </h2>
            {project.pinned && (
              <span className="rounded-[3px] border border-[var(--ok-border)] px-1 text-[10px] text-[var(--ok-text-muted)]">
                pin
              </span>
            )}
          </div>
          <div className="mt-1 flex min-w-0 items-center gap-2 text-[10px] text-[var(--ok-text-muted)]">
            {activity && (
              <span className="flex-shrink-0" style={{ color: dot }}>
                {closed ? "closed" : ACTIVITY_LABEL[activity]}
              </span>
            )}
            <span className="truncate">{compactPath(project.path)}</span>
            {!closed && <span className="flex-shrink-0">{terminalCount} term{terminalCount === 1 ? "" : "s"}</span>}
          </div>
        </div>
        <div className="flex flex-shrink-0 items-center gap-1">
          <button
            className="rounded-[3px] px-2 py-1 text-[11px] text-[var(--ok-text-muted)] hover:bg-[var(--ok-hover)] hover:text-[var(--ok-text)]"
            title={focused ? "Back to all projects" : "Show this one alone"}
            onMouseDown={(event) => event.stopPropagation()}
            onClick={() =>
              dispatch({ type: "set_focused_project", projectId: focused ? null : project.id })
            }
          >
            {focused ? "all" : "focus"}
          </button>
          {session && !closed && (
            <button
              className={`rounded-[3px] px-2 py-1 text-[11px] hover:bg-[var(--ok-hover)] hover:text-[var(--ok-text)] ${
                infoOpen ? "text-[var(--ok-text)]" : "text-[var(--ok-text-muted)]"
              }`}
              title={infoOpen ? "Hide the session info" : "Show the session info"}
              aria-pressed={infoOpen}
              onMouseDown={(event) => event.stopPropagation()}
              onClick={() => dispatch({ type: "set_session_info_open", open: !state.sessionInfoOpen })}
            >
              info
            </button>
          )}
          <button
            className="rounded-[3px] px-2 py-1 text-[11px] text-[var(--ok-text-muted)] hover:bg-[var(--ok-hover)] hover:text-[var(--ok-text)]"
            title="Open files"
            onMouseDown={(event) => event.stopPropagation()}
            onClick={onOpenFiles}
          >
            files
          </button>
          {!closed && (
            <button
              className="icon-button"
              title="New terminal"
              aria-label="New terminal"
              onMouseDown={(event) => event.stopPropagation()}
              onClick={() => postAction({ action: "create_terminal", project_id: project.id }).catch(() => {})}
            >
              +
            </button>
          )}
          <button
            className="icon-button"
            title={project.show_in_overview ? "Hide from overview" : "Show in overview"}
            aria-label={project.show_in_overview ? "Hide from overview" : "Show in overview"}
            onMouseDown={(event) => event.stopPropagation()}
            onClick={() =>
              postAction({
                action: "set_project_show_in_overview",
                project_id: project.id,
                show: !project.show_in_overview,
              }).catch(() => {})
            }
          >
            {project.show_in_overview ? "H" : "S"}
          </button>
        </div>
      </header>
      {!closed && <GitPanel project={project} />}
      <div className="flex min-h-0 flex-1">
        {infoOpen && (
          <div className={closed ? "min-w-0 flex-1" : "session-info min-h-0"}>
            <AgentSessionPanel project={project} />
          </div>
        )}
        {!closed && (
          <div className="min-h-0 min-w-0 flex-1">
            {project.layout ? (
              <TerminalArea layout={project.layout} project={project} />
            ) : (
              <ProjectEmptyState project={project} />
            )}
          </div>
        )}
      </div>
    </section>
  );
}

function ProjectEmptyState({ project }: { project: ApiProject }) {
  return (
    <div className="flex h-full items-center justify-center bg-[var(--ok-panel)] px-4 text-center">
      <div className="max-w-72">
        <div className="mb-2 text-[11px] text-[var(--ok-text-muted)]">empty project</div>
        <button
          className="border border-[var(--ok-border)] bg-[var(--ok-header)] px-3 py-2 text-[12px] text-[var(--ok-text)] hover:bg-[var(--ok-hover)]"
          onClick={() => postAction({ action: "create_terminal", project_id: project.id }).catch(() => {})}
        >
          New Terminal
        </button>
      </div>
    </div>
  );
}

function OverviewEmptyState({ label }: { label: string }) {
  return (
    <div className="flex h-full flex-1 items-center justify-center text-[12px] text-[var(--ok-text-muted)]">
      {label}
    </div>
  );
}

/**
 * The columns of the overview: the active space's projects that are shown,
 * plus the selected one. Closed agent sessions are history: one appears only
 * while it is the selected project.
 */
function resolveOverviewProjects(workspace: StateResponse | null, selectedProjectId: string | null): ApiProject[] {
  if (!workspace) return [];
  const space = activeSpaceId(workspace);
  const projects = workspace.projects.filter((project) => inSpace(space, project.space_id));
  const visible = projects.filter((project) => project.show_in_overview && project.closed_at == null);
  const selected = selectedProjectId
    ? projects.find((project) => project.id === selectedProjectId)
    : undefined;
  if (!selected) {
    return visible.length > 0 ? visible : projects.slice(0, 1);
  }
  if (visible.some((project) => project.id === selected.id)) {
    return visible;
  }
  return [selected, ...visible];
}

function compactPath(path: string): string {
  const parts = path.split("/").filter(Boolean);
  if (parts.length <= 3) return path;
  return `.../${parts.slice(-3).join("/")}`;
}

function folderAccent(color: string | undefined): string {
  switch (color) {
    case "red":
      return "#e06c75";
    case "orange":
      return "#d19a66";
    case "yellow":
      return "#e5c07b";
    case "lime":
      return "#a3d955";
    case "green":
      return "#98c379";
    case "teal":
      return "#2fbda0";
    case "cyan":
      return "#56d7e5";
    case "blue":
      return "#61afef";
    case "indigo":
      return "#818cf8";
    case "purple":
      return "#c678dd";
    case "pink":
      return "#e06c9f";
    default:
      return "#8a9199";
  }
}

function MobileLayout() {
  const { state, dispatch } = useApp();
  const project = state.workspace?.projects.find(
    (p) => p.id === state.selectedProjectId,
  );
  useRequestGitPollForVisibleProjects(project ? [project] : [], state.selectedProjectId);

  const terminalIds = project ? collectTerminalIds(project.layout) : [];

  // Auto-select first terminal when project changes or selected terminal disappears
  useEffect(() => {
    if (!project) return;
    const ids = collectTerminalIds(project.layout);
    if (ids.length === 0) {
      dispatch({ type: "select_terminal", terminalId: null });
      return;
    }
    if (!state.selectedTerminalId || !ids.includes(state.selectedTerminalId)) {
      dispatch({ type: "select_terminal", terminalId: ids[0] });
    }
  }, [project, state.selectedTerminalId, dispatch]);

  const selectedTerminalId = state.selectedTerminalId;
  const terminalName = selectedTerminalId && project
    ? project.terminal_names[selectedTerminalId] ?? undefined
    : undefined;
  const session = project !== undefined && isAgentSession(project);
  const closed = project?.closed_at != null;
  const pane = project ? agentPane(project.layout) : null;
  // A session is one view at a time here: its info, or its terminal.
  const showInfo = session && (closed || state.mobileSessionView === "info");
  const tabButton = (view: "info" | "terminal", label: string) => (
    <button
      role="tab"
      aria-selected={state.mobileSessionView === view}
      className={`flex-1 border-b-2 py-2.5 text-[12px] font-bold ${
        state.mobileSessionView === view
          ? "border-[var(--ok-blue)] text-[var(--ok-text)]"
          : "border-transparent text-[var(--ok-text-muted)]"
      }`}
      onClick={() => dispatch({ type: "set_mobile_session_view", view })}
    >
      {label}
    </button>
  );

  return (
    <div className="flex flex-col h-screen">
      {/* Hamburger button */}
      <button
        className="absolute top-2 left-2 z-30 p-2 rounded bg-zinc-800 text-zinc-300 hover:bg-zinc-700"
        onClick={() => dispatch({ type: "set_sidebar_open", open: true })}
      >
        <svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round">
          <line x1="3" y1="5" x2="17" y2="5" />
          <line x1="3" y1="10" x2="17" y2="10" />
          <line x1="3" y1="15" x2="17" y2="15" />
        </svg>
      </button>

      {/* Drawer overlay */}
      {state.sidebarOpen && (
        <>
          <div
            className="fixed inset-0 z-40 bg-black/50"
            onClick={() => dispatch({ type: "set_sidebar_open", open: false })}
          />
          <div className="fixed inset-y-0 left-0 z-50 w-72 border-r border-zinc-800 animate-slide-in-left">
            <Sidebar isMobile />
          </div>
        </>
      )}

      {session && !closed && !state.setupOpen && (
        <div role="tablist" className="flex flex-shrink-0 border-b border-[var(--ok-border)] bg-[var(--ok-header)] pl-14">
          {tabButton("info", "Info")}
          {tabButton("terminal", "Terminal")}
        </div>
      )}

      {/* Main terminal area */}
      <main className="flex-1 min-h-0">
        {state.setupOpen ? (
          <div className="h-full pt-12">
            <SetupPage />
          </div>
        ) : showInfo && project ? (
          <div className={`h-full ${closed ? "pt-12" : ""}`}>
            <AgentSessionPanel project={project} />
          </div>
        ) : selectedTerminalId && project ? (
          <TerminalPane
            terminalId={selectedTerminalId}
            name={terminalName}
            projectId={project.id}
            path={[]}
            hideSplitActions
            agent={pane?.terminal_id === selectedTerminalId}
          />
        ) : session && project && pane ? (
          <TerminalPane terminalId={null} projectId={project.id} path={[]} hideSplitActions agent />
        ) : (
          <div className="flex items-center justify-center h-full text-zinc-500">
            {state.workspace ? (
              project ? (
                terminalIds.length === 0 ? (
                  <button
                    className="px-4 py-2 rounded bg-zinc-700 hover:bg-zinc-600 text-zinc-200 transition-colors"
                    onClick={() => postAction({ action: "create_terminal", project_id: project.id })}
                  >
                    New Terminal
                  </button>
                ) : (
                  "Select a terminal"
                )
              ) : (
                "Open the menu to select a project"
              )
            ) : (
              "Loading..."
            )}
          </div>
        )}
      </main>
      <StatusBar />
    </div>
  );
}
