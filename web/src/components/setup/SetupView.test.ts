import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { ApiProject, SetupRow, SetupState } from "../../api/types";
import { connectTasks, readSetupSettings, saveSlackToken } from "../../utils/setup";
import { SetupCount } from "../Sidebar";
import { OutcomeLine } from "./SetupRowActions";
import { SetupView, type SetupViewProps } from "./SetupView";

const HOME = { id: "home", name: "home", path: "/home/ada" } as ApiProject;
const WIDGETS = { id: "w", name: "widgets", path: "/home/ada/repos/widgets" } as ApiProject;

const row = (id: string, state: SetupState, detail = "", hint = ""): SetupRow => ({
  id,
  title: id,
  state,
  detail,
  hint,
});

function render(rows: SetupRow[] | null, extra: Partial<SetupViewProps> = {}): string {
  const props: SetupViewProps = {
    status: rows ? { rows } : null,
    error: null,
    refreshing: false,
    dismissed: false,
    settings: readSetupSettings({ automations: { enabled: true, loops: { enabled: true } } }),
    projects: [WIDGETS],
    allProjects: [HOME, WIDGETS],
    terminalProject: HOME,
    post: async () => null,
    onChanged: () => {},
    onRunInTerminal: () => {},
    onRefresh: () => {},
    onClose: () => {},
    onSetDismissed: () => {},
    terminalRowId: null,
    terminal: null,
    ...extra,
  };
  return renderToStaticMarkup(createElement(SetupView, props));
}

/** The markup of one row's card. */
function card(html: string, id: string): string {
  const start = html.indexOf(`data-row="${id}"`);
  if (start < 0) return "";
  const next = html.indexOf("data-row=", start + 1);
  return html.slice(start, next < 0 ? undefined : next);
}

describe("SetupView", () => {
  test("each state renders with its label, detail and hint", () => {
    const html = render([
      row("github", "done", "logged in as ada"),
      row("agent", "todo", "claude is not logged in", "run claude in a terminal"),
      row("git_identity", "error", "git is not installed", "install git"),
      row("slack", "optional", "not set up", "Settings → Automations"),
    ]);
    expect(card(html, "github")).toContain('data-state="done"');
    expect(card(html, "github")).toContain("logged in as ada");
    expect(card(html, "agent")).toContain("to do");
    expect(card(html, "agent")).toContain("run claude in a terminal");
    expect(card(html, "git_identity")).toContain('data-state="error"');
    expect(card(html, "git_identity")).toContain("install git");
    expect(card(html, "slack")).toContain("optional");
    expect(html).toContain("2 left to do");
  });

  test("before the first read it says so, and a failed read shows why", () => {
    expect(render(null)).toContain("Checking…");
    expect(render(null, { error: "HTTP 500" })).toContain("The checklist could not be read: HTTP 500");
    expect(render([row("github", "done")])).toContain("nothing left to do");
  });

  test("sign in is offered for a row that is to do, with the command it runs", () => {
    const html = render([row("github", "todo"), row("agent", "todo")], {
      settings: readSetupSettings({ harness: { agent_command: "codex --yolo" } }),
    });
    expect(card(html, "github")).toContain("Sign in");
    expect(card(html, "github")).toContain("GH_PROMPT_DISABLED=1 gh auth login --hostname github.com --git-protocol https --web &amp;&amp; gh auth setup-git");
    expect(card(html, "agent")).toContain("<code>codex</code>");
  });

  test("no sign in when it is done, or when the CLI is missing", () => {
    const html = render([row("github", "done"), row("agent", "error", "claude is not installed")]);
    expect(html).not.toContain("Sign in");
  });

  test("without a project to open a terminal in, the command is shown instead", () => {
    const html = render([row("github", "todo"), row("git_identity", "todo")], { terminalProject: null });
    expect(card(html, "github")).not.toContain("Sign in");
    expect(card(html, "github")).toContain("run this on the machine");
    expect(card(html, "github")).toContain("GH_PROMPT_DISABLED=1 gh auth login --hostname github.com --git-protocol https --web &amp;&amp; gh auth setup-git");
    expect(card(html, "git_identity")).not.toContain("Apply");
  });

  test("a done row keeps its controls behind Change; one with something to do shows them", () => {
    expect(card(render([row("projects", "done", "2 projects")]), "projects")).toContain("<details");
    const todo = card(render([row("projects", "todo", "no projects")]), "projects");
    expect(todo).not.toContain("<details");
    expect(todo).toContain("Clone");
    expect(todo).toContain("Or add a directory already on this machine");
  });

  test("the key and the token are password fields that hold no value", () => {
    const html = render([row("tasks", "optional"), row("slack", "optional"), row("secrets", "todo")]);
    const passwords = html.match(/<input[^>]*type="password"[^>]*>/g) ?? [];
    expect(passwords).toHaveLength(3);
    expect(card(html, "secrets")).toContain("1Password service-account token");
    for (const input of passwords) expect(input).not.toContain("value=");
    expect(card(html, "tasks")).toContain("Linear");
  });

  test("the automation switches show what the settings say", () => {
    const html = card(
      render([row("automations", "optional")], {
        settings: readSetupSettings({
          automations: { enabled: true, intake: { enabled: false }, loops: { enabled: true }, main_pull: {} },
        }),
      }),
      "automations",
    );
    const checked = (id: string) =>
      new RegExp(`data-toggle="${id}"[^>]*>\\s*<button[^>]*aria-checked="true"`).test(html);
    expect(checked("automations")).toBe(true);
    expect(checked("intake")).toBe(false);
    expect(checked("loops")).toBe(true);
    expect(checked("main_pull")).toBe(false);
    expect(html).toContain('<option value="widgets"');
  });

  test("the cmd-twr row offers a preview of the import, and the import only after it", () => {
    const html = card(
      render([row("cmd_twr", "todo", "3 project files in /data/.config/cmd-twr", "okena import cmd-twr --dry-run")]),
      "cmd_twr",
    );
    expect(html).toContain("okena import cmd-twr --dry-run");
    expect(html).toContain(">Preview import<");
    expect(html).toMatch(/<button[^>]*disabled=""[^>]*>Import</);
    expect(html).not.toContain("Switch these off in cmd-twr");
  });

  test("the header opens the setup file panel, which starts closed and empty", () => {
    const html = render([row("github", "done")]);
    expect(html).toMatch(/<button[^>]*aria-expanded="false"[^>]*>Setup file</);
    expect(html).not.toContain('data-testid="setup-file-panel"');
    expect(html).not.toContain("<textarea");
  });

  test("a row this client does not know shows its detail and hint", () => {
    const html = card(render([row("vpn", "todo", "not connected", "tailscale up")]), "vpn");
    expect(html).toContain("not connected");
    expect(html).toContain("tailscale up");
  });

  test("an open terminal shows under its row", () => {
    const html = render([row("github", "todo"), row("agent", "todo")], {
      terminalRowId: "agent",
      terminal: createElement("div", null, "THE-TERMINAL"),
    });
    expect(card(html, "agent")).toContain("THE-TERMINAL");
    expect(card(html, "github")).not.toContain("THE-TERMINAL");
  });

  test("the dismissal button says which way it goes", () => {
    expect(render([])).toContain("Don&#x27;t open by itself");
    expect(render([], { dismissed: true })).toContain("Open by itself again");
  });
});

describe("what a submit leaves on screen", () => {
  const KEY = "lin_api_NOTAREALKEY123";
  const TOKEN = "xoxb-000-NOTAREALTOKEN";
  const shown = (outcome: Parameters<typeof OutcomeLine>[0]["outcome"]) =>
    renderToStaticMarkup(createElement(OutcomeLine, { outcome }));

  test("never the API key, accepted or refused", async () => {
    const accepted = await connectTasks(
      async (action) => (action.action === "task_connections" ? [{ id: "linear", kind: "linear", name: "Linear" }] : {}),
      "linear",
      KEY,
    );
    const refused = await connectTasks(
      async (action) => {
        if (action.action === "tasks_connect_api_key") throw new Error(`unauthorized: ${KEY}`);
        return [{ id: "linear", kind: "linear", name: "Linear" }];
      },
      "linear",
      KEY,
    );
    expect(shown(accepted)).toContain("Linear is connected");
    expect(shown(refused)).toContain("unauthorized");
    expect(shown(accepted) + shown(refused)).not.toContain(KEY);
  });

  test("never the bot token", async () => {
    const saved = await saveSlackToken(async () => ({ slack: { ok: false, detail: `bad token ${TOKEN}` } }), TOKEN);
    const failed = await saveSlackToken(async () => {
      throw new Error(`could not write ${TOKEN}`);
    }, TOKEN);
    expect(shown(saved) + shown(failed)).not.toContain(TOKEN);
  });
});

describe("the sidebar's count", () => {
  const count = (left: number) => renderToStaticMarkup(createElement(SetupCount, { left }));

  test("shows how many rows are left, and nothing when none are", () => {
    expect(count(3)).toContain(">3<");
    expect(count(0)).toBe("");
  });
});
