import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { SetupPlan, SetupStep, SetupStepState } from "../../api/types";
import {
  CLOSED_FILE_PANEL,
  IMPORT_UNSUPPORTED_MESSAGE,
  NO_IMPORT,
  type FilePanelState,
  type ImportState,
} from "../../utils/setupFile";
import { CmdTwrImportView, PlanList, SetupFilePanel } from "./SetupFile";

/** The attribute, not the `disabled:` classes every button carries. */
const DISABLED = 'disabled=""';

const TEXT = "version: 1\nrepositories:\n  - url: https://example.com/acme/widgets.git\n";

const step = (id: string, state: SetupStepState, title: string, detail = ""): SetupStep => ({
  id,
  kind: "anything",
  title,
  detail,
  state,
});

/** The markup of one step's line. */
function line(html: string, id: string): string {
  const start = html.indexOf(`data-step="${id}"`);
  if (start < 0) return "";
  const next = html.indexOf("data-step=", start + 1);
  return html.slice(start, next < 0 ? undefined : next);
}

const button = (html: string, label: string) =>
  (html.match(/<button[^>]*>[^<]*<\/button>/g) ?? []).find((b) => b.includes(`>${label}<`)) ?? "";

describe("PlanList", () => {
  const plan: SetupPlan = {
    steps: [
      step("a", "todo", "Clone widgets", "into ~/code/widgets"),
      step("b", "done", "Agent command", "already claude"),
      step("c", "blocked", "Slack DM", "git has no user.email on this machine"),
      step("d", "failed", "Clone handbook", "repository not found"),
      step("e", "skipped", "Permission mode", "not an option of this agent"),
    ],
  };
  const html = renderToStaticMarkup(createElement(PlanList, { plan, heading: "What applying would do" }));

  test("every state shows its label, title and detail", () => {
    for (const [id, label, title, detail] of [
      ["a", "to do", "Clone widgets", "into ~/code/widgets"],
      ["b", "done", "Agent command", "already claude"],
      ["c", "blocked", "Slack DM", "git has no user.email on this machine"],
      ["d", "failed", "Clone handbook", "repository not found"],
      ["e", "skipped", "Permission mode", "not an option of this agent"],
    ]) {
      const shown = line(html, id);
      expect(shown).toContain(`>${label}<`);
      expect(shown).toContain(title);
      expect(shown).toContain(detail);
    }
    expect(line(html, "c")).toContain('data-step-state="blocked"');
    expect(html).toContain("1 to do · 1 done · 1 blocked · 1 failed · 1 skipped");
  });

  test("the detail of a blocked or failed step is an alert; the others are quiet", () => {
    expect(line(html, "c")).toContain('role="alert"');
    expect(line(html, "d")).toContain('role="alert"');
    for (const id of ["a", "b", "e"]) expect(line(html, id)).not.toContain('role="alert"');
  });

  test("a plan with no steps says so", () => {
    const empty = renderToStaticMarkup(createElement(PlanList, { plan: { steps: [] }, heading: "Plan" }));
    expect(empty).toContain("nothing to do");
    expect(empty).not.toContain("<ul");
  });
});

describe("SetupFilePanel", () => {
  const panel = (state: Partial<FilePanelState>) =>
    renderToStaticMarkup(
      createElement(SetupFilePanel, {
        state: { ...CLOSED_FILE_PANEL, open: true, ...state },
        dispatch: () => {},
        post: async () => null,
        onChanged: () => {},
      }),
    );
  const preview: SetupPlan = { steps: [step("a", "todo", "Clone widgets")] };

  test("closed, it renders nothing", () => {
    expect(panel({ open: false, text: TEXT })).toBe("");
  });

  test("apply is disabled until the text shown was previewed", () => {
    expect(button(panel({}), "Preview")).toContain(DISABLED);
    expect(button(panel({ text: TEXT }), "Preview")).not.toContain(DISABLED);
    expect(button(panel({ text: TEXT }), "Apply")).toContain(DISABLED);

    const previewed = panel({ text: TEXT, plan: preview, planKind: "preview", previewedText: TEXT });
    expect(button(previewed, "Apply")).not.toContain(DISABLED);
    expect(previewed).toContain("What applying would do");

    const edited = panel({ text: `${TEXT}# edited`, plan: preview, planKind: "preview", previewedText: TEXT });
    expect(button(edited, "Apply")).toContain(DISABLED);
    expect(edited).toContain("Preview again before applying");
  });

  test("while applying it says that cloning can take minutes", () => {
    const html = panel({ text: TEXT, busy: "apply", plan: preview, planKind: "preview", previewedText: TEXT });
    expect(html).toContain("Cloning repositories can take several minutes");
    expect(button(html, "Applying…")).toContain(DISABLED);
    expect(button(html, "Preview")).toContain(DISABLED);
  });

  test("after applying, the final plan shows with what failed", () => {
    const html = panel({
      text: TEXT,
      planKind: "applied",
      plan: { steps: [step("a", "done", "Clone widgets"), step("b", "failed", "Clone handbook", "repository not found")] },
    });
    expect(html).toContain("What applying did");
    expect(line(html, "b")).toContain("repository not found");
    expect(button(html, "Apply")).toContain(DISABLED);
  });

  test("the daemon's refusal is shown as it came", () => {
    const html = panel({ text: TEXT, error: "automations.slack.bot_token: a setup file holds no secrets" });
    expect(html).toContain("automations.slack.bot_token: a setup file holds no secrets");
  });

  test("the export says what it is for, and shows with copy and download", () => {
    expect(panel({})).toContain("contains no keys or tokens and is meant to be shared with teammates");
    expect(panel({})).not.toContain("Download okena-setup.yaml");
    const html = panel({ exported: "version: 1\nagent:\n  command: claude\n" });
    expect(html).toContain("command: claude");
    expect(button(html, "Copy")).not.toBe("");
    expect(button(html, "Download okena-setup.yaml")).not.toBe("");
  });
});

describe("CmdTwrImportView", () => {
  const view = (state: Partial<ImportState>) =>
    renderToStaticMarkup(
      createElement(CmdTwrImportView, {
        state: { ...NO_IMPORT, ...state },
        onPreview: () => {},
        onImport: () => {},
        onSwitchOff: () => {},
      }),
    );

  test("at first only the preview can be pressed", () => {
    const html = view({});
    expect(button(html, "Preview import")).not.toContain(DISABLED);
    expect(button(html, "Import")).toContain(DISABLED);
    expect(html).not.toContain("Switch these off in cmd-twr");
  });

  test("a preview shows the plan and enables the import, without the switch-off", () => {
    const html = view({
      stage: "preview",
      plan: { steps: [step("p", "todo", "Add project widgets"), step("o", "todo", "Intake off in cmd-twr")] },
    });
    expect(html).toContain("What importing would do");
    expect(line(html, "p")).toContain("Add project widgets");
    expect(button(html, "Import")).not.toContain(DISABLED);
    expect(html).not.toContain("Switch these off in cmd-twr");
  });

  test("after the import, what is still to do is offered to switch off, with the warning above it", () => {
    const html = view({
      stage: "imported",
      plan: {
        steps: [
          step("p", "done", "Add project widgets"),
          step("o", "todo", "Intake off in cmd-twr", "cmd-twr still picks up labelled tickets"),
        ],
      },
    });
    const warning = html.indexOf("both tools act on the same tickets and pull requests");
    const control = html.indexOf("Switch these off in cmd-twr");
    expect(warning).toBeGreaterThan(0);
    expect(control).toBeGreaterThan(warning);
    const block = html.slice(html.indexOf('data-testid="cmd-twr-switch-off"'));
    expect(block).toContain("Intake off in cmd-twr");
    expect(block).toContain("cmd-twr still picks up labelled tickets");
    expect(block).not.toContain("Add project widgets");
    expect(button(html, "Import")).toContain(DISABLED);
  });

  test("an import that left nothing to do offers no switch-off", () => {
    const html = view({ stage: "imported", plan: { steps: [step("p", "done", "Add project widgets")] } });
    expect(html).not.toContain("Switch these off in cmd-twr");
    expect(html).not.toContain("both tools act");
  });

  test("a daemon without the importer says so and offers nothing to press", () => {
    const html = view({ unsupported: true, error: IMPORT_UNSUPPORTED_MESSAGE });
    expect(html).toContain("This daemon cannot import yet");
    expect(button(html, "Preview import")).toContain(DISABLED);
    expect(button(html, "Import")).toContain(DISABLED);
  });
});
