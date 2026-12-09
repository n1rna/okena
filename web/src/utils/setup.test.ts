import { describe, expect, test } from "bun:test";
import type { ActionRequest, ApiProject, SetupRow, SetupState, StateResponse } from "../api/types";
import { appReducer, initialState } from "../state/store";
import {
  GITHUB_LOGIN_COMMAND,
  SETUP_DISMISSED_KEY,
  addProjectRequest,
  agentLoginCommand,
  automationPatch,
  blockingCount,
  cloneRequest,
  cloneState,
  connectTasks,
  fetchSetupSettings,
  fetchSetupStatus,
  gitIdentityCommand,
  mayPoll,
  openSetupTerminal,
  runInSetupTerminal,
  saveOnePasswordToken,
  readSetupSettings,
  repoDirectory,
  saveSlackToken,
  setSetupDismissed,
  setupDismissed,
  shouldAutoOpen,
  slackTargetPatch,
  startedClone,
  takeSecret,
  terminalInLayout,
  terminalProject,
  withoutSecret,
  type SetupSettings,
} from "./setup";

const row = (id: string, state: SetupState): SetupRow => ({ id, title: id, state, detail: "", hint: "" });
const status = (...states: SetupState[]) => ({ rows: states.map((s, i) => row(`r${i}`, s)) });

/** A daemon that records what it is sent and answers from `replies`, by action. */
function daemon(replies: Record<string, unknown | Error> = {}) {
  const sent: ActionRequest[] = [];
  const post = async (action: ActionRequest): Promise<unknown> => {
    sent.push(action);
    const reply = replies[action.action];
    if (reply instanceof Error) throw reply;
    return reply ?? null;
  };
  return { sent, post };
}

function memoryStorage() {
  const items = new Map<string, string>();
  return {
    items,
    getItem: (key: string) => items.get(key) ?? null,
    setItem: (key: string, value: string) => void items.set(key, value),
    removeItem: (key: string) => void items.delete(key),
  };
}

function project(extra: Partial<ApiProject>): ApiProject {
  return {
    id: "p",
    name: "p",
    path: "/home/ada",
    show_in_overview: true,
    terminal_names: {},
    layout: null,
    ...extra,
  } as ApiProject;
}

const workspace = (...projects: ApiProject[]) => ({ projects }) as StateResponse;

const SETTINGS: SetupSettings = {
  agentCommand: "",
  automationsEnabled: true,
  intakeEnabled: false,
  intakeProject: "",
  intakeHasTriggers: false,
  loopsEnabled: true,
  mainPullEnabled: false,
  slackDmUser: "",
  slackChannel: "",
};

describe("the checklist", () => {
  test("the count is the rows that are todo or error", () => {
    expect(blockingCount(null)).toBe(0);
    expect(blockingCount(status("done", "optional"))).toBe(0);
    expect(blockingCount(status("done", "todo", "error", "optional", "todo"))).toBe(3);
  });

  test("reading it sends machine_setup_status and survives a reply without rows", async () => {
    const d = daemon({ machine_setup_status: status("todo") });
    expect(await fetchSetupStatus(d.post)).toEqual(status("todo"));
    expect(d.sent).toEqual([{ action: "machine_setup_status" }]);
    expect(await fetchSetupStatus(daemon().post)).toEqual({ rows: [] });
  });
});

describe("opening by itself", () => {
  test("opens while a row is todo or error, unless dismissed", () => {
    expect(shouldAutoOpen(status("done", "todo"), false)).toBe(true);
    expect(shouldAutoOpen(status("error"), false)).toBe(true);
    expect(shouldAutoOpen(status("done", "optional"), false)).toBe(false);
    expect(shouldAutoOpen(status("todo"), true)).toBe(false);
    expect(shouldAutoOpen(null, false)).toBe(false);
  });

  test("the dismissal is kept in storage and can be taken back", () => {
    const storage = memoryStorage();
    expect(setupDismissed(storage)).toBe(false);
    setSetupDismissed(storage, true);
    expect(storage.items.get(SETUP_DISMISSED_KEY)).toBe("1");
    expect(setupDismissed(storage)).toBe(true);
    setSetupDismissed(storage, false);
    expect(setupDismissed(storage)).toBe(false);
  });

  test("storage that throws reads as not dismissed", () => {
    const broken = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
      removeItem: () => {},
    };
    expect(setupDismissed(broken)).toBe(false);
    expect(() => setSetupDismissed(broken, true)).not.toThrow();
  });

  test("picking a project closes the page; the app's own first pick does not", () => {
    const open = appReducer(initialState, { type: "set_setup_open", open: true });
    expect(open.setupOpen).toBe(true);
    expect(appReducer(open, { type: "select_project", projectId: "p", auto: true }).setupOpen).toBe(true);
    expect(appReducer(open, { type: "select_project", projectId: "p" }).setupOpen).toBe(false);
    expect(appReducer(open, { type: "open_session", projectId: "p" }).setupOpen).toBe(false);
  });

  test("a failed read keeps the rows last seen and says why", () => {
    const read = appReducer(initialState, { type: "set_setup_status", status: status("todo"), error: null });
    const failed = appReducer(read, { type: "set_setup_status", status: null, error: "HTTP 500" });
    expect(failed.setupStatus).toEqual(status("todo"));
    expect(failed.setupError).toBe("HTTP 500");
    expect(failed.setupReads).toBe(2);
  });
});

describe("mayPoll", () => {
  test("never in a hidden tab, and not within 15 s of the last read", () => {
    expect(mayPoll(100_000, null, false)).toBe(true);
    expect(mayPoll(100_000, null, true)).toBe(false);
    expect(mayPoll(100_000, 90_000, false)).toBe(false);
    expect(mayPoll(100_000, 85_000, false)).toBe(true);
    expect(mayPoll(100_000, 0, true)).toBe(false);
  });
});

describe("terminals", () => {
  test("the agent's login is the program of harness.agent_command, claude when unset", () => {
    expect(agentLoginCommand("")).toBe("claude");
    expect(agentLoginCommand(undefined)).toBe("claude");
    expect(agentLoginCommand("codex --full-auto")).toBe("codex");
  });

  test("git identity is quoted for the shell and sets only what was filled in", () => {
    expect(gitIdentityCommand("", " ")).toBeNull();
    expect(gitIdentityCommand("Ada O'Neil", "ada@example.com")).toBe(
      "git config --global user.name 'Ada O'\\''Neil' && git config --global user.email 'ada@example.com'",
    );
    expect(gitIdentityCommand("", "ada@example.com")).toBe("git config --global user.email 'ada@example.com'");
    expect(gitIdentityCommand("$(reboot); `x`", "")).toBe("git config --global user.name '$(reboot); `x`'");
  });

  test("a command's terminal opens in the shortest-path repository, not a worktree or a session", () => {
    expect(terminalProject(null)).toBeNull();
    expect(terminalProject(workspace())).toBeNull();
    const home = project({ id: "home", path: "/home/ada" });
    const repo = project({ id: "repo", path: "/home/ada/repos/widgets" });
    const worktree = project({ id: "wt", path: "/w", worktree_info: { parent_project_id: "repo" } });
    const closed = project({ id: "old", path: "/o", closed_at: 1 });
    expect(terminalProject(workspace(repo, worktree, closed, home))?.id).toBe("home");
    expect(terminalProject(workspace(worktree, closed))).toBeNull();
  });

  test("opening one creates a terminal in the project; its command is run in it after", async () => {
    const d = daemon({ create_terminal: { terminal_ids: ["t9"] } });
    const opened = await openSetupTerminal(d.post, "home");
    expect(opened).toEqual({ projectId: "home", terminalId: "t9" });
    expect(d.sent).toEqual([{ action: "create_terminal", project_id: "home" }]);
    await runInSetupTerminal(d.post, opened.terminalId, GITHUB_LOGIN_COMMAND);
    expect(d.sent[1]).toEqual({
      action: "run_command",
      terminal_id: "t9",
      command: "GH_PROMPT_DISABLED=1 gh auth login --hostname github.com --git-protocol https --web && gh auth setup-git",
    });
  });

  test("a reply that names no terminal is an error", async () => {
    const d = daemon({ create_terminal: {} });
    await expect(openSetupTerminal(d.post, "home")).rejects.toThrow();
  });

  test("a terminal is found in its project's layout", () => {
    const layout = {
      type: "tabs" as const,
      active_tab: 0,
      children: [{ type: "terminal" as const, terminal_id: "t9", minimized: false, detached: false }],
    };
    const ws = workspace(project({ id: "home", layout }));
    expect(terminalInLayout(ws, { projectId: "home", terminalId: "t9" })).toBe(true);
    expect(terminalInLayout(ws, { projectId: "home", terminalId: "t1" })).toBe(false);
    expect(terminalInLayout(ws, { projectId: "gone", terminalId: "t9" })).toBe(false);
  });
});

describe("projects", () => {
  test("the checkout is named after the repository", () => {
    expect(repoDirectory("https://github.com/acme/widgets.git")).toBe("widgets");
    expect(repoDirectory("git@github.com:acme/widgets.git")).toBe("widgets");
    expect(repoDirectory("https://github.com/acme/widgets/")).toBe("widgets");
    expect(repoDirectory("  ")).toBe("");
  });

  test("clone sends the URL, the parent and the directory apart", () => {
    expect(cloneRequest(" git@github.com:acme/widgets.git ", "")).toEqual({
      action: "clone_project",
      url: "git@github.com:acme/widgets.git",
      parent_dir: "~/repos",
      directory: "widgets",
      name: "widgets",
    });
    expect(cloneRequest("https://github.com/acme/widgets", " /srv/code ")).toMatchObject({
      parent_dir: "/srv/code",
      directory: "widgets",
    });
    expect(cloneRequest("", "/srv/code")).toBeNull();
  });

  test("a clone is followed in the state: creating, finished, or rolled back", () => {
    const clone = startedClone({ project_id: "c", path: "/home/ada/repos/widgets", pending: true });
    expect(clone).toEqual({ projectId: "c", path: "/home/ada/repos/widgets", pending: true });
    expect(startedClone(null)).toBeNull();
    if (!clone) return;
    const creating = project({ id: "c", is_creating: true, creating_progress: "Receiving objects: 42%" });
    expect(cloneState([creating], clone, false, 100)).toEqual({
      state: "cloning",
      progress: "Receiving objects: 42%",
    });
    expect(cloneState([project({ id: "c" })], clone, true, 9000)).toEqual({ state: "done" });
    // Gone after it was there: the daemon rolled a failed clone back.
    expect(cloneState([], clone, true, 9000)).toEqual({ state: "failed" });
    // Never there: not yet, until it has been too long.
    expect(cloneState([], clone, false, 1000)).toEqual({ state: "cloning", progress: "" });
    expect(cloneState([], clone, false, 6000)).toEqual({ state: "failed" });
    expect(cloneState([], { ...clone, pending: false }, false, 0)).toEqual({ state: "done" });
  });

  test("a project still being cloned is not offered for terminals or the intake", () => {
    const creating = project({ id: "c", path: "/a", is_creating: true });
    expect(terminalProject(workspace(creating))).toBeNull();
  });

  test("adding a path names the project after its last segment", () => {
    expect(addProjectRequest(" /srv/code/widgets/ ")).toEqual({
      action: "add_project",
      name: "widgets",
      path: "/srv/code/widgets",
    });
    expect(addProjectRequest("/")).toEqual({ action: "add_project", name: "/", path: "/" });
    expect(addProjectRequest("  ")).toBeNull();
  });
});

describe("secrets", () => {
  const KEY = "lin_api_NOTAREALKEY123";
  const TOKEN = "xoxb-000-NOTAREALTOKEN";

  test("taking a secret empties its field", () => {
    const field = { value: `  ${KEY} ` };
    expect(takeSecret(field)).toBe(KEY);
    expect(field.value).toBe("");
  });

  test("a message that repeats the secret has it masked", () => {
    expect(withoutSecret(`bad key ${KEY}: ${KEY}`, KEY)).toBe("bad key •••: •••");
    expect(withoutSecret("nothing to hide", "")).toBe("nothing to hide");
  });

  test("tasks: an existing connection is signed in with its id", async () => {
    const d = daemon({
      task_connections: [
        { id: "azure_devops", kind: "azure_devops", name: "Boards" },
        { id: "linear", kind: "linear", name: "Acme Linear" },
      ],
      tasks_connect_api_key: { status: {}, task_count: 1 },
    });
    const outcome = await connectTasks(d.post, "linear", KEY);
    expect(d.sent).toEqual([
      { action: "task_connections" },
      { action: "tasks_connect_api_key", provider: "linear", api_key: KEY },
    ]);
    expect(outcome).toEqual({ ok: true, message: "Acme Linear is connected: 1 task assigned to you." });
  });

  test("tasks: with no connection, one is added first", async () => {
    const d = daemon({
      task_connections: [],
      task_connection_add: { id: "linear", kind: "linear", name: "Linear" },
      tasks_connect_api_key: { status: {}, task_count: 4 },
    });
    const outcome = await connectTasks(d.post, "linear", KEY);
    expect(d.sent).toEqual([
      { action: "task_connections" },
      { action: "task_connection_add", kind: "linear", name: "Linear" },
      { action: "tasks_connect_api_key", provider: "linear", api_key: KEY },
    ]);
    expect(outcome.ok).toBe(true);
    expect(JSON.stringify(outcome)).not.toContain(KEY);
  });

  test("tasks: a refusal that repeats the key does not show it", async () => {
    const d = daemon({
      task_connections: [{ id: "linear", kind: "linear", name: "Linear" }],
      tasks_connect_api_key: new Error(`Linear refused ${KEY}`),
    });
    expect(await connectTasks(d.post, "linear", KEY)).toEqual({ ok: false, message: "Linear refused •••" });
    // The connection was there before: it stays.
    expect(d.sent.map((a) => a.action)).toEqual(["task_connections", "tasks_connect_api_key"]);
  });

  test("tasks: an empty key sends nothing", async () => {
    const d = daemon();
    expect((await connectTasks(d.post, "linear", "")).ok).toBe(false);
    expect(d.sent).toEqual([]);
  });

  test("slack: the token is set as a secret, then Slack is asked whether it works", async () => {
    const d = daemon({
      automations_set_secret: { secrets: { slack_bot_token: true } },
      automations_integrations: { slack: { ok: true, detail: "signed in as okena-bot" } },
    });
    const outcome = await saveSlackToken(d.post, TOKEN);
    expect(d.sent).toEqual([
      { action: "automations_set_secret", name: "slack_bot_token", value: TOKEN },
      { action: "automations_integrations" },
    ]);
    expect(outcome).toEqual({ ok: true, message: "The token is saved. signed in as okena-bot" });
  });

  test("slack: a token Slack refuses is said to be saved but not working, without the token", async () => {
    const d = daemon({
      automations_integrations: { slack: { ok: false, detail: `invalid_auth for ${TOKEN}` } },
    });
    const outcome = await saveSlackToken(d.post, TOKEN);
    expect(outcome).toEqual({ ok: false, message: "The token is saved, but Slack says: invalid_auth for •••" });
  });

  test("1Password: the token is set as the onepassword_token secret and never shown", async () => {
    const OP = "ops_NOTAREALTOKEN456";
    const d = daemon({ automations_set_secret: { secrets: { onepassword_token: true } } });
    expect(await saveOnePasswordToken(d.post, OP)).toEqual({ ok: true, message: "The token is saved." });
    expect(d.sent).toEqual([{ action: "automations_set_secret", name: "onepassword_token", value: OP }]);
    const refused = daemon({ automations_set_secret: new Error(`could not write ${OP}`) });
    expect(await saveOnePasswordToken(refused.post, OP)).toEqual({ ok: false, message: "could not write •••" });
    const empty = daemon();
    expect((await saveOnePasswordToken(empty.post, "")).ok).toBe(false);
    expect(empty.sent).toEqual([]);
  });

  test("slack: where posts go is a settings patch of the two fields", () => {
    expect(slackTargetPatch(" ada@example.com ", "")).toEqual({
      automations: { slack: { dm_user: "ada@example.com", channel: "" } },
    });
  });
});

describe("settings", () => {
  const reply = {
    remote_connections: [{ name: "box", saved_token: "NOT-FOR-THE-PAGE" }],
    harness: { agent_command: "claude" },
    automations: {
      enabled: true,
      intake: { enabled: true, projects: { NAN: "books", "*": "widgets" }, triggers: [{ name: "build" }] },
      loops: { enabled: true },
      main_pull: { enabled: false },
      slack: { dm_user: "ada@example.com", channel: "" },
    },
  };

  test("only the fields the rows show are read", async () => {
    const d = daemon({ get_settings: reply });
    const settings = await fetchSetupSettings(d.post);
    expect(d.sent).toEqual([{ action: "get_settings" }]);
    expect(settings).toEqual({
      agentCommand: "claude",
      automationsEnabled: true,
      intakeEnabled: true,
      intakeProject: "widgets",
      intakeHasTriggers: true,
      loopsEnabled: true,
      mainPullEnabled: false,
      slackDmUser: "ada@example.com",
      slackChannel: "",
    });
    expect(JSON.stringify(settings)).not.toContain("NOT-FOR-THE-PAGE");
  });

  test("settings that lack a section read as off", () => {
    expect(readSetupSettings(null)).toEqual({ ...SETTINGS, automationsEnabled: false, loopsEnabled: false });
  });
});

describe("automation toggles", () => {
  test("the switches are one patch each", () => {
    expect(automationPatch("automations", false, SETTINGS, "")).toEqual({ automations: { enabled: false } });
    expect(automationPatch("loops", true, SETTINGS, "")).toEqual({ automations: { loops: { enabled: true } } });
    expect(automationPatch("main_pull", true, SETTINGS, "")).toEqual({
      automations: { main_pull: { enabled: true } },
    });
  });

  test("a new intake maps every team to the project and gets the build trigger", () => {
    expect(automationPatch("intake", true, SETTINGS, "widgets")).toEqual({
      automations: {
        intake: {
          enabled: true,
          projects: { "*": "widgets" },
          require_assigned_to_me: true,
          triggers: [{ name: "build" }],
        },
      },
    });
  });

  test("an intake that has triggers keeps them", () => {
    const patch = automationPatch("intake", true, { ...SETTINGS, intakeHasTriggers: true }, "widgets");
    expect(patch).toEqual({
      automations: { intake: { enabled: true, projects: { "*": "widgets" }, require_assigned_to_me: true } },
    });
  });

  test("the intake is not switched on without a project, and off touches nothing else", () => {
    expect(automationPatch("intake", true, SETTINGS, "")).toBeNull();
    expect(automationPatch("intake", false, SETTINGS, "")).toEqual({ automations: { intake: { enabled: false } } });
  });
});
