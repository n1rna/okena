import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import type { JsonValue, SetupRow } from "../../api/types";
import {
  AUTOMATION_TOGGLES,
  DEFAULT_CLONE_PARENT,
  GITHUB_LOGIN_COMMAND,
  TASK_PROVIDERS,
  addProjectRequest,
  agentLoginCommand,
  automationPatch,
  cloneRequest,
  cloneState,
  connectTasks,
  gitIdentityCommand,
  saveOnePasswordToken,
  saveSlackToken,
  slackTargetPatch,
  startedClone,
  takeSecret,
  toggleValue,
  type AutomationToggle,
  type Outcome,
  type StartedClone,
} from "../../utils/setup";
import { TEXT_INPUT_CLASS } from "../claudeStyles";
import { SECTION_LABEL_CLASS, SMALL_BUTTON_CLASS, SMALL_PRIMARY_BUTTON_CLASS } from "../agents/agentStyles";
import type { SetupContext } from "./SetupView";

/** What a submit came to, under the form that made it. */
export function OutcomeLine({ outcome }: { outcome: Outcome | null }) {
  if (!outcome) return null;
  return (
    <div
      role="status"
      className={`break-words text-[11px] ${outcome.ok ? "text-[var(--ok-green)]" : "text-[var(--ok-red)]"}`}
    >
      {outcome.message}
    </div>
  );
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="flex min-w-0 flex-1 flex-col gap-1">
      <span className={SECTION_LABEL_CLASS}>{label}</span>
      {children}
    </label>
  );
}

function failure(e: unknown): Outcome {
  return { ok: false, message: e instanceof Error ? e.message : String(e) };
}

/** Shown in place of a button that needs a terminal when the daemon has no project to open one in. */
function RunItYourself({ command }: { command: string }) {
  return (
    <div className="text-[11px] text-[var(--ok-text-muted)]">
      This machine has no project to open a terminal in. Add one below, or run this on the machine:{" "}
      <code className="break-all text-[var(--ok-text-secondary)]">{command}</code>
    </div>
  );
}

// ── GitHub, the agent CLI ──────────────────────────────────────────────────

/** Sign in: a terminal on the box running `gh`'s login, or the agent CLI at its own. */
export function LoginAction({ row, context }: { row: SetupRow; context: SetupContext }) {
  const command =
    row.id === "github" ? GITHUB_LOGIN_COMMAND : agentLoginCommand(context.settings?.agentCommand);
  if (!context.terminalProject) return <RunItYourself command={command} />;
  return (
    <div className="flex flex-wrap items-center gap-2">
      <button className={SMALL_PRIMARY_BUTTON_CLASS} onClick={() => context.onRunInTerminal(row.id, command)}>
        Sign in
      </button>
      <span className="text-[11px] text-[var(--ok-text-muted)]">
        opens a terminal in {context.terminalProject.name} running <code>{command}</code>
      </span>
    </div>
  );
}

// ── Git identity ───────────────────────────────────────────────────────────

/** Name and email, set with `git config --global` in a terminal on the box. */
export function GitIdentityAction({ context }: { context: SetupContext }) {
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const command = gitIdentityCommand(name, email);
  const apply = (event: FormEvent) => {
    event.preventDefault();
    if (command) context.onRunInTerminal("git_identity", command);
  };
  return (
    <form className="flex flex-col gap-2" onSubmit={apply}>
      <div className="flex flex-wrap items-end gap-2">
        <Field label="Name">
          <input
            className={TEXT_INPUT_CLASS}
            value={name}
            autoComplete="name"
            placeholder="Your name on commits"
            onChange={(event) => setName(event.target.value)}
          />
        </Field>
        <Field label="Email">
          <input
            className={TEXT_INPUT_CLASS}
            type="email"
            value={email}
            autoComplete="email"
            placeholder="you@example.com"
            onChange={(event) => setEmail(event.target.value)}
          />
        </Field>
        {context.terminalProject && (
          <button className={SMALL_PRIMARY_BUTTON_CLASS} disabled={!command}>
            Apply
          </button>
        )}
      </div>
      {!context.terminalProject && (
        <RunItYourself command={command ?? 'git config --global user.name "<name>"'} />
      )}
    </form>
  );
}

// ── Projects ───────────────────────────────────────────────────────────────

/**
 * Clone a repository onto the box, or add a directory that is already there.
 *
 * The daemon answers a clone at once and runs it in the background: the
 * project is in the state as being created, with git's progress line, and is
 * taken out again when the clone fails (with a toast that says why).
 */
export function ProjectsAction({ context }: { context: SetupContext }) {
  const [url, setUrl] = useState("");
  const [into, setInto] = useState("");
  const [path, setPath] = useState("");
  const [busy, setBusy] = useState<"clone" | "add" | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [cloning, setCloning] = useState<(StartedClone & { seen: boolean; since: number }) | null>(null);
  const [now, setNow] = useState(() => Date.now());

  const clone = cloneRequest(url, into);
  const add = addProjectRequest(path);

  // Follow the clone in the state until it is finished or rolled back.
  const { allProjects, onChanged } = context;
  const progress = cloning ? cloneState(allProjects, cloning, cloning.seen, now - cloning.since) : null;
  const inState = cloning !== null && allProjects.some((p) => p.id === cloning.projectId);
  useEffect(() => {
    if (!cloning || !progress) return;
    if (progress.state === "cloning") {
      if (inState && !cloning.seen) setCloning({ ...cloning, seen: true });
      // A clone that never shows up is given up on by the clock.
      const timer = setTimeout(() => setNow(Date.now()), 1000);
      return () => clearTimeout(timer);
    }
    setCloning(null);
    setOutcome(
      progress.state === "done"
        ? { ok: true, message: `Cloned into ${cloning.path}.` }
        : { ok: false, message: "The clone failed. The notice at the corner of the page says why." },
    );
    onChanged();
  }, [cloning, progress, inState, now, onChanged]);

  const send = async (which: "clone" | "add", event: FormEvent) => {
    event.preventDefault();
    const request = which === "clone" ? clone : add;
    if (!request || busy || cloning) return;
    setBusy(which);
    setOutcome(null);
    try {
      const reply = await context.post(request);
      if (request.action === "clone_project") {
        const started = startedClone(reply);
        if (started) {
          setNow(Date.now());
          setCloning({ ...started, seen: false, since: Date.now() });
        } else {
          setOutcome({ ok: true, message: "The clone has started." });
        }
        setUrl("");
      } else {
        setOutcome({ ok: true, message: `Added ${path.trim()}.` });
        setPath("");
      }
      context.onChanged();
    } catch (e) {
      setOutcome(failure(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      <form className="flex flex-wrap items-end gap-2" onSubmit={(event) => send("clone", event)}>
        <Field label="Clone a repository">
          <input
            className={TEXT_INPUT_CLASS}
            value={url}
            placeholder="https://github.com/acme/widgets.git"
            onChange={(event) => setUrl(event.target.value)}
          />
        </Field>
        <Field label="Into (optional)">
          <input
            className={TEXT_INPUT_CLASS}
            value={into}
            placeholder={DEFAULT_CLONE_PARENT}
            onChange={(event) => setInto(event.target.value)}
          />
        </Field>
        <button className={SMALL_PRIMARY_BUTTON_CLASS} disabled={!clone || busy !== null || cloning !== null}>
          {busy === "clone" || cloning ? "Cloning…" : "Clone"}
        </button>
      </form>
      <form className="flex flex-wrap items-end gap-2" onSubmit={(event) => send("add", event)}>
        <Field label="Or add a directory already on this machine">
          <input
            className={TEXT_INPUT_CLASS}
            value={path}
            placeholder="~/repos/widgets"
            onChange={(event) => setPath(event.target.value)}
          />
        </Field>
        <button className={SMALL_BUTTON_CLASS} disabled={!add || busy !== null}>
          {busy === "add" ? "Adding…" : "Add"}
        </button>
      </form>
      {cloning && (
        <div role="status" className="break-words text-[11px] text-[var(--ok-text-secondary)]">
          Cloning into {cloning.path}…{progress?.state === "cloning" && progress.progress ? ` ${progress.progress}` : ""}
        </div>
      )}
      <OutcomeLine outcome={outcome} />
    </div>
  );
}

// ── Task tracker ───────────────────────────────────────────────────────────

/**
 * The tracker's API key. The field is uncontrolled and emptied the moment it
 * is submitted (`takeSecret`): the key exists in this page only as the
 * argument of the one request that sends it.
 */
export function TasksAction({ context }: { context: SetupContext }) {
  const [kind, setKind] = useState(TASK_PROVIDERS[0].kind);
  const [busy, setBusy] = useState(false);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const keyRef = useRef<HTMLInputElement>(null);

  const connect = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || !keyRef.current) return;
    const key = takeSecret(keyRef.current);
    setBusy(true);
    setOutcome(null);
    const result = await connectTasks(context.post, kind, key);
    setBusy(false);
    setOutcome(result);
    if (result.ok) context.onChanged();
  };

  return (
    <form className="flex flex-col gap-2" onSubmit={connect}>
      <div className="flex flex-wrap items-end gap-2">
        <label className="flex flex-col gap-1">
          <span className={SECTION_LABEL_CLASS}>Tracker</span>
          <select
            className={`${TEXT_INPUT_CLASS} w-auto`}
            value={kind}
            onChange={(event) => setKind(event.target.value)}
          >
            {TASK_PROVIDERS.map((provider) => (
              <option key={provider.kind} value={provider.kind}>
                {provider.label}
              </option>
            ))}
          </select>
        </label>
        <Field label="API key">
          <input
            ref={keyRef}
            className={TEXT_INPUT_CLASS}
            type="password"
            name="task-api-key"
            autoComplete="off"
            spellCheck={false}
            placeholder="A personal API key (Linear: Settings → Security & access)"
          />
        </Field>
        <button className={SMALL_PRIMARY_BUTTON_CLASS} disabled={busy}>
          {busy ? "Checking the key…" : "Connect"}
        </button>
      </div>
      <OutcomeLine outcome={outcome} />
    </form>
  );
}

// ── Slack ──────────────────────────────────────────────────────────────────

/** The bot token (kept on the box, write-only) and where posts go (a setting). */
export function SlackAction({ context }: { context: SetupContext }) {
  const { settings } = context;
  const [dmUser, setDmUser] = useState(settings?.slackDmUser ?? "");
  const [channel, setChannel] = useState(settings?.slackChannel ?? "");
  const [busy, setBusy] = useState<"token" | "target" | null>(null);
  const [tokenOutcome, setTokenOutcome] = useState<Outcome | null>(null);
  const [targetOutcome, setTargetOutcome] = useState<Outcome | null>(null);
  const tokenRef = useRef<HTMLInputElement>(null);

  // The settings arrive after the first render, and change when saved elsewhere.
  const savedDmUser = settings?.slackDmUser;
  const savedChannel = settings?.slackChannel;
  useEffect(() => {
    if (savedDmUser !== undefined) setDmUser(savedDmUser);
    if (savedChannel !== undefined) setChannel(savedChannel);
  }, [savedDmUser, savedChannel]);

  const saveToken = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || !tokenRef.current) return;
    const token = takeSecret(tokenRef.current);
    setBusy("token");
    setTokenOutcome(null);
    const result = await saveSlackToken(context.post, token);
    setBusy(null);
    setTokenOutcome(result);
    context.onChanged();
  };

  const saveTarget = async (event: FormEvent) => {
    event.preventDefault();
    if (busy) return;
    setBusy("target");
    setTargetOutcome(null);
    try {
      await context.post({ action: "set_settings", patch: slackTargetPatch(dmUser, channel) });
      setTargetOutcome({ ok: true, message: "Saved." });
      context.onChanged();
    } catch (e) {
      setTargetOutcome(failure(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      <form className="flex flex-col gap-2" onSubmit={saveToken}>
        <div className="flex flex-wrap items-end gap-2">
          <Field label="Bot token">
            <input
              ref={tokenRef}
              className={TEXT_INPUT_CLASS}
              type="password"
              name="slack-bot-token"
              autoComplete="off"
              spellCheck={false}
              placeholder="xoxb-… (needs chat:write; users:read.email and im:write to DM by email)"
            />
          </Field>
          <button className={SMALL_PRIMARY_BUTTON_CLASS} disabled={busy !== null}>
            {busy === "token" ? "Saving…" : "Save token"}
          </button>
        </div>
        <OutcomeLine outcome={tokenOutcome} />
      </form>
      <form className="flex flex-col gap-2" onSubmit={saveTarget}>
        <div className="flex flex-wrap items-end gap-2">
          <Field label="DM (member id or email)">
            <input
              className={TEXT_INPUT_CLASS}
              value={dmUser}
              placeholder="you@example.com"
              onChange={(event) => setDmUser(event.target.value)}
            />
          </Field>
          <Field label="Or a channel id">
            <input
              className={TEXT_INPUT_CLASS}
              value={channel}
              placeholder="C0123456789"
              onChange={(event) => setChannel(event.target.value)}
            />
          </Field>
          <button className={SMALL_BUTTON_CLASS} disabled={busy !== null}>
            {busy === "target" ? "Saving…" : "Save"}
          </button>
        </div>
        <OutcomeLine outcome={targetOutcome} />
      </form>
    </div>
  );
}

// ── Automations ────────────────────────────────────────────────────────────

/** A few switches over `settings.automations`, each one `set_settings` patch. */
export function AutomationsAction({ context }: { context: SetupContext }) {
  const { settings, projects } = context;
  const [intakeProject, setIntakeProject] = useState("");
  const [busy, setBusy] = useState<AutomationToggle | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);

  if (!settings) {
    return <div className="text-[11px] text-[var(--ok-text-muted)]">Reading the settings…</div>;
  }

  // The intake names a project as the daemon knows it: by name.
  const project = intakeProject || settings.intakeProject || projects[0]?.name || "";

  const save = async (toggle: AutomationToggle, patch: JsonValue | null) => {
    if (busy) return;
    if (!patch) {
      setOutcome({ ok: false, message: "The intake needs a project to start work in. Add one under Projects first." });
      return;
    }
    setBusy(toggle);
    setOutcome(null);
    try {
      await context.post({ action: "set_settings", patch });
      context.onChanged();
    } catch (e) {
      setOutcome(failure(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      {AUTOMATION_TOGGLES.map((toggle) => {
        const on = toggleValue(settings, toggle.id);
        return (
          <div key={toggle.id} className="flex flex-wrap items-start gap-x-3 gap-y-1" data-toggle={toggle.id}>
            <button
              role="switch"
              aria-checked={on}
              aria-label={toggle.label}
              disabled={busy !== null}
              className={`mt-0.5 w-10 flex-shrink-0 rounded-[3px] border px-1 py-0.5 text-[10px] font-bold uppercase disabled:opacity-50 ${
                on
                  ? "border-[var(--ok-green)] text-[var(--ok-green)]"
                  : "border-[var(--ok-border)] text-[var(--ok-text-muted)]"
              }`}
              onClick={() => save(toggle.id, automationPatch(toggle.id, !on, settings, project))}
            >
              {on ? "on" : "off"}
            </button>
            <div className="min-w-0 flex-1">
              <div className="text-[12px] text-[var(--ok-text)]">{toggle.label}</div>
              <div className="text-[11px] text-[var(--ok-text-muted)]">{toggle.explains}</div>
            </div>
            {toggle.id === "intake" && (
              <label className="flex items-center gap-1.5 text-[11px] text-[var(--ok-text-muted)]">
                project
                <select
                  className={`${TEXT_INPUT_CLASS} w-auto`}
                  aria-label="Project the intake starts work in"
                  value={project}
                  disabled={busy !== null}
                  onChange={(event) => {
                    setIntakeProject(event.target.value);
                    // Already on: picking another project is a change to save.
                    if (on) void save("intake", automationPatch("intake", true, settings, event.target.value));
                  }}
                >
                  {projects.length === 0 && <option value="">no projects yet</option>}
                  {/* A mapped project that is not in the list any more still shows as what is set. */}
                  {project && !projects.some((p) => p.name === project) && <option value={project}>{project}</option>}
                  {projects.map((p) => (
                    <option key={p.id} value={p.name}>
                      {p.name}
                    </option>
                  ))}
                </select>
              </label>
            )}
          </div>
        );
      })}
      <OutcomeLine outcome={outcome} />
    </div>
  );
}

// ── Secret files ───────────────────────────────────────────────────────────

/**
 * The 1Password service-account token that secret files are fetched with.
 * Kept on the box, write-only, and handled like the other secrets: an
 * uncontrolled field emptied on submit. Which files, and fetching them, is
 * the project's worktree setup.
 */
export function SecretsAction({ context }: { context: SetupContext }) {
  const [busy, setBusy] = useState(false);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const tokenRef = useRef<HTMLInputElement>(null);

  const save = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || !tokenRef.current) return;
    const token = takeSecret(tokenRef.current);
    setBusy(true);
    setOutcome(null);
    const result = await saveOnePasswordToken(context.post, token);
    setBusy(false);
    setOutcome(result);
    if (result.ok) context.onChanged();
  };

  return (
    <form className="flex flex-col gap-2" onSubmit={save}>
      <div className="flex flex-wrap items-end gap-2">
        <Field label="1Password service-account token">
          <input
            ref={tokenRef}
            className={TEXT_INPUT_CLASS}
            type="password"
            name="onepassword-token"
            autoComplete="off"
            spellCheck={false}
            placeholder="ops_…"
          />
        </Field>
        <button className={SMALL_PRIMARY_BUTTON_CLASS} disabled={busy}>
          {busy ? "Saving…" : "Save token"}
        </button>
      </div>
      <OutcomeLine outcome={outcome} />
    </form>
  );
}

// ── cmd-twr ────────────────────────────────────────────────────────────────

/**
 * The cmd-twr row has no control yet: the row's own detail and hint say what
 * there is to import and how.
 */
export function CmdTwrAction({ row, context }: { row: SetupRow; context: SetupContext }) {
  return (
    <div className="flex flex-col gap-2 text-[11px] text-[var(--ok-text-muted)]">
      <div>
        Projects, the task tracker, Slack and automations can be brought over from cmd-twr. Until this page can
        do it, run the command above on the machine.
      </div>
      <CmdTwrImportSlot row={row} context={context} />
    </div>
  );
}

/**
 * Where the "Import from cmd-twr" button goes, once the daemon has the
 * importer: a dry run that lists what would come across, then the import,
 * then `context.onChanged()`. Renders nothing until then.
 */
export function CmdTwrImportSlot(_props: { row: SetupRow; context: SetupContext }) {
  return null;
}
