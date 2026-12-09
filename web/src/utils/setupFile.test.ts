import { describe, expect, test } from "bun:test";
import type { ActionRequest, SetupPlan, SetupStepState } from "../api/types";
import {
  CLOSED_FILE_PANEL,
  EXPORT_HEADER,
  IMPORT_UNSUPPORTED_MESSAGE,
  NO_IMPORT,
  canApply,
  canImport,
  exportSetupFile,
  filePanelReducer,
  importReducer,
  importUnsupported,
  parseSetupText,
  planSummary,
  previewIsStale,
  readPlan,
  remainingSteps,
  sendImport,
  sendSetupFile,
  stepsToSwitchOff,
  toSetupYaml,
  type FilePanelAction,
  type FilePanelState,
  type ImportState,
} from "./setupFile";

const YAML = `# the acme team's machines
version: 1
repos_dir: ~/code
repositories:
  - url: git@example.com:acme/widgets.git
    worktree_setup:
      copy: [".env"]
  - url: https://example.com/acme/handbook.git
    name: Handbook
agent:
  command: claude
automations:
  enabled: true
  intake:
    projects: { ACME: widgets }
  loops:
    merge:
      reviewers: ["{github_login}"]
  jobs:
    - name: Morning brief
      trigger: { kind: schedule, cron: "30 8 * * mon-fri" }
`;

const FILE = {
  version: 1,
  repos_dir: "~/code",
  repositories: [
    { url: "git@example.com:acme/widgets.git", worktree_setup: { copy: [".env"] } },
    { url: "https://example.com/acme/handbook.git", name: "Handbook" },
  ],
  agent: { command: "claude" },
  automations: {
    enabled: true,
    intake: { projects: { ACME: "widgets" } },
    loops: { merge: { reviewers: ["{github_login}"] } },
    jobs: [{ name: "Morning brief", trigger: { kind: "schedule", cron: "30 8 * * mon-fri" } }],
  },
};

const step = (id: string, state: SetupStepState, detail = "") => ({ id, kind: "k", title: `title of ${id}`, detail, state });
const plan = (...states: SetupStepState[]): SetupPlan => ({ steps: states.map((s, i) => step(`s${i}`, s)) });

/** A daemon that records what it is sent and answers with `reply`. */
function recorder(reply: unknown = { steps: [] }) {
  const sent: ActionRequest[] = [];
  const post = async (action: ActionRequest) => {
    sent.push(action);
    return reply;
  };
  return { sent, post };
}

describe("reading a pasted file", () => {
  test("YAML becomes the JSON the daemon is sent", () => {
    expect(parseSetupText(YAML)).toEqual({ ok: true, file: FILE });
  });

  test("JSON reads the same, tabs and all", () => {
    expect(parseSetupText(JSON.stringify(FILE))).toEqual({ ok: true, file: FILE });
    expect(parseSetupText(JSON.stringify(FILE, null, "\t"))).toEqual({ ok: true, file: FILE });
  });

  test("nothing, a list and broken text are refused here", () => {
    expect(parseSetupText("  \n").ok).toBe(false);
    const list = parseSetupText("- one\n- two\n");
    expect(list).toEqual({ ok: false, message: "not a setup file: a setup file is a mapping with a `version`" });
    const broken = parseSetupText("version: 1\nrepositories: [\n");
    expect(broken.ok).toBe(false);
    expect(!broken.ok && broken.message).toStartWith("not a setup file: ");
  });

  test("what only the daemon can judge is sent, not refused", () => {
    expect(parseSetupText("version: 7\nhooks: {}\n")).toEqual({ ok: true, file: { version: 7, hooks: {} } });
  });

  test("an export is YAML that reads back as the same file", () => {
    const yaml = toSetupYaml(FILE);
    expect(yaml).toStartWith(EXPORT_HEADER);
    expect(yaml).toContain("holds no keys or tokens");
    expect(parseSetupText(yaml)).toEqual({ ok: true, file: FILE });
  });
});

describe("what each control sends", () => {
  test("preview is a dry run of the file, apply is not", async () => {
    const { sent, post } = recorder();
    await sendSetupFile(post, YAML, true);
    await sendSetupFile(post, YAML, false);
    expect(sent).toEqual([
      { action: "machine_setup_apply", file: FILE, dry_run: true },
      { action: "machine_setup_apply", file: FILE, dry_run: false },
    ]);
  });

  test("text that is not a file is never sent", async () => {
    const { sent, post } = recorder();
    expect((await sendSetupFile(post, "- a list", false)).ok).toBe(false);
    expect(sent).toEqual([]);
  });

  test("the daemon's refusal is shown as returned", async () => {
    const refusal = "`hooks` is not accepted: a setup file is data, and applying one runs no command";
    const result = await sendSetupFile(
      async () => {
        throw new Error(refusal);
      },
      "version: 1\nhooks: {}\n",
      true,
    );
    expect(result).toEqual({ ok: false, message: refusal });
  });

  test("export asks for the machine's file and hands it back as YAML", async () => {
    const { sent, post } = recorder(FILE);
    const result = await exportSetupFile(post);
    expect(sent).toEqual([{ action: "machine_setup_export" }]);
    expect(result).toEqual({ ok: true, yaml: toSetupYaml(FILE) });
  });

  test("import: a dry run, the import, then switching the source off", async () => {
    const { sent, post } = recorder();
    await sendImport(post, true, false);
    await sendImport(post, false, false);
    await sendImport(post, false, true);
    expect(sent).toEqual([
      { action: "machine_import", source: "cmd-twr", dry_run: true, disable_source: false },
      { action: "machine_import", source: "cmd-twr", dry_run: false, disable_source: false },
      { action: "machine_import", source: "cmd-twr", dry_run: false, disable_source: true },
    ]);
  });
});

describe("the plan", () => {
  test("is read from the reply, whatever else is in it", () => {
    expect(readPlan(null)).toEqual({ steps: [] });
    expect(readPlan({ ok: true })).toEqual({ steps: [] });
    expect(
      readPlan({
        steps: [
          { id: "repositories.widgets", kind: "repository", title: "Clone widgets", state: "todo" },
          { id: "x", kind: "from-the-future", title: "Something new", detail: "why", state: "blocked" },
          { id: "y", title: "A state this client does not know", state: "pending" },
          "not a step",
        ],
      }),
    ).toEqual({
      steps: [
        { id: "repositories.widgets", kind: "repository", title: "Clone widgets", detail: "", state: "todo" },
        { id: "x", kind: "from-the-future", title: "Something new", detail: "why", state: "blocked" },
      ],
    });
  });

  test("is summed up by state", () => {
    expect(planSummary(plan("todo", "done", "todo", "blocked", "failed", "skipped"))).toBe(
      "2 to do · 1 done · 1 blocked · 1 failed · 1 skipped",
    );
    expect(planSummary(plan())).toBe("nothing to do");
  });

  test("what is left is every step still to do, whatever its kind", () => {
    expect(remainingSteps(plan("done", "todo", "failed", "todo")).map((s) => s.id)).toEqual(["s1", "s3"]);
    expect(remainingSteps(null)).toEqual([]);
  });
});

describe("the setup file panel", () => {
  const reduce = (state: FilePanelState, ...actions: FilePanelAction[]) => actions.reduce(filePanelReducer, state);
  const opened = reduce(CLOSED_FILE_PANEL, { type: "open" });
  /** The text previewed: the state after Preview answered. */
  const previewed = (text: string) => {
    const started = reduce(opened, { type: "edit", text }, { type: "start", what: "preview" });
    return reduce(started, { type: "planned", run: started.run, dryRun: true, text, plan: plan("todo") });
  };

  test("apply is off until this text was previewed", () => {
    const typed = reduce(opened, { type: "edit", text: YAML });
    expect(canApply(typed)).toBe(false);
    expect(canApply(reduce(typed, { type: "start", what: "preview" }))).toBe(false);
    expect(canApply(previewed(YAML))).toBe(true);
  });

  test("any edit after the preview turns apply off again, and typing it back turns it on", () => {
    const edited = reduce(previewed(YAML), { type: "edit", text: `${YAML}# more\n` });
    expect(canApply(edited)).toBe(false);
    expect(previewIsStale(edited)).toBe(true);
    const back = reduce(edited, { type: "edit", text: YAML });
    expect(canApply(back)).toBe(true);
    expect(previewIsStale(back)).toBe(false);
  });

  test("a preview that failed does not allow apply", () => {
    const started = reduce(opened, { type: "edit", text: YAML }, { type: "start", what: "preview" });
    const failed = reduce(started, { type: "failed", run: started.run, message: "version 7 is not supported" });
    expect(failed.error).toBe("version 7 is not supported");
    expect(canApply(failed)).toBe(false);
  });

  test("after applying, the plan is what happened and apply needs a new preview", () => {
    const applying = reduce(previewed(YAML), { type: "start", what: "apply" });
    expect(applying.busy).toBe("apply");
    expect(canApply(applying)).toBe(false);
    // The text cannot change under a running apply.
    expect(reduce(applying, { type: "edit", text: "other" }).text).toBe(YAML);
    const applied = reduce(applying, {
      type: "planned",
      run: applying.run,
      dryRun: false,
      text: YAML,
      plan: plan("done", "failed"),
    });
    expect(applied.planKind).toBe("applied");
    expect(applied.busy).toBeNull();
    expect(canApply(applied)).toBe(false);
  });

  test("closing keeps nothing: not the pasted file, the plan or the export", () => {
    const started = reduce(previewed(YAML), { type: "start", what: "export" });
    const full = reduce(started, { type: "exported", run: started.run, yaml: toSetupYaml(FILE) });
    expect(full.exported).toContain("version: 1");
    const closed = reduce(full, { type: "close" });
    expect(closed).toEqual({ ...CLOSED_FILE_PANEL, run: closed.run });
    const again = reduce(closed, { type: "open" });
    expect(again.text).toBe("");
    expect(again.plan).toBeNull();
    expect(again.exported).toBeNull();
    expect(JSON.stringify(again)).not.toContain("acme");
  });

  test("an answer that arrives after the panel closed is dropped", () => {
    const started = reduce(opened, { type: "edit", text: YAML }, { type: "start", what: "preview" });
    const reopened = reduce(started, { type: "close" }, { type: "open" });
    const late = reduce(reopened, { type: "planned", run: started.run, dryRun: true, text: YAML, plan: plan("todo") });
    expect(late).toEqual(reopened);
    expect(reduce(reopened, { type: "exported", run: started.run, yaml: "version: 1" })).toEqual(reopened);
  });
});

describe("import from cmd-twr", () => {
  const after = (what: "preview" | "import" | "disable", result: SetupPlan, from: ImportState = NO_IMPORT) =>
    importReducer(importReducer(from, { type: "start", what }), { type: "result", what, result: { ok: true, plan: result } });

  test("a daemon without the importer is told apart from an import that failed", async () => {
    // What the server answers for an action it cannot read: 422, serde's words, no JSON.
    const unknown = Object.assign(new Error("Action failed"), {
      status: 422,
      body: "Failed to deserialize the JSON body into the target type: unknown variant `machine_import`",
    });
    expect(importUnsupported(unknown)).toBe(true);
    expect(importUnsupported(new Error("unknown variant `machine_import`, expected one of …"))).toBe(true);
    expect(importUnsupported(Object.assign(new Error("no cmd-twr config in /data/.config/cmd-twr"), { status: 400 }))).toBe(
      false,
    );

    const result = await sendImport(
      async () => {
        throw unknown;
      },
      true,
      false,
    );
    expect(result).toEqual({ ok: false, unsupported: true, message: IMPORT_UNSUPPORTED_MESSAGE });
    const state = importReducer(importReducer(NO_IMPORT, { type: "start", what: "preview" }), {
      type: "result",
      what: "preview",
      result,
    });
    expect(state.unsupported).toBe(true);
    expect(state.error).toBe("This daemon cannot import yet. Update okena on the machine, then try again.");
    expect(canImport(state)).toBe(false);
  });

  test("an import that failed says why and can be tried again", async () => {
    const result = await sendImport(
      async () => {
        throw new Error("no cmd-twr config in /data/.config/cmd-twr");
      },
      true,
      false,
    );
    expect(result).toEqual({ ok: false, message: "no cmd-twr config in /data/.config/cmd-twr" });
  });

  test("import follows a preview", () => {
    expect(canImport(NO_IMPORT)).toBe(false);
    const previewed = after("preview", plan("todo", "todo"));
    expect(canImport(previewed)).toBe(true);
    // A preview's steps are all still to do; none of them is a reason to switch anything off.
    expect(stepsToSwitchOff(previewed)).toEqual([]);
    expect(canImport(importReducer(previewed, { type: "start", what: "import" }))).toBe(false);
  });

  test("what the import leaves to do is what switching off is offered for", () => {
    const imported = after("import", plan("done", "todo", "skipped", "todo"), after("preview", plan("todo")));
    expect(stepsToSwitchOff(imported).map((s) => s.id)).toEqual(["s1", "s3"]);
    expect(canImport(imported)).toBe(false);
    expect(stepsToSwitchOff(after("import", plan("done", "skipped")))).toEqual([]);
    const off = after("disable", plan("done", "done", "skipped", "done"), imported);
    expect(off.stage).toBe("disabled");
    expect(stepsToSwitchOff(off)).toEqual([]);
    // One that did not switch off is still listed, to try again.
    expect(stepsToSwitchOff(after("disable", plan("done", "todo"), imported)).map((s) => s.id)).toEqual(["s1"]);
  });
});
