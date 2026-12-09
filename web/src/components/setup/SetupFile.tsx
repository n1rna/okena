import { useReducer, useState, type ChangeEvent, type Dispatch } from "react";
import type { SetupPlan, SetupStepState } from "../../api/types";
import type { Post } from "../../utils/setup";
import {
  EXPORT_FILE_NAME,
  MAX_SETUP_FILE_BYTES,
  NO_IMPORT,
  STEP_LABEL,
  canApply,
  canImport,
  exportSetupFile,
  importReducer,
  needsAttention,
  planSummary,
  previewIsStale,
  sendImport,
  sendSetupFile,
  stepsToSwitchOff,
  type FilePanelAction,
  type FilePanelState,
  type ImportState,
} from "../../utils/setupFile";
import { TEXT_INPUT_CLASS } from "../claudeStyles";
import {
  SECTION_LABEL_CLASS,
  SMALL_BUTTON_CLASS,
  SMALL_DANGER_BUTTON_CLASS,
  SMALL_PRIMARY_BUTTON_CLASS,
} from "../agents/agentStyles";

const STEP_COLOR: Record<SetupStepState, string> = {
  todo: "var(--ok-blue)",
  done: "var(--ok-green)",
  blocked: "var(--ok-yellow)",
  failed: "var(--ok-red)",
  skipped: "var(--ok-text-muted)",
};

/**
 * A plan from the daemon: one line per step with its state, title and detail.
 * The detail of a blocked or failed step is why it did not happen, so it is
 * set apart in the state's colour.
 */
export function PlanList({ plan, heading }: { plan: SetupPlan; heading: string }) {
  return (
    <div className="flex flex-col gap-1" data-testid="setup-plan">
      <div className="flex flex-wrap items-baseline gap-x-2">
        <span className={SECTION_LABEL_CLASS}>{heading}</span>
        <span className="text-[11px] text-[var(--ok-text-muted)]">{planSummary(plan)}</span>
      </div>
      {plan.steps.length > 0 && (
        <ul className="flex flex-col rounded-[3px] border border-[var(--ok-border)]">
          {plan.steps.map((step) => {
            const color = STEP_COLOR[step.state];
            return (
              <li
                key={step.id}
                className="flex items-start gap-2 border-b border-[var(--ok-border)] px-2 py-1.5 last:border-b-0"
                data-step={step.id}
                data-step-state={step.state}
              >
                <span
                  className="w-14 flex-shrink-0 pt-px text-[10px] font-bold uppercase tracking-wide"
                  style={{ color }}
                >
                  {STEP_LABEL[step.state]}
                </span>
                <div className="min-w-0 flex-1">
                  <div className="break-words text-[12px] text-[var(--ok-text)]">{step.title || step.id}</div>
                  {step.detail &&
                    (needsAttention(step) ? (
                      <div
                        role="alert"
                        className="mt-1 break-words rounded-[3px] border px-2 py-1 text-[12px] font-bold"
                        style={{ color, borderColor: color }}
                      >
                        {step.detail}
                      </div>
                    ) : (
                      <div className="break-words text-[11px] text-[var(--ok-text-muted)]">{step.detail}</div>
                    ))}
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

function ErrorLine({ message }: { message: string }) {
  return (
    <div role="alert" className="whitespace-pre-wrap break-words text-[11px] text-[var(--ok-red)]">
      {message}
    </div>
  );
}

// ── Setup file ─────────────────────────────────────────────────────────────

/** The header's button that opens and closes the setup file panel. */
export function SetupFileButton({ open, onToggle }: { open: boolean; onToggle: () => void }) {
  return (
    <button
      className={SMALL_BUTTON_CLASS}
      aria-expanded={open}
      title="Apply a team's setup file to this machine, or export this machine's"
      onClick={onToggle}
    >
      Setup file
    </button>
  );
}

export interface SetupFilePanelProps {
  state: FilePanelState;
  dispatch: Dispatch<FilePanelAction>;
  post: Post;
  /** The machine changed: read the checklist again. */
  onChanged: () => void;
}

/**
 * Apply a team's setup file, or export this machine's
 * (`docs/reference/devbox.md` § Setup file). The file is pasted or picked,
 * previewed (`dry_run`), and applied only as the text that was previewed.
 * Everything it holds is in `state`, which closing resets.
 */
export function SetupFilePanel({ state, dispatch, post, onChanged }: SetupFilePanelProps) {
  const [copied, setCopied] = useState(false);
  if (!state.open) return null;
  const applying = state.busy === "apply";

  const run = async (dryRun: boolean) => {
    if (state.busy || (!dryRun && !canApply(state))) return;
    const text = state.text;
    const id = state.run + 1;
    dispatch({ type: "start", what: dryRun ? "preview" : "apply" });
    const result = await sendSetupFile(post, text, dryRun);
    if (result.ok) dispatch({ type: "planned", run: id, dryRun, text, plan: result.plan });
    else dispatch({ type: "failed", run: id, message: result.message });
    // Applying changes the machine even when it ends in an error.
    if (!dryRun) onChanged();
  };

  const exportIt = async () => {
    if (state.busy) return;
    const id = state.run + 1;
    dispatch({ type: "start", what: "export" });
    setCopied(false);
    const result = await exportSetupFile(post);
    if (result.ok) dispatch({ type: "exported", run: id, yaml: result.yaml });
    else dispatch({ type: "failed", run: id, message: result.message });
  };

  const pick = async (event: ChangeEvent<HTMLInputElement>) => {
    const input = event.target;
    const file = input.files?.[0];
    input.value = "";
    if (!file) return;
    if (file.size > MAX_SETUP_FILE_BYTES) {
      dispatch({ type: "failed", run: state.run, message: `${file.name} is too large to be a setup file.` });
      return;
    }
    dispatch({ type: "edit", text: await file.text() });
  };

  const copy = async () => {
    if (!state.exported) return;
    try {
      await navigator.clipboard.writeText(state.exported);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  };

  const download = () => {
    if (!state.exported) return;
    const url = URL.createObjectURL(new Blob([state.exported], { type: "application/yaml" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = EXPORT_FILE_NAME;
    link.click();
    URL.revokeObjectURL(url);
  };

  return (
    <section
      className="flex flex-col gap-2 rounded-[var(--ok-radius)] border border-[var(--ok-border)] bg-[var(--ok-canvas)] px-3 py-2"
      data-testid="setup-file-panel"
    >
      <div className="flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <h3 className="text-[13px] font-bold text-[var(--ok-text)]">Setup file</h3>
          <div className="mt-0.5 text-[11px] text-[var(--ok-text-muted)]">
            What a team's machines have in common: repositories, the agent, the task tracker, automations. Paste
            your team's file or pick it, preview what it would do here, then apply it. Your own keys are entered in
            the rows below.
          </div>
        </div>
        <button className={SMALL_BUTTON_CLASS} disabled={applying} onClick={() => dispatch({ type: "close" })}>
          Close
        </button>
      </div>

      <textarea
        className={`${TEXT_INPUT_CLASS} min-h-[140px] resize-y font-mono`}
        aria-label="Setup file, YAML or JSON"
        placeholder={"version: 1\nrepositories:\n  - url: https://example.com/acme/widgets.git"}
        spellCheck={false}
        autoComplete="off"
        value={state.text}
        readOnly={applying}
        onChange={(event) => dispatch({ type: "edit", text: event.target.value })}
      />

      <div className="flex flex-wrap items-center gap-2">
        <button
          className={SMALL_PRIMARY_BUTTON_CLASS}
          disabled={state.busy !== null || !state.text.trim()}
          onClick={() => run(true)}
        >
          {state.busy === "preview" ? "Previewing…" : "Preview"}
        </button>
        <button
          className={SMALL_PRIMARY_BUTTON_CLASS}
          data-action="apply"
          disabled={!canApply(state)}
          title={canApply(state) ? "Do what the preview lists" : "Preview this text first"}
          onClick={() => run(false)}
        >
          {applying ? "Applying…" : "Apply"}
        </button>
        <label className={`${SMALL_BUTTON_CLASS} cursor-pointer`}>
          Pick a file…
          <input
            type="file"
            className="hidden"
            accept=".yaml,.yml,.json,text/plain"
            disabled={state.busy !== null}
            onChange={pick}
          />
        </label>
        <span className="text-[11px] text-[var(--ok-text-muted)]">YAML or JSON. Preview changes nothing.</span>
      </div>

      {applying && (
        <div role="status" className="text-[11px] text-[var(--ok-text-secondary)]">
          Applying. Cloning repositories can take several minutes; keep this page open until the plan shows.
        </div>
      )}
      {state.error && <ErrorLine message={state.error} />}
      {previewIsStale(state) && state.plan && (
        <div className="text-[11px] text-[var(--ok-yellow)]">
          The text changed since this preview. Preview again before applying.
        </div>
      )}
      {state.plan && (
        <PlanList
          plan={state.plan}
          heading={state.planKind === "applied" ? "What applying did" : "What applying would do"}
        />
      )}

      <div className="flex flex-col gap-2 border-t border-[var(--ok-border)] pt-2">
        <div className="flex flex-wrap items-center gap-2">
          <button className={SMALL_BUTTON_CLASS} disabled={state.busy !== null} onClick={exportIt}>
            {state.busy === "export" ? "Exporting…" : "Export this machine's setup"}
          </button>
          <span className="min-w-0 flex-1 text-[11px] text-[var(--ok-text-muted)]">
            The export contains no keys or tokens and is meant to be shared with teammates. Read it before you do:
            a prompt may still say something only you should see.
          </span>
        </div>
        {state.exported !== null && (
          <>
            <textarea
              className={`${TEXT_INPUT_CLASS} min-h-[140px] resize-y font-mono`}
              aria-label="This machine's setup file"
              data-testid="setup-export"
              readOnly
              value={state.exported}
            />
            <div className="flex flex-wrap items-center gap-2">
              <button className={SMALL_BUTTON_CLASS} onClick={copy}>
                {copied ? "Copied" : "Copy"}
              </button>
              <button className={SMALL_BUTTON_CLASS} onClick={download}>
                Download {EXPORT_FILE_NAME}
              </button>
            </div>
          </>
        )}
      </div>
    </section>
  );
}

// ── Import from cmd-twr ────────────────────────────────────────────────────

export interface CmdTwrImportViewProps {
  state: ImportState;
  onPreview: () => void;
  onImport: () => void;
  onSwitchOff: () => void;
}

const IMPORT_HEADING: Record<ImportState["stage"], string> = {
  none: "",
  preview: "What importing would do",
  imported: "What the import did",
  disabled: "After switching off in cmd-twr",
};

/** The import's controls and plan as a function of its state. */
export function CmdTwrImportView({ state, onPreview, onImport, onSwitchOff }: CmdTwrImportViewProps) {
  const left = stepsToSwitchOff(state);
  const busy = state.busy !== null;
  return (
    <div className="flex flex-col gap-2" data-testid="cmd-twr-import">
      <div className="flex flex-wrap items-center gap-2">
        <button className={SMALL_BUTTON_CLASS} disabled={busy || state.unsupported} onClick={onPreview}>
          {state.busy === "preview" ? "Previewing…" : "Preview import"}
        </button>
        <button
          className={SMALL_PRIMARY_BUTTON_CLASS}
          data-action="import"
          disabled={!canImport(state)}
          title={canImport(state) ? "Do what the preview lists" : "Preview the import first"}
          onClick={onImport}
        >
          {state.busy === "import" ? "Importing…" : "Import"}
        </button>
        <span className="text-[11px] text-[var(--ok-text-muted)]">
          Importing changes okena only. cmd-twr is left as it is.
        </span>
      </div>
      {state.busy === "import" && (
        <div role="status" className="text-[11px] text-[var(--ok-text-secondary)]">
          Importing. This can take a few minutes; keep this page open until the plan shows.
        </div>
      )}
      {state.error && <ErrorLine message={state.error} />}
      {state.plan && <PlanList plan={state.plan} heading={IMPORT_HEADING[state.stage]} />}
      {left.length > 0 && (
        <div
          className="flex flex-col gap-2 rounded-[3px] border border-[var(--ok-yellow)]/60 px-2 py-2"
          data-testid="cmd-twr-switch-off"
        >
          <div className="text-[12px] text-[var(--ok-text)]">
            cmd-twr is still doing this work too. Until you switch these off there, both tools act on the same
            tickets and pull requests.
          </div>
          <ul className="flex list-disc flex-col gap-1 pl-4 text-[11px] text-[var(--ok-text-secondary)]">
            {left.map((step) => (
              <li key={step.id} className="break-words">
                <span className="text-[var(--ok-text)]">{step.title || step.id}</span>
                {step.detail ? `: ${step.detail}` : ""}
              </li>
            ))}
          </ul>
          <div>
            <button className={SMALL_DANGER_BUTTON_CLASS} disabled={busy} onClick={onSwitchOff}>
              {state.busy === "disable" ? "Switching off…" : "Switch these off in cmd-twr"}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

/**
 * "Import from cmd-twr" in the `cmd_twr` row: a dry run that lists what would
 * come across, the import, and, when the daemon leaves steps `todo` after it,
 * switching those off in cmd-twr as a separate decision.
 */
export function CmdTwrImport({ post, onChanged }: { post: Post; onChanged: () => void }) {
  const [state, dispatch] = useReducer(importReducer, NO_IMPORT);

  const run = async (what: "preview" | "import" | "disable") => {
    if (state.busy) return;
    dispatch({ type: "start", what });
    const result = await sendImport(post, what === "preview", what === "disable");
    dispatch({ type: "result", what, result });
    if (what !== "preview") onChanged();
  };

  return (
    <CmdTwrImportView
      state={state}
      onPreview={() => run("preview")}
      onImport={() => run("import")}
      onSwitchOff={() => run("disable")}
    />
  );
}
