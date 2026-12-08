import type { AgentActivity, PrState } from "../../api/types";

/** Warning for "it is your turn", red for stuck, green for busy, muted for the rest. */
export const ACTIVITY_COLOR: Record<AgentActivity, string> = {
  needs_input: "var(--ok-yellow)",
  ready_for_review: "var(--ok-yellow)",
  unknown: "var(--ok-yellow)",
  blocked: "var(--ok-red)",
  working: "var(--ok-green)",
  waiting: "var(--ok-text-muted)",
  done: "var(--ok-text-muted)",
  stopped: "var(--ok-text-muted)",
};

export const PR_STATE_COLOR: Record<PrState, string> = {
  Open: "var(--ok-green)",
  Draft: "var(--ok-text-secondary)",
  Merged: "var(--ok-purple)",
  Closed: "var(--ok-red)",
};

export const SECTION_LABEL_CLASS =
  "text-[10px] font-bold uppercase tracking-wide text-[var(--ok-text-muted)]";

export const CHIP_CLASS =
  "inline-flex items-center gap-1 rounded-[3px] border border-[var(--ok-border)] px-1.5 py-px text-[10px] leading-4 text-[var(--ok-text-secondary)]";

export const SMALL_BUTTON_CLASS =
  "rounded-[3px] border border-[var(--ok-border)] px-2 py-1 text-[11px] text-[var(--ok-text)] hover:bg-[var(--ok-hover)] disabled:opacity-50 pointer-coarse:min-h-8";

export const SMALL_PRIMARY_BUTTON_CLASS =
  "rounded-[3px] bg-[var(--ok-blue)] px-2 py-1 text-[11px] text-white hover:brightness-110 disabled:opacity-50 pointer-coarse:min-h-8";

export const SMALL_DANGER_BUTTON_CLASS =
  "rounded-[3px] border border-[var(--ok-red)]/60 px-2 py-1 text-[11px] text-[var(--ok-red)] hover:bg-[var(--ok-red)]/10 disabled:opacity-50 pointer-coarse:min-h-8";
