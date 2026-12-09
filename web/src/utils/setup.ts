/**
 * The Setup page's model: what the checklist says, what each row sends, and
 * when the page opens by itself. Pure, so it is tested without a browser; the
 * components in `components/setup/` only hold form fields and call these.
 *
 * The rows come from the daemon (`machine_setup_status`,
 * `docs/reference/devbox.md` § Setup checklist). Nothing here decides a row's
 * state.
 */
import type {
  ActionRequest,
  ApiAutomationsIntegrations,
  ApiProject,
  ApiTaskConnection,
  JsonValue,
  SetupRow,
  SetupStatus,
  StateResponse,
} from "../api/types";
import { isAgentSession } from "./agents";
import { collectTerminalIds } from "./layout";
import { activeSpaceId, inSpace } from "./sidebar";

/** Posts an action and resolves to its reply; rejects with the daemon's error. */
export type Post = (action: ActionRequest) => Promise<unknown>;

// ── The checklist ──────────────────────────────────────────────────────────

/** Whether a row keeps the setup from being finished (`SetupState::blocks`). */
export function blocks(row: SetupRow): boolean {
  return row.state === "todo" || row.state === "error";
}

/** How many rows are `todo` or `error`: the sidebar's count. */
export function blockingCount(status: SetupStatus | null): number {
  return status ? status.rows.filter(blocks).length : 0;
}

export async function fetchSetupStatus(post: Post): Promise<SetupStatus> {
  const reply = (await post({ action: "machine_setup_status" })) as Partial<SetupStatus> | null;
  return { rows: Array.isArray(reply?.rows) ? reply.rows : [] };
}

// ── Opening by itself, and its dismissal ───────────────────────────────────

/**
 * localStorage belongs to the page's origin, and the web client is served by
 * the daemon it shows, so this key is already one per daemon: the same way the
 * token (`auth/token.ts`) is kept.
 */
export const SETUP_DISMISSED_KEY = "okena_setup_dismissed";

type Storage = Pick<globalThis.Storage, "getItem" | "setItem" | "removeItem">;

export function setupDismissed(storage: Storage): boolean {
  try {
    return storage.getItem(SETUP_DISMISSED_KEY) === "1";
  } catch {
    return false;
  }
}

export function setSetupDismissed(storage: Storage, dismissed: boolean): void {
  try {
    if (dismissed) storage.setItem(SETUP_DISMISSED_KEY, "1");
    else storage.removeItem(SETUP_DISMISSED_KEY);
  } catch {
    // Private mode: the choice lasts for this page only.
  }
}

/** The page opens by itself while something is left and the person has not said to stop. */
export function shouldAutoOpen(status: SetupStatus | null, dismissed: boolean): boolean {
  return !dismissed && blockingCount(status) > 0;
}

// ── Refreshing ─────────────────────────────────────────────────────────────

/** The status action shells out to `gh`, so it is never polled faster than this. */
export const MIN_POLL_INTERVAL_MS = 15_000;
/** How often the open page refreshes by itself. */
export const POLL_INTERVAL_MS = 30_000;

/**
 * Whether a refresh nobody asked for (the timer, the tab coming back) may run:
 * never while the page is hidden, and not within 15 s of the last one. A
 * refresh after an action or from the Refresh button does not ask.
 */
export function mayPoll(nowMs: number, lastFetchMs: number | null, hidden: boolean): boolean {
  if (hidden) return false;
  return lastFetchMs === null || nowMs - lastFetchMs >= MIN_POLL_INTERVAL_MS;
}

// ── Terminals: GitHub, the agent CLI, git identity ─────────────────────────

/**
 * `gh`'s login with nothing left to ask: github.com, https, through the
 * browser, prompts off. `gh` asks its questions in menus, and in this
 * client's terminal each menu ends at once with "unexpected escape sequence
 * from terminal". Like this it prints a one-time code and the address to
 * enter it at, which the person opens in their own browser.
 */
export const GITHUB_LOGIN_COMMAND =
  "GH_PROMPT_DISABLED=1 gh auth login --hostname github.com --git-protocol https --web && gh auth setup-git";
export const DEFAULT_AGENT_COMMAND = "claude";

/** The agent CLI to log in to: the program of `harness.agent_command`, `claude` when unset. */
export function agentLoginCommand(agentCommand: string | null | undefined): string {
  return agentCommand?.trim().split(/\s+/)[0] || DEFAULT_AGENT_COMMAND;
}

/** One argument for a POSIX shell, whatever it contains. */
export function shellQuote(value: string): string {
  return `'${value.replace(/'/g, `'\\''`)}'`;
}

/** `git config --global` for whichever of the two was filled in; null when neither was. */
export function gitIdentityCommand(name: string, email: string): string | null {
  const parts: string[] = [];
  if (name.trim()) parts.push(`git config --global user.name ${shellQuote(name.trim())}`);
  if (email.trim()) parts.push(`git config --global user.email ${shellQuote(email.trim())}`);
  return parts.length > 0 ? parts.join(" && ") : null;
}

/**
 * The project a setup command's terminal opens in. The commands are global
 * (`gh`, `git config --global`, the agent's login), so any directory does; the
 * one with the shortest path is picked, which is the home directory a new
 * profile starts with while it is still there. Worktrees, agent sessions and
 * closed projects are left alone. Null when the daemon has no such project.
 */
export function terminalProject(workspace: StateResponse | null): ApiProject | null {
  if (!workspace) return null;
  const space = activeSpaceId(workspace);
  const usable = workspace.projects.filter(
    (p) => !p.worktree_info && !isAgentSession(p) && p.closed_at == null && !p.cwd_missing && !p.is_creating,
  );
  const here = usable.filter((p) => inSpace(space, p.space_id));
  const candidates = here.length > 0 ? here : usable;
  return candidates.reduce<ApiProject | null>(
    (best, p) => (best === null || p.path.length < best.path.length ? p : best),
    null,
  );
}

/** Projects automations can be pointed at: repositories, not worktrees or sessions. */
export function repositoryProjects(workspace: StateResponse | null): ApiProject[] {
  return (workspace?.projects ?? [])
    .filter((p) => !p.worktree_info && !isAgentSession(p) && !p.is_creating)
    .sort((a, b) => a.name.localeCompare(b.name));
}

export interface SetupTerminal {
  projectId: string;
  terminalId: string;
}

/**
 * Open a terminal in `projectId`. Its command is run separately
 * (`runInSetupTerminal`), once the page shows the terminal: a program that
 * asks the terminal a question on start (`gh` asks for its colours) gets the
 * answer when it expects it only from a terminal that is already attached.
 */
export async function openSetupTerminal(post: Post, projectId: string): Promise<SetupTerminal> {
  const reply = (await post({ action: "create_terminal", project_id: projectId })) as
    | { terminal_ids?: string[] }
    | null;
  const ids = reply?.terminal_ids ?? [];
  const terminalId = ids[ids.length - 1];
  if (!terminalId) throw new Error("the daemon did not say which terminal it opened");
  return { projectId, terminalId };
}

export async function runInSetupTerminal(post: Post, terminalId: string, command: string): Promise<void> {
  await post({ action: "run_command", terminal_id: terminalId, command });
}

/** Whether `terminalId` is in the project's layout in this state. */
export function terminalInLayout(workspace: StateResponse | null, terminal: SetupTerminal): boolean {
  const project = workspace?.projects.find((p) => p.id === terminal.projectId);
  return project ? collectTerminalIds(project.layout).includes(terminal.terminalId) : false;
}

// ── Projects ───────────────────────────────────────────────────────────────

/** Where a clone goes when the person names no directory. */
export const DEFAULT_CLONE_PARENT = "~/repos";

/** The directory `git clone` would make for `url`: its last segment without `.git`. */
export function repoDirectory(url: string): string {
  const trimmed = url.trim().replace(/[/\\]+$/, "").replace(/\.git$/i, "");
  return trimmed.split(/[/\\:]/).pop() ?? "";
}

/**
 * `clone_project` for a URL and an optional directory to clone into (the
 * parent; the checkout is named after the repository). Null without a URL
 * that names a repository.
 */
export function cloneRequest(url: string, into: string): ActionRequest | null {
  const directory = repoDirectory(url);
  if (!url.trim() || !directory) return null;
  return {
    action: "clone_project",
    url: url.trim(),
    parent_dir: into.trim() || DEFAULT_CLONE_PARENT,
    directory,
    name: directory,
  };
}

/** A clone the daemon has started: `clone_project` answers before the clone has run. */
export interface StartedClone {
  projectId: string;
  path: string;
  /** False when the daemon said the checkout is already there. */
  pending: boolean;
}

export function startedClone(reply: unknown): StartedClone | null {
  const { project_id, path, pending } = object(reply);
  if (typeof project_id !== "string") return null;
  return { projectId: project_id, path: text(path), pending: pending === true };
}

/** How long a started clone may be missing from the state before it counts as failed. */
export const CLONE_APPEAR_MS = 5000;

export type CloneState =
  | { state: "cloning"; progress: string }
  | { state: "done" }
  /** The daemon took the project away again; why is in the toast it sent. */
  | { state: "failed" };

/**
 * Where a started clone stands, read from the state: its project is there and
 * being created, there and finished, or gone, which is how the daemon rolls a
 * failed clone back. `seen` is whether the project was in an earlier state; a
 * clone that fails at once may never be in one, hence the time limit.
 */
export function cloneState(
  projects: readonly ApiProject[],
  clone: StartedClone,
  seen: boolean,
  elapsedMs: number,
): CloneState {
  const project = projects.find((p) => p.id === clone.projectId);
  if (project) {
    return project.is_creating
      ? { state: "cloning", progress: project.creating_progress ?? "" }
      : { state: "done" };
  }
  if (!clone.pending) return { state: "done" };
  return seen || elapsedMs >= CLONE_APPEAR_MS ? { state: "failed" } : { state: "cloning", progress: "" };
}

/** `add_project` for a path on the box, named after its last segment. Null for an empty path. */
export function addProjectRequest(path: string): ActionRequest | null {
  const trimmed = path.trim().replace(/(.)[/\\]+$/, "$1");
  if (!trimmed) return null;
  const name = trimmed.split(/[/\\]/).filter(Boolean).pop() ?? trimmed;
  return { action: "add_project", name, path: trimmed };
}

// ── Secrets ────────────────────────────────────────────────────────────────

/**
 * Take a secret out of its field: the value is returned for the one request
 * that sends it and the field is emptied at once, so it is in no React state
 * and not on screen while the request runs or after it.
 */
export function takeSecret(field: { value: string }): string {
  const secret = field.value.trim();
  field.value = "";
  return secret;
}

/** A message that is safe to show: the secret, should the other end repeat it, is masked. */
export function withoutSecret(message: string, secret: string): string {
  return secret ? message.split(secret).join("•••") : message;
}

function errorMessage(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** What a submit came to. Never carries the secret. */
export type Outcome = { ok: true; message: string } | { ok: false; message: string };

// ── Task tracker ───────────────────────────────────────────────────────────

export const TASK_PROVIDERS: { kind: string; label: string }[] = [{ kind: "linear", label: "Linear" }];

/**
 * Sign the task tracker in: the first connection of `kind`, added when there
 * is none, then the key checked and stored by the daemon against it. A
 * connection added here stays when the key is then refused: the daemon will
 * not remove one a space reads, and the first one is read by Default at once.
 */
export async function connectTasks(post: Post, kind: string, apiKey: string): Promise<Outcome> {
  if (!apiKey) return { ok: false, message: "Paste an API key first." };
  try {
    const listed = (await post({ action: "task_connections" })) as ApiTaskConnection[] | null;
    let connection = (Array.isArray(listed) ? listed : []).find((c) => c.kind === kind);
    if (!connection) {
      const label = TASK_PROVIDERS.find((p) => p.kind === kind)?.label ?? kind;
      connection = (await post({ action: "task_connection_add", kind, name: label })) as ApiTaskConnection;
    }
    const reply = (await post({
      action: "tasks_connect_api_key",
      provider: connection.id,
      api_key: apiKey,
    })) as { task_count?: number } | null;
    const count = reply?.task_count;
    return {
      ok: true,
      message:
        count == null
          ? `${connection.name} is connected.`
          : `${connection.name} is connected: ${count} task${count === 1 ? "" : "s"} assigned to you.`,
    };
  } catch (e) {
    return { ok: false, message: withoutSecret(errorMessage(e), apiKey) };
  }
}

// ── Slack ──────────────────────────────────────────────────────────────────

/** Store the bot token on the box, then ask whether Slack answers with it. */
export async function saveSlackToken(post: Post, token: string): Promise<Outcome> {
  if (!token) return { ok: false, message: "Paste the bot token first." };
  try {
    await post({ action: "automations_set_secret", name: "slack_bot_token", value: token });
  } catch (e) {
    return { ok: false, message: withoutSecret(errorMessage(e), token) };
  }
  try {
    const checks = (await post({ action: "automations_integrations" })) as ApiAutomationsIntegrations | null;
    const slack = checks?.slack;
    if (slack && !slack.ok) {
      return { ok: false, message: withoutSecret(`The token is saved, but Slack says: ${slack.detail}`, token) };
    }
    return { ok: true, message: withoutSecret(`The token is saved. ${slack?.detail ?? ""}`.trim(), token) };
  } catch {
    return { ok: true, message: "The token is saved." };
  }
}

/**
 * Store the 1Password service-account token secret files are fetched with.
 * Write-only: the daemon answers which secrets are set, never a value.
 */
export async function saveOnePasswordToken(post: Post, token: string): Promise<Outcome> {
  if (!token) return { ok: false, message: "Paste the service-account token first." };
  try {
    await post({ action: "automations_set_secret", name: "onepassword_token", value: token });
    return { ok: true, message: "The token is saved." };
  } catch (e) {
    return { ok: false, message: withoutSecret(errorMessage(e), token) };
  }
}

/** Where Slack posts go: a channel id, else a DM to a member id or an email. */
export function slackTargetPatch(dmUser: string, channel: string): JsonValue {
  return { automations: { slack: { dm_user: dmUser.trim(), channel: channel.trim() } } };
}

// ── Automations ────────────────────────────────────────────────────────────

/**
 * What the page reads from `get_settings`: these fields and no others. The
 * reply holds every setting of the machine, `remote_connections` among them,
 * and none of that is kept.
 */
export interface SetupSettings {
  agentCommand: string;
  automationsEnabled: boolean;
  intakeEnabled: boolean;
  /** The project the intake's `*` (any team) maps to. */
  intakeProject: string;
  /** An intake set up already keeps its triggers. */
  intakeHasTriggers: boolean;
  loopsEnabled: boolean;
  mainPullEnabled: boolean;
  slackDmUser: string;
  slackChannel: string;
}

function object(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function text(value: unknown): string {
  return typeof value === "string" ? value : "";
}

export function readSetupSettings(reply: unknown): SetupSettings {
  const settings = object(reply);
  const automations = object(settings.automations);
  const intake = object(automations.intake);
  const slack = object(automations.slack);
  return {
    agentCommand: text(object(settings.harness).agent_command),
    automationsEnabled: automations.enabled === true,
    intakeEnabled: intake.enabled === true,
    intakeProject: text(object(intake.projects)["*"]),
    intakeHasTriggers: Array.isArray(intake.triggers) && intake.triggers.length > 0,
    loopsEnabled: object(automations.loops).enabled === true,
    mainPullEnabled: object(automations.main_pull).enabled === true,
    slackDmUser: text(slack.dm_user),
    slackChannel: text(slack.channel),
  };
}

export async function fetchSetupSettings(post: Post): Promise<SetupSettings> {
  return readSetupSettings(await post({ action: "get_settings" }));
}

export type AutomationToggle = "automations" | "intake" | "loops" | "main_pull";

export const AUTOMATION_TOGGLES: { id: AutomationToggle; label: string; explains: string }[] = [
  {
    id: "automations",
    label: "Automations",
    explains: "The switch for everything below, and for scheduled jobs.",
  },
  {
    id: "intake",
    label: "Linear intake",
    explains: "A ticket assigned to you with the label okena:build starts an agent on it in the project picked here.",
  },
  {
    id: "loops",
    label: "PR loops",
    explains: "An agent whose session is looped is told about failing checks and review comments until its PR is reviewed or merged.",
  },
  {
    id: "main_pull",
    label: "Keep main up to date",
    explains: "Every 30 minutes each project's default branch is fetched and fast-forwarded. Nothing is merged or rebased.",
  },
];

export function toggleValue(settings: SetupSettings, toggle: AutomationToggle): boolean {
  switch (toggle) {
    case "automations":
      return settings.automationsEnabled;
    case "intake":
      return settings.intakeEnabled;
    case "loops":
      return settings.loopsEnabled;
    case "main_pull":
      return settings.mainPullEnabled;
  }
}

/**
 * The `set_settings` patch of one toggle. The daemon deep-merges it, so an
 * intake's other fields (teams, label prefix, other team mappings) stay as
 * they are; its triggers are written only when it has none. Null when the
 * intake is switched on with no project to map tickets to.
 */
export function automationPatch(
  toggle: AutomationToggle,
  on: boolean,
  settings: SetupSettings,
  intakeProject: string,
): JsonValue | null {
  switch (toggle) {
    case "automations":
      return { automations: { enabled: on } };
    case "loops":
      return { automations: { loops: { enabled: on } } };
    case "main_pull":
      return { automations: { main_pull: { enabled: on } } };
    case "intake": {
      if (!on) return { automations: { intake: { enabled: false } } };
      if (!intakeProject) return null;
      const intake: { [key: string]: JsonValue } = {
        enabled: true,
        projects: { "*": intakeProject },
        require_assigned_to_me: true,
      };
      if (!settings.intakeHasTriggers) intake.triggers = [{ name: "build" }];
      return { automations: { intake } };
    }
  }
}
