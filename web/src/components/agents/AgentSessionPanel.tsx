import { useEffect, useMemo, useRef, useState } from "react";
import type {
  AgentLoop,
  ApiProject,
  LoopPhase,
  TaskRef,
  VerificationRun,
  VerificationStepState,
} from "../../api/types";
import { useAction } from "../../hooks/useAction";
import { shortcutLabel } from "../../utils/sessionCommands";
import { useCoarsePointer } from "../../hooks/useCoarsePointer";
import { useApp } from "../../state/store";
import {
  ACTIVITY_LABEL,
  ROLE_BADGE,
  agentCommand,
  agentPane,
  agentRole,
  isOrchestrator,
  linkedTasks,
  liveTerminals,
  parentAgent,
  resumable,
  sessionActivity,
  sessionGoal,
  sessionRepos,
  sessionTitle,
  sessionWorktrees,
  subAgents,
  wantsAttention,
} from "../../utils/agents";
import { formatAgo, formatCost, formatDuration, formatTokens, safeHref } from "../../utils/format";
import { checkoutBranch, deriveSessionAssets, type SessionAsset } from "../../utils/sessionAssets";
import { TEXT_INPUT_CLASS } from "../claudeStyles";
import {
  ACTIVITY_COLOR,
  CHIP_CLASS,
  PR_STATE_COLOR,
  SECTION_LABEL_CLASS,
  SMALL_BUTTON_CLASS,
  SMALL_DANGER_BUTTON_CLASS,
  SMALL_PRIMARY_BUTTON_CLASS,
} from "./agentStyles";

/**
 * Everything okena knows about one agent session: what its agent is doing and
 * waiting on, how to steer it, what it is for, where it works and what it has
 * produced. The web counterpart of the desktop's session panel.
 */
export function AgentSessionPanel({ project }: { project: ApiProject }) {
  const { state, dispatch } = useApp();
  const run = useAction();
  const projects = state.workspace?.projects ?? [];
  const live = useMemo(() => liveTerminals(state.workspace), [state.workspace]);

  const closed = project.closed_at != null;
  const activity = sessionActivity(project, live);
  const running = activity !== "stopped";
  const attention = !closed && wantsAttention(activity);
  const report = project.agent;
  const role = agentRole(project);
  const canResume = resumable(project, projects);
  const command = agentCommand(project);
  const pane = agentPane(project.layout);
  const agentTerminalId = pane?.terminal_id ?? null;
  const claudeConnected =
    agentTerminalId != null && (state.workspace?.claude_sessions?.includes(agentTerminalId) ?? false);
  const dialogCount = agentTerminalId ? (state.workspace?.claude_dialogs?.[agentTerminalId] ?? 0) : 0;

  const tasks = linkedTasks(project);
  const goal = sessionGoal(project);
  const parent = parentAgent(project, projects);
  const children = subAgents(project, projects);
  const worktrees = sessionWorktrees(project, projects);
  const repos = sessionRepos(project, projects);
  const assets = useMemo(() => {
    const byId = new Map(projects.map((p) => [p.id, p]));
    return deriveSessionAssets(
      project,
      worktrees.map((worktree) => ({
        worktree,
        project: byId.get(worktree.worktree_info?.parent_project_id ?? "")?.name ?? worktree.name,
      })),
    );
    // `worktrees` is derived from `projects`, whose identity changes with every snapshot.
  }, [project, projects]);

  const openSession = (id: string) => dispatch({ type: "open_session", projectId: id });
  const id = project.id;

  return (
    <div className="flex h-full min-h-0 flex-col overflow-y-auto bg-[var(--ok-panel)] text-[12px] text-[var(--ok-text)]">
      {/* Hero */}
      <div className="border-b border-[var(--ok-border)] px-3 py-3">
        <div className="flex items-start gap-2">
          <span
            className="mt-1.5 h-2 w-2 flex-shrink-0 rounded-full"
            style={{ backgroundColor: closed ? "var(--ok-text-muted)" : ACTIVITY_COLOR[activity] }}
          />
          <div className="min-w-0 flex-1">
            <div className="break-words text-[13px] font-bold leading-5">{sessionTitle(project)}</div>
            <div className="text-[11px]" style={{ color: closed ? "var(--ok-text-muted)" : ACTIVITY_COLOR[activity] }}>
              {closed ? `closed ${ago(project.closed_at!)}` : ACTIVITY_LABEL[activity]}
              {!closed && report?.reported_at != null && (
                <span className="text-[var(--ok-text-muted)]"> · reported {ago(report.reported_at)}</span>
              )}
            </div>
          </div>
        </div>
        <div className="mt-2 flex flex-wrap gap-1">
          <span className={CHIP_CLASS}>{isOrchestrator(project) ? "orchestrator" : role ? ROLE_BADGE[role] : "session"}</span>
          {command && <span className={CHIP_CLASS}>{command}</span>}
          {project.agent_usage?.tokens != null && project.agent_usage.tokens > 0 && (
            <span className={CHIP_CLASS} title={project.agent_usage.output_only ? "Output tokens only" : "Tokens used"}>
              {formatTokens(project.agent_usage.tokens)} tokens
            </span>
          )}
          {project.agent_usage?.cost_usd != null && (
            <span className={CHIP_CLASS}>{formatCost(project.agent_usage.cost_usd)} cost</span>
          )}
          {repos.map((repo) => (
            <span key={repo.id} className={CHIP_CLASS}>
              {repo.name}
            </span>
          ))}
          {report?.loop && !loopFinished(report.loop.phase) && <span className={CHIP_CLASS}>loop · {report.loop.goal}</span>}
        </div>
        <CopyPath path={project.path} missing={project.cwd_missing} />

        <div className="mt-2.5 flex flex-wrap gap-1.5">
          {closed ? (
            <>
              <button
                className={SMALL_PRIMARY_BUTTON_CLASS}
                disabled={!canResume || project.cwd_missing}
                title={
                  project.cwd_missing
                    ? "Its working directory is gone"
                    : canResume
                      ? `Reopen the session and resume its conversation (${shortcutLabel("start")})`
                      : "This agent's conversation cannot be resumed"
                }
                onClick={() => void run({ action: "agent_reopen", project_id: id }, "Resuming the session")}
              >
                Resume session
              </button>
              <button
                className={SMALL_BUTTON_CLASS}
                disabled={project.cwd_missing}
                title={`Reopen the session with a new conversation from its brief (${shortcutLabel(canResume ? "fresh" : "start")})`}
                onClick={() => void run({ action: "agent_reopen", project_id: id, fresh: true }, "Starting the session")}
              >
                Start again from brief
              </button>
            </>
          ) : running ? (
            <>
              <button
                className={SMALL_BUTTON_CLASS}
                title={`Stop the agent's process. Its pane stays, and Start or Resume bring it back. (${shortcutLabel("stop")})`}
                onClick={() => void run({ action: "agent_stop", project_id: id }, "Stopping the agent")}
              >
                Stop agent
              </button>
              {canResume && (
                <button
                  className={SMALL_BUTTON_CLASS}
                  title={`Restart the agent and resume its conversation (${shortcutLabel("start")})`}
                  onClick={() => void run({ action: "agent_restart", project_id: id }, "Restarting the agent")}
                >
                  Restart
                </button>
              )}
            </>
          ) : (
            <>
              {canResume && (
                <button
                  className={SMALL_PRIMARY_BUTTON_CLASS}
                  title={`Start the agent and resume its conversation (${shortcutLabel("start")})`}
                  onClick={() => void run({ action: "agent_restart", project_id: id }, "Resuming the agent")}
                >
                  Resume session
                </button>
              )}
              <button
                className={canResume ? SMALL_BUTTON_CLASS : SMALL_PRIMARY_BUTTON_CLASS}
                title={`Start a new conversation from the session's brief (${shortcutLabel(canResume ? "fresh" : "start")})`}
                onClick={() => void run({ action: "agent_start", project_id: id }, "Starting the agent")}
              >
                Start again from brief
              </button>
            </>
          )}
          {claudeConnected && agentTerminalId && (
            <button
              className={SMALL_BUTTON_CLASS}
              title="Read the conversation, answer its dialogs and send prompts"
              onClick={() => dispatch({ type: "open_claude_panel", terminalId: agentTerminalId })}
            >
              Claude chat
              {dialogCount > 0 && (
                <span className="ml-1.5 rounded-full bg-[var(--ok-red)] px-1.5 text-[10px] font-bold text-white">
                  {dialogCount}
                </span>
              )}
            </button>
          )}
        </div>
      </div>

      <div className="flex flex-col gap-4 px-3 py-3">
        {attention && (
          <div
            className="rounded-[var(--ok-radius)] border px-2.5 py-2"
            style={{ borderColor: ACTIVITY_COLOR[activity] }}
          >
            <div className="text-[10px] font-bold uppercase tracking-wide" style={{ color: ACTIVITY_COLOR[activity] }}>
              {ACTIVITY_LABEL[activity]}
            </div>
            {report?.question?.trim() ? (
              <div className="mt-1 whitespace-pre-wrap break-words leading-5">{report.question}</div>
            ) : (
              <div className="mt-1 text-[var(--ok-text-secondary)]">
                {dialogCount > 0
                  ? "The agent is asking for permission or an answer: open Claude chat."
                  : "The agent is waiting on you. Its terminal says what for."}
              </div>
            )}
          </div>
        )}

        {report?.status?.trim() && (
          <Section label={closed ? "Last report" : "Status"}>
            <div className="whitespace-pre-wrap break-words leading-5 text-[var(--ok-text-secondary)]">
              {report.status}
            </div>
            {closed && report.question?.trim() && (
              <div className="mt-1 whitespace-pre-wrap break-words leading-5">{report.question}</div>
            )}
          </Section>
        )}

        {!closed && running && (
          <InstructionComposer
            key={id}
            projectId={id}
            suggestions={report?.suggestions ?? []}
            placeholder={attention && report?.question ? "Answer the agent" : "Send the agent an instruction"}
          />
        )}

        {tasks.length > 0 && (
          <Section label={tasks.length === 1 ? "Task" : "Tasks"}>
            <div className="flex flex-col gap-1.5">
              {tasks.map((task) => (
                <TaskCard key={`${task.id.provider}:${task.id.external_id}`} task={task} />
              ))}
            </div>
          </Section>
        )}

        {goal && (
          <Section label="Goal">
            <div className="whitespace-pre-wrap break-words leading-5 text-[var(--ok-text-secondary)]">{goal}</div>
          </Section>
        )}

        {parent && (
          <Section label="Parent agent">
            <SessionLink session={parent} live={live} onOpen={openSession} />
          </Section>
        )}

        {children.length > 0 && (
          <Section
            label="Sub-agents"
            note={waitingNote(children.filter((c) => c.closed_at == null && wantsAttention(sessionActivity(c, live))).length)}
          >
            <div className="flex flex-col gap-0.5">
              {children.map((child) => (
                <SessionLink key={child.id} session={child} live={live} onOpen={openSession} />
              ))}
            </div>
          </Section>
        )}

        {worktrees.length > 0 && (
          <Section label="Worktrees">
            <div className="flex flex-col gap-1.5">
              {worktrees.map((worktree) => (
                <WorktreeCard
                  key={worktree.id}
                  worktree={worktree}
                  onOpen={() => dispatch({ type: "select_project", projectId: worktree.id })}
                />
              ))}
            </div>
          </Section>
        )}

        {(assets.length > 0 || report?.loop) && (
          <Section label="Produced">
            <div className="flex flex-col gap-1.5">
              {assets.map((asset, index) => (
                <AssetCard key={`${asset.url ?? asset.title}:${index}`} asset={asset} />
              ))}
            </div>
            {!closed && <LoopStrip projectId={id} loop={report?.loop} hasOpenPr={assets.some(isOpenPr)} />}
          </Section>
        )}

        {(project.verification_runs?.length ?? 0) > 0 && (
          <Section label="Testing">
            <div className="flex flex-col gap-2">
              {[...project.verification_runs!].reverse().map((verification) => (
                <VerificationCard key={verification.id} run={verification} />
              ))}
            </div>
          </Section>
        )}

        <SessionActions project={project} closed={closed} />
      </div>
    </div>
  );
}

function ago(at: number): string {
  const text = formatAgo(at);
  return text === "just now" ? text : `${text} ago`;
}

function waitingNote(count: number): string | undefined {
  return count > 0 ? `${count} waiting on you` : undefined;
}

function Section({ label, note, children }: { label: string; note?: string; children: React.ReactNode }) {
  return (
    <section>
      <div className="mb-1.5 flex items-baseline gap-2">
        <h3 className={SECTION_LABEL_CLASS}>{label}</h3>
        {note && <span className="text-[10px] text-[var(--ok-yellow)]">{note}</span>}
      </div>
      {children}
    </section>
  );
}

function CopyPath({ path, missing }: { path: string; missing?: boolean }) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(timer);
  }, [copied]);
  return (
    <button
      className="mt-2 block max-w-full truncate text-left text-[10px] text-[var(--ok-text-muted)] hover:text-[var(--ok-text-secondary)]"
      title="Copy the working directory"
      onClick={() => {
        navigator.clipboard?.writeText(path).then(
          () => setCopied(true),
          () => {},
        );
      }}
    >
      {copied ? "copied" : path}
      {missing && !copied ? " · removed" : ""}
    </button>
  );
}

/** One-click replies the agent offered, and a box for anything else. */
function InstructionComposer({
  projectId,
  suggestions,
  placeholder,
}: {
  projectId: string;
  suggestions: { label: string; instruction: string }[];
  placeholder: string;
}) {
  const run = useAction();
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
  // A soft keyboard's Enter is the only way to type a newline, so it must not send.
  const enterSends = !useCoarsePointer();
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => {
    if (!sent) return;
    const timer = setTimeout(() => setSent(false), 2500);
    return () => clearTimeout(timer);
  }, [sent]);

  const send = async (instruction: string, clear: boolean) => {
    if (!instruction.trim() || sending) return;
    setSending(true);
    const reply = await run(
      { action: "agent_send_instruction", project_id: projectId, text: instruction.trim() },
      "Sending the instruction",
    );
    if (!mounted.current) return;
    setSending(false);
    if (reply === undefined) return;
    if (clear) setText("");
    setSent(true);
  };

  return (
    <section>
      {suggestions.length > 0 && (
        <div className="mb-2 flex flex-wrap gap-1.5">
          {suggestions.map((suggestion) => (
            <button
              key={suggestion.label}
              className={SMALL_BUTTON_CLASS}
              disabled={sending}
              title={suggestion.instruction}
              onClick={() => void send(suggestion.instruction, false)}
            >
              {suggestion.label}
            </button>
          ))}
        </div>
      )}
      <div className="flex items-end gap-1.5">
        <textarea
          className={`${TEXT_INPUT_CLASS} max-h-40 min-h-[34px] resize-none`}
          rows={2}
          value={text}
          placeholder={placeholder}
          onChange={(event) => setText(event.target.value)}
          onKeyDown={(event) => {
            if (enterSends && event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
              event.preventDefault();
              void send(text, true);
            }
          }}
        />
        <button
          className={SMALL_PRIMARY_BUTTON_CLASS}
          disabled={sending || !text.trim()}
          onClick={() => void send(text, true)}
        >
          Send
        </button>
      </div>
      <div className="mt-1 h-3.5 text-[10px] text-[var(--ok-green)]">{sent ? "typed into the agent" : ""}</div>
    </section>
  );
}

function TaskCard({ task }: { task: TaskRef }) {
  return (
    <a
      href={safeHref(task.url)}
      target="_blank"
      rel="noopener noreferrer"
      className="block rounded-[var(--ok-radius)] border border-[var(--ok-border)] px-2.5 py-1.5 hover:bg-[var(--ok-hover)]"
    >
      <div className="text-[10px] text-[var(--ok-text-muted)]">
        {task.display_key}
        {task.parent_key ? ` · child of ${task.parent_key}` : ""}
      </div>
      <div className="break-words leading-5 text-[var(--ok-text)]">{task.title}</div>
    </a>
  );
}

function SessionLink({
  session,
  live,
  onOpen,
}: {
  session: ApiProject;
  live: Set<string> | null;
  onOpen: (id: string) => void;
}) {
  const closed = session.closed_at != null;
  const activity = sessionActivity(session, live);
  const color = closed ? "var(--ok-text-muted)" : ACTIVITY_COLOR[activity];
  return (
    <button
      className="flex w-full items-center gap-1.5 rounded-[3px] px-1.5 py-1 text-left hover:bg-[var(--ok-hover)] pointer-coarse:py-2"
      title={session.agent?.status}
      onClick={() => onOpen(session.id)}
    >
      <span className="h-1.5 w-1.5 flex-shrink-0 rounded-full" style={{ backgroundColor: color }} />
      {session.task_ref && (
        <span className="flex-shrink-0 text-[10px] text-[var(--ok-text-muted)]">{session.task_ref.display_key}</span>
      )}
      <span className="min-w-0 flex-1 truncate">{sessionTitle(session)}</span>
      <span className="flex-shrink-0 text-[10px]" style={{ color }}>
        {closed ? "closed" : ACTIVITY_LABEL[activity]}
      </span>
    </button>
  );
}

function WorktreeCard({ worktree, onOpen }: { worktree: ApiProject; onOpen: () => void }) {
  const git = worktree.git_status;
  const branch = checkoutBranch(worktree) ?? worktree.name;
  return (
    <button
      className="block w-full rounded-[var(--ok-radius)] border border-[var(--ok-border)] px-2.5 py-1.5 text-left hover:bg-[var(--ok-hover)]"
      title="Open this worktree"
      onClick={onOpen}
    >
      <div className="truncate text-[var(--ok-text)]">{branch}</div>
      <div className="mt-0.5 flex flex-wrap items-center gap-2 text-[10px] text-[var(--ok-text-muted)]">
        {git && (git.lines_added > 0 || git.lines_removed > 0) && (
          <span>
            <span className="text-[var(--ok-green)]">+{git.lines_added}</span>{" "}
            <span className="text-[var(--ok-red)]">-{git.lines_removed}</span>
          </span>
        )}
        {git?.unpushed != null && git.unpushed > 0 && <span>{git.unpushed} unpushed</span>}
        {git?.unpushed == null && git && !git.pr_info && <span>local only</span>}
        {git?.pr_info && (
          <span style={{ color: PR_STATE_COLOR[git.pr_info.state] }}>
            #{git.pr_info.number} {git.pr_info.state.toLowerCase()}
          </span>
        )}
        {worktree.is_creating && <span>setting up…</span>}
      </div>
    </button>
  );
}

function isOpenPr(asset: SessionAsset): boolean {
  return asset.pr != null && (asset.pr.state === "Open" || asset.pr.state === "Draft");
}

const ASSET_KIND_LABEL: Record<SessionAsset["kind"], string> = {
  pull_request: "PR",
  branch: "branch",
  document: "doc",
  task: "task",
  other: "link",
};

function AssetCard({ asset }: { asset: SessionAsset }) {
  const pr = asset.pr;
  const readiness = pr?.readiness;
  const body = (
    <>
      <div className="flex items-center gap-1.5">
        <span
          className="flex-shrink-0 text-[10px] font-bold"
          style={{ color: pr ? PR_STATE_COLOR[pr.state] : "var(--ok-text-muted)" }}
        >
          {pr ? `#${pr.number} ${pr.state.toLowerCase()}` : ASSET_KIND_LABEL[asset.kind]}
        </span>
        <span className="min-w-0 flex-1 truncate text-[var(--ok-text)]">{asset.title}</span>
      </div>
      <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[10px] text-[var(--ok-text-muted)]">
        {asset.project && <span>{asset.project}</span>}
        {asset.task && <span>{asset.task.display_key}</span>}
        {!pr && asset.kind === "branch" && <span>pushed, no pull request yet</span>}
        {readiness?.merge_state === "conflicting" && <span className="text-[var(--ok-red)]">conflicts</span>}
        {readiness?.merge_state === "behind" && <span>behind base</span>}
        {readiness?.review_decision === "approved" && <span className="text-[var(--ok-green)]">approved</span>}
        {readiness?.review_decision === "changes_requested" && (
          <span className="text-[var(--ok-red)]">changes requested</span>
        )}
        {readiness?.review_decision === "review_required" && <span>review required</span>}
        {readiness != null && readiness.unresolved_threads > 0 && (
          <span className="text-[var(--ok-yellow)]">
            {readiness.unresolved_threads}
            {readiness.threads_truncated ? "+" : ""} unresolved
          </span>
        )}
        {asset.ci && (
          <span
            style={{
              color:
                asset.ci.failed > 0
                  ? "var(--ok-red)"
                  : asset.ci.pending > 0
                    ? "var(--ok-yellow)"
                    : "var(--ok-green)",
            }}
          >
            CI {asset.ci.failed > 0 ? `${asset.ci.failed} failed` : asset.ci.pending > 0 ? `${asset.ci.pending} pending` : "passed"}
          </span>
        )}
        {asset.uncommitted && (
          <span>
            uncommitted <span className="text-[var(--ok-green)]">+{asset.uncommitted.added}</span>{" "}
            <span className="text-[var(--ok-red)]">-{asset.uncommitted.removed}</span>
          </span>
        )}
      </div>
    </>
  );
  const className = "block rounded-[var(--ok-radius)] border border-[var(--ok-border)] px-2.5 py-1.5";
  // Only web links are followed: an agent registers these, and a `javascript:` URL must not run.
  const href = safeHref(asset.url);
  return href ? (
    <a href={href} target="_blank" rel="noopener noreferrer" className={`${className} hover:bg-[var(--ok-hover)]`}>
      {body}
    </a>
  ) : (
    <div className={className}>{body}</div>
  );
}

const LOOP_PHASE_LABEL: Record<LoopPhase, string> = {
  implementing: "implementing",
  pr_open: "pull request open",
  ci_and_reviews: "CI and reviews",
  done: "done",
  merged: "merged",
  failed: "failed",
  cancelled: "cancelled",
};

function loopFinished(phase: LoopPhase): boolean {
  return phase === "done" || phase === "merged" || phase === "failed" || phase === "cancelled";
}

/** The PR loop: okena wakes the agent whenever its PR has something new, until the goal. */
function LoopStrip({
  projectId,
  loop,
  hasOpenPr,
}: {
  projectId: string;
  loop: AgentLoop | undefined;
  hasOpenPr: boolean;
}) {
  const run = useAction();
  const active = loop != null && !loopFinished(loop.phase);
  if (!active && !hasOpenPr && !loop) return null;
  const set = (goal: string | null, what: string) =>
    void run({ action: "loop_set", project_id: projectId, goal }, what);

  return (
    <div className="mt-2 rounded-[var(--ok-radius)] border border-[var(--ok-border)] bg-[var(--ok-canvas)]/40 px-2.5 py-2">
      {loop && (
        <div className="mb-1.5 text-[11px]">
          <span className="text-[var(--ok-text)]">
            Loop until {loop.goal} · {LOOP_PHASE_LABEL[loop.phase] ?? loop.phase}
          </span>
          {active && loop.waiting_on && <span className="text-[var(--ok-text-muted)]"> · waiting on {loop.waiting_on}</span>}
          {loop.max_nudges != null && loop.max_nudges > 0 && (
            <span className="text-[var(--ok-text-muted)]">
              {" "}
              · {loop.nudges ?? 0}/{loop.max_nudges} nudges
            </span>
          )}
          {loop.detail && <div className="mt-0.5 break-words text-[10px] text-[var(--ok-text-muted)]">{loop.detail}</div>}
        </div>
      )}
      <div className="flex flex-wrap gap-1.5">
        {active ? (
          <>
            <button className={SMALL_BUTTON_CLASS} onClick={() => set(null, "Stopping the loop")}>
              Stop loop
            </button>
            {loop.goal !== "merged" && (
              <button
                className={SMALL_BUTTON_CLASS}
                title="Keep going until the pull request is merged"
                onClick={() => set("merged", "Changing the loop")}
              >
                Merge it
              </button>
            )}
          </>
        ) : (
          hasOpenPr && (
            <>
              <button
                className={SMALL_BUTTON_CLASS}
                title="Wake the agent whenever its pull request has something new, until it is reviewed"
                onClick={() => set("", "Starting the loop")}
              >
                Loop until reviewed
              </button>
              <button
                className={SMALL_BUTTON_CLASS}
                title="Keep going until the pull request is merged"
                onClick={() => set("merged", "Starting the loop")}
              >
                Loop until merged
              </button>
            </>
          )
        )}
      </div>
    </div>
  );
}

const STEP_COLOR: Record<VerificationStepState, string> = {
  pending: "var(--ok-text-muted)",
  running: "var(--ok-yellow)",
  passed: "var(--ok-green)",
  failed: "var(--ok-red)",
  skipped: "var(--ok-text-muted)",
};

const STEP_MARK: Record<VerificationStepState, string> = {
  pending: "○",
  running: "◐",
  passed: "✓",
  failed: "✗",
  skipped: "–",
};

function VerificationCard({ run }: { run: VerificationRun }) {
  const [open, setOpen] = useState<number | null>(null);
  const steps = run.steps ?? [];
  const verdictColor =
    run.verdict === "passed"
      ? "var(--ok-green)"
      : run.verdict === "failed"
        ? "var(--ok-red)"
        : "var(--ok-yellow)";
  return (
    <div className="rounded-[var(--ok-radius)] border border-[var(--ok-border)] px-2.5 py-2">
      <div className="flex items-center gap-2 text-[11px]">
        <span className="font-bold" style={{ color: verdictColor }}>
          {run.verdict ?? (run.finished_at ? "finished" : "running")}
        </span>
        <span className="text-[var(--ok-text-muted)]">
          {steps.filter((step) => step.state === "passed").length}/{steps.length} steps · {ago(run.created_at)}
        </span>
      </div>
      {run.summary && (
        <div className="mt-1 whitespace-pre-wrap break-words leading-5 text-[var(--ok-text-secondary)]">{run.summary}</div>
      )}
      <ol className="mt-1.5 flex flex-col">
        {steps.map((step, index) => {
          const stepState = step.state ?? "pending";
          const expanded = open === index;
          const duration =
            step.started_at != null && step.ended_at != null ? formatDuration(step.ended_at - step.started_at) : null;
          return (
            <li key={index}>
              <button
                className="flex w-full items-start gap-1.5 rounded-[3px] px-1 py-1 text-left hover:bg-[var(--ok-hover)]"
                aria-expanded={expanded}
                onClick={() => setOpen(expanded ? null : index)}
              >
                <span className="w-3 flex-shrink-0 text-center" style={{ color: STEP_COLOR[stepState] }}>
                  {STEP_MARK[stepState]}
                </span>
                <span className="min-w-0 flex-1 break-words leading-4">{step.title}</span>
                {duration && <span className="flex-shrink-0 text-[10px] text-[var(--ok-text-muted)]">{duration}</span>}
              </button>
              {expanded && (
                <div className="mb-1 ml-5 flex flex-col gap-1 text-[11px] leading-4 text-[var(--ok-text-secondary)]">
                  {step.proves && (
                    <div>
                      <span className="text-[var(--ok-text-muted)]">proves </span>
                      {step.proves}
                    </div>
                  )}
                  {step.reason && <div className="whitespace-pre-wrap break-words">{step.reason}</div>}
                  {safeHref(step.evidence?.url) && (
                    <a
                      href={safeHref(step.evidence?.url)}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="break-all text-[var(--ok-blue)] hover:underline"
                    >
                      {step.evidence?.url}
                    </a>
                  )}
                  {step.evidence?.log_tail && (
                    <pre className="max-h-48 overflow-auto whitespace-pre-wrap break-words rounded-[3px] bg-[var(--ok-canvas)] p-1.5 text-[10px] text-[var(--ok-text-secondary)]">
                      {step.evidence.log_tail}
                    </pre>
                  )}
                </div>
              )}
            </li>
          );
        })}
      </ol>
    </div>
  );
}

interface DeleteReply {
  failed?: { project: string; error: string }[];
  /** Worktrees whose uncommitted changes went with them. */
  discarded?: string[];
}

/** Close a live session, or delete it for good behind a confirmation. */
function SessionActions({ project, closed }: { project: ApiProject; closed: boolean }) {
  const { state, dispatch } = useApp();
  const run = useAction();
  // Kept in the store so the delete shortcut can ask the same question.
  const confirming = state.deleteSessionPrompt === project.id;
  const setConfirming = (ask: boolean) =>
    dispatch({ type: "set_delete_session_prompt", projectId: ask ? project.id : null });
  const confirmRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!confirming) return;
    // Asked by a shortcut, the question may be below the fold and the keyboard
    // elsewhere: bring it into view and put Enter on the answer.
    confirmRef.current?.scrollIntoView({ block: "nearest" });
    confirmRef.current?.querySelector<HTMLButtonElement>("button")?.focus();
  }, [confirming]);
  const [removeWorktrees, setRemoveWorktrees] = useState(true);
  const [deleteBranches, setDeleteBranches] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const remove = async () => {
    setDeleting(true);
    const reply = (await run(
      {
        action: "task_delete_workspace",
        project_id: project.id,
        force: true,
        remove_worktrees: removeWorktrees,
        delete_branches: removeWorktrees && deleteBranches,
      },
      "Deleting the session",
    )) as DeleteReply | undefined;
    setDeleting(false);
    if (reply === undefined) return;
    setConfirming(false);
    if (reply.discarded?.length) {
      dispatch({
        type: "push_toast",
        toast: {
          id: `delete-discarded-${project.id}`,
          level: "warning",
          message: "Uncommitted changes were discarded",
          detail: reply.discarded.join(", "),
          ttl_ms: 10000,
        },
      });
    }
    for (const failure of reply.failed ?? []) {
      dispatch({
        type: "push_toast",
        toast: {
          id: `delete-failed-${project.id}-${failure.project}`,
          level: "error",
          message: `Could not remove ${failure.project}`,
          detail: failure.error,
          ttl_ms: 10000,
        },
      });
    }
  };

  return (
    <section className="border-t border-[var(--ok-border)] pt-3">
      {confirming ? (
        <div
          ref={confirmRef}
          className="rounded-[var(--ok-radius)] border border-[var(--ok-red)]/60 px-2.5 py-2"
          onKeyDown={(event) => {
            if (event.key === "Escape" && !deleting) setConfirming(false);
          }}
        >
          <div className="leading-5">
            Delete this session? Its record, reported status and history go. This cannot be undone.
          </div>
          <label className="mt-2 flex items-center gap-2 text-[11px] text-[var(--ok-text-secondary)]">
            <input
              type="checkbox"
              checked={removeWorktrees}
              onChange={(event) => setRemoveWorktrees(event.target.checked)}
            />
            Remove its worktrees, with any uncommitted changes in them
          </label>
          <label
            className={`mt-1 flex items-center gap-2 text-[11px] text-[var(--ok-text-secondary)] ${
              removeWorktrees ? "" : "opacity-50"
            }`}
          >
            <input
              type="checkbox"
              checked={removeWorktrees && deleteBranches}
              disabled={!removeWorktrees}
              onChange={(event) => setDeleteBranches(event.target.checked)}
            />
            Delete their local branches
          </label>
          <div className="mt-2.5 flex gap-1.5">
            <button className={SMALL_DANGER_BUTTON_CLASS} disabled={deleting} onClick={() => void remove()}>
              {deleting ? "Deleting…" : "Delete session"}
            </button>
            <button className={SMALL_BUTTON_CLASS} disabled={deleting} onClick={() => setConfirming(false)}>
              Cancel
            </button>
          </div>
        </div>
      ) : (
        <div className="flex flex-wrap gap-1.5">
          {!closed && (
            <button
              className={SMALL_BUTTON_CLASS}
              title={`Stop its agent and move it to the closed agents. Its worktrees and branches stay. (${shortcutLabel("close")})`}
              onClick={() => void run({ action: "agent_close", project_id: project.id }, "Closing the session")}
            >
              Close session
            </button>
          )}
          <button
            className={SMALL_DANGER_BUTTON_CLASS}
            title={`Delete the session for good, after a confirmation (${shortcutLabel("delete")})`}
            onClick={() => setConfirming(true)}
          >
            Delete session…
          </button>
        </div>
      )}
    </section>
  );
}
