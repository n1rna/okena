/**
 * The model behind "Setup file" and "Import from cmd-twr" on the Setup page:
 * reading a pasted file, the requests, the plan the daemon answers with, and
 * the state of the two panels. Pure, so it is tested without a browser.
 *
 * The daemon checks a setup file and decides every step's state
 * (`docs/reference/devbox.md` § Setup file). This only turns text into the
 * JSON it is sent as and shows what comes back.
 */
import { parse, stringify } from "yaml";
import type { ActionRequest, JsonValue, SetupPlan, SetupStep, SetupStepState } from "../api/types";
import type { Post } from "./setup";

// ── Text to a setup file and back ──────────────────────────────────────────

/** A picked file larger than this is not read (the CLI's limit). */
export const MAX_SETUP_FILE_BYTES = 1024 * 1024;

export type ParsedFile = { ok: true; file: JsonValue } | { ok: false; message: string };

/**
 * YAML or JSON as the JSON the daemon is sent. Only the shape is checked
 * here (a mapping); everything else is the daemon's to refuse, in its words.
 */
export function parseSetupText(text: string): ParsedFile {
  if (!text.trim()) return { ok: false, message: "Paste a setup file or pick one first." };
  let value: unknown;
  try {
    // JSON is read as JSON, so a tab-indented document is not YAML's to refuse.
    value = text.trimStart().startsWith("{") ? JSON.parse(text) : parse(text);
  } catch (first) {
    try {
      value = parse(text);
    } catch {
      return { ok: false, message: `not a setup file: ${first instanceof Error ? first.message : String(first)}` };
    }
  }
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    return { ok: false, message: "not a setup file: a setup file is a mapping with a `version`" };
  }
  // Through JSON: what is sent is what was checked, and nothing YAML-only is left in it.
  return { ok: true, file: JSON.parse(JSON.stringify(value)) as JsonValue };
}

/** The lines `okena setup export` puts at the top of the file. */
export const EXPORT_HEADER = `# An okena setup file: what this machine's setup has that a teammate's
# should too. Apply it with \`okena setup apply <this file>\`.
# It holds no keys or tokens: each person enters their own.
`;

export const EXPORT_FILE_NAME = "okena-setup.yaml";

/** A setup file as the YAML a team keeps. */
export function toSetupYaml(file: unknown): string {
  return EXPORT_HEADER + stringify(file, { lineWidth: 0 });
}

// ── Requests ───────────────────────────────────────────────────────────────

export function applyRequest(file: JsonValue, dryRun: boolean): ActionRequest {
  return { action: "machine_setup_apply", file, dry_run: dryRun };
}

export const EXPORT_REQUEST: ActionRequest = { action: "machine_setup_export" };

export function importRequest(dryRun: boolean, disableSource: boolean): ActionRequest {
  return { action: "machine_import", source: "cmd-twr", dry_run: dryRun, disable_source: disableSource };
}

// ── The plan ───────────────────────────────────────────────────────────────

const STEP_STATES: readonly SetupStepState[] = ["todo", "done", "blocked", "failed", "skipped"];

/** The reply of an apply or an import as a plan; a step without a known state is left out. */
export function readPlan(reply: unknown): SetupPlan {
  const steps = (reply as { steps?: unknown } | null)?.steps;
  if (!Array.isArray(steps)) return { steps: [] };
  return {
    steps: steps
      .filter((step): step is Record<string, unknown> => step !== null && typeof step === "object")
      .filter((step) => STEP_STATES.includes(step.state as SetupStepState))
      .map((step, index) => ({
        id: typeof step.id === "string" && step.id ? step.id : `step-${index}`,
        kind: typeof step.kind === "string" ? step.kind : "",
        title: typeof step.title === "string" ? step.title : "",
        detail: typeof step.detail === "string" ? step.detail : "",
        state: step.state as SetupStepState,
      })),
  };
}

export const STEP_LABEL: Record<SetupStepState, string> = {
  todo: "to do",
  done: "done",
  blocked: "blocked",
  failed: "failed",
  skipped: "skipped",
};

/** "2 to do · 1 done · 1 blocked": the states a plan has, in the order above. */
export function planSummary(plan: SetupPlan): string {
  if (plan.steps.length === 0) return "nothing to do";
  return STEP_STATES.map((state) => [state, plan.steps.filter((step) => step.state === state).length] as const)
    .filter(([, count]) => count > 0)
    .map(([state, count]) => `${count} ${STEP_LABEL[state]}`)
    .join(" · ");
}

/** Whether a step's detail is why something did not happen, and so is shown loudly. */
export function needsAttention(step: SetupStep): boolean {
  return step.state === "blocked" || step.state === "failed";
}

/**
 * The steps still `todo`. After a run that was not a dry run, those are what
 * the daemon left for another action; which ones they are is the daemon's
 * word, never a guess from a step's id or kind.
 */
export function remainingSteps(plan: SetupPlan | null): SetupStep[] {
  return plan ? plan.steps.filter((step) => step.state === "todo") : [];
}

function errorMessage(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

// ── The setup file panel ───────────────────────────────────────────────────

export type PlanResult = { ok: true; plan: SetupPlan } | { ok: false; message: string };

/** Preview (`dryRun`) or apply the text. A file the daemon refuses is its error, as returned. */
export async function sendSetupFile(post: Post, text: string, dryRun: boolean): Promise<PlanResult> {
  const parsed = parseSetupText(text);
  if (!parsed.ok) return parsed;
  try {
    return { ok: true, plan: readPlan(await post(applyRequest(parsed.file, dryRun))) };
  } catch (e) {
    return { ok: false, message: errorMessage(e) };
  }
}

export type ExportResult = { ok: true; yaml: string } | { ok: false; message: string };

export async function exportSetupFile(post: Post): Promise<ExportResult> {
  try {
    return { ok: true, yaml: toSetupYaml(await post(EXPORT_REQUEST)) };
  } catch (e) {
    return { ok: false, message: errorMessage(e) };
  }
}

/**
 * What the panel holds. All of it lives here and nowhere else, and `close`
 * returns to `CLOSED_FILE_PANEL`: a pasted file is gone once the panel is.
 */
export interface FilePanelState {
  open: boolean;
  text: string;
  busy: "preview" | "apply" | "export" | null;
  /** Counts runs and closes, so an answer to an earlier one is dropped. */
  run: number;
  plan: SetupPlan | null;
  /** Whether `plan` is what applying would do or what it did. */
  planKind: "preview" | "applied" | null;
  /** The text the preview in `plan` was made of; null once applied. */
  previewedText: string | null;
  error: string | null;
  /** This machine's setup as YAML, after Export. */
  exported: string | null;
}

export const CLOSED_FILE_PANEL: FilePanelState = {
  open: false,
  text: "",
  busy: null,
  run: 0,
  plan: null,
  planKind: null,
  previewedText: null,
  error: null,
  exported: null,
};

export type FilePanelAction =
  | { type: "open" }
  | { type: "close" }
  | { type: "edit"; text: string }
  | { type: "start"; what: "preview" | "apply" | "export" }
  | { type: "planned"; run: number; dryRun: boolean; text: string; plan: SetupPlan }
  | { type: "exported"; run: number; yaml: string }
  | { type: "failed"; run: number; message: string };

export function filePanelReducer(state: FilePanelState, action: FilePanelAction): FilePanelState {
  switch (action.type) {
    case "open":
      return state.open ? state : { ...CLOSED_FILE_PANEL, open: true, run: state.run + 1 };
    case "close":
      return { ...CLOSED_FILE_PANEL, run: state.run + 1 };
    case "edit":
      return state.busy === "apply" ? state : { ...state, text: action.text, error: null };
    case "start":
      if (state.busy) return state;
      return { ...state, busy: action.what, run: state.run + 1, error: null };
    case "planned":
      if (action.run !== state.run) return state;
      return {
        ...state,
        busy: null,
        plan: action.plan,
        planKind: action.dryRun ? "preview" : "applied",
        previewedText: action.dryRun ? action.text : null,
      };
    case "exported":
      if (action.run !== state.run) return state;
      return { ...state, busy: null, exported: action.yaml };
    case "failed":
      if (action.run !== state.run) return state;
      return { ...state, busy: null, error: action.message };
  }
}

/** Apply is for exactly the text that was previewed: any edit asks for a new preview. */
export function canApply(state: FilePanelState): boolean {
  return (
    state.busy === null &&
    state.planKind === "preview" &&
    state.previewedText !== null &&
    state.previewedText === state.text
  );
}

/** The plan on screen is a preview of text that has since been edited. */
export function previewIsStale(state: FilePanelState): boolean {
  return state.planKind === "preview" && state.previewedText !== state.text;
}

// ── Import from cmd-twr ────────────────────────────────────────────────────

/**
 * Whether an error says the daemon has no importer. A daemon that does not
 * know an action cannot read the request at all: the server answers 422 with
 * serde's "unknown variant", not with an action's `{error}`. Read off the
 * error's own fields (`ActionError` in `api/client.ts`).
 */
export function importUnsupported(e: unknown): boolean {
  const { status, body, message } = (e ?? {}) as { status?: unknown; body?: unknown; message?: unknown };
  const words = `${typeof body === "string" ? body : ""} ${typeof message === "string" ? message : ""}`;
  return status === 422 || /unknown variant|unknown action/i.test(words);
}

export const IMPORT_UNSUPPORTED_MESSAGE =
  "This daemon cannot import yet. Update okena on the machine, then try again.";

export type ImportResult = PlanResult | { ok: false; unsupported: true; message: string };

export async function sendImport(post: Post, dryRun: boolean, disableSource: boolean): Promise<ImportResult> {
  try {
    return { ok: true, plan: readPlan(await post(importRequest(dryRun, disableSource))) };
  } catch (e) {
    if (importUnsupported(e)) return { ok: false, unsupported: true, message: IMPORT_UNSUPPORTED_MESSAGE };
    return { ok: false, message: errorMessage(e) };
  }
}

export type ImportStage = "none" | "preview" | "imported" | "disabled";

export interface ImportState {
  busy: "preview" | "import" | "disable" | null;
  /** What `plan` is the answer to. */
  stage: ImportStage;
  plan: SetupPlan | null;
  error: string | null;
  /** The daemon has no importer: nothing here can work until it is updated. */
  unsupported: boolean;
}

export const NO_IMPORT: ImportState = { busy: null, stage: "none", plan: null, error: null, unsupported: false };

export type ImportAction =
  | { type: "start"; what: "preview" | "import" | "disable" }
  | { type: "result"; what: "preview" | "import" | "disable"; result: ImportResult };

const STAGE_AFTER: Record<"preview" | "import" | "disable", ImportStage> = {
  preview: "preview",
  import: "imported",
  disable: "disabled",
};

export function importReducer(state: ImportState, action: ImportAction): ImportState {
  switch (action.type) {
    case "start":
      return state.busy ? state : { ...state, busy: action.what, error: null };
    case "result": {
      const { result } = action;
      if (result.ok) return { ...state, busy: null, stage: STAGE_AFTER[action.what], plan: result.plan };
      return {
        ...state,
        busy: null,
        error: result.message,
        unsupported: "unsupported" in result && result.unsupported,
      };
    }
  }
}

/** Import follows a preview, and is not offered again once it ran. */
export function canImport(state: ImportState): boolean {
  return state.busy === null && state.stage === "preview" && !state.unsupported;
}

/**
 * The steps an import left for "Switch these off in cmd-twr": whatever is
 * still `todo` after a run that changed things. Empty before the import.
 */
export function stepsToSwitchOff(state: ImportState): SetupStep[] {
  return state.stage === "imported" || state.stage === "disabled" ? remainingSteps(state.plan) : [];
}
