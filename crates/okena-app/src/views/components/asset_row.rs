//! One row of a session's PRODUCED list.
//!
//! Shared by the session's own panel and the task detail, which list the same
//! rows and had drifted into two copies of the same markup.
//!
//! Each kind of asset gets the component it calls for, in one shared frame: an
//! icon for the kind coloured by where it stands, and its actions as icon
//! buttons. A PR row says whether it can merge: its state, conflicts, the CI
//! rollup, the review decision and unresolved threads, each a compact chip,
//! with the PR's page a click away. The CI chip opens the same checks list the
//! project header's CI popover shows.
//!
//! The PR number chip is a menu: copy the number, copy the link, open the PR.
//! A PR row has no icon buttons of its own; those live on its chip.
//!
//! Where the host has a live agent for the row (the session panel), the
//! obstacle chips are actions too: `2 unresolved`, `changes requested`,
//! `conflicts` and `behind base` each ask the agent to deal with it, and the
//! CI popover of a failing PR offers to ask it to fix the checks. The host
//! passes that capability in ([`AgentAsks`]); the row never looks for a
//! session itself, so the task detail's rows stay plain.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::*;
use gpui_component::popover::Popover;
use gpui_component::{Selectable, h_flex, v_flex};
use okena_core::api::{
    CiCheckSummary, CiStatus, MergeState, PrInfo, PrReadiness, PrState, ReviewDecision,
};
use okena_core::harness::AgentAssetKind;
use okena_core::session_assets::{DetectedState, SessionAsset};
use okena_views_git::git_header::{render_ci_checks_header, render_ci_checks_list};

use super::worktree_card::{PushState, chip, ci_chip_style, pr_chip_style};
use crate::theme::{theme, with_alpha};
use crate::ui::tokens::ui_text_ms;

/// What a PR chip can ask the row's agent to deal with. Each is one of the
/// loop's own wake-ups, so a manual ask reads the same as the loop's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrAsk {
    /// Unresolved review threads, or changes requested.
    Review,
    /// The branch conflicts with its base.
    Conflict,
    /// The branch is behind a base it must be up to date with.
    Behind,
    /// CI failed.
    CiFailed,
}

impl PrAsk {
    /// The brief (knowledge flow) the message is rendered from.
    pub fn flow(self) -> &'static str {
        match self {
            PrAsk::Review => "loop-review",
            PrAsk::Conflict => "loop-conflict",
            PrAsk::Behind => "loop-behind",
            PrAsk::CiFailed => "loop-ci-failed",
        }
    }
}

/// One message for the agent, ready to render: the brief and its
/// placeholders, and what it asks in words (for the tooltip and the toast).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentAsk {
    pub ask: PrAsk,
    pub vars: BTreeMap<String, String>,
    /// "address the 2 unresolved threads": follows "Ask the agent to".
    pub what: String,
}

impl AgentAsk {
    pub fn flow(&self) -> &'static str {
        self.ask.flow()
    }

    pub fn tooltip(&self) -> String {
        format!("Ask the agent to {}", self.what)
    }

    pub fn done(&self) -> String {
        format!("Asked the agent to {}", self.what)
    }
}

/// Sends an [`AgentAsk`] to the row's agent. The host's: it knows the session.
pub type AskAgent = Rc<dyn Fn(AgentAsk, &mut App)>;

/// Whether a row's PR chips can ask an agent for something.
#[derive(Clone, Default)]
pub enum AgentAsks {
    /// No agent behind the row: chips are plain.
    #[default]
    None,
    /// The row's session has an agent, but it is not running: chips say so
    /// rather than sending into nothing.
    Stopped,
    /// A running agent, asked through this.
    Live(AskAgent),
}

impl AgentAsks {
    fn offered(&self) -> bool {
        !matches!(self, AgentAsks::None)
    }
}

/// How a host draws a row: what goes under its chips, and whether its chips
/// can ask an agent for something.
#[derive(Default)]
pub struct AssetRowOptions {
    /// Under the chips: what the host can do with it there, such as the
    /// session panel's loop and merge controls on its PR.
    pub footer: Option<AnyElement>,
    pub agent: AgentAsks,
}

/// Render one produced asset on `bg`, as the component its kind calls for.
///
/// Every kind shares one frame — an icon for the kind, coloured by where it
/// stands, a title and caption, and its actions as icon buttons — and differs
/// in the facts and actions it carries: a PR its state, checks and what is in
/// the way of merging it; a branch its push state; a task where it stands.
pub fn render_asset_row(asset: &SessionAsset, bg: u32, cx: &App) -> AnyElement {
    render_asset_row_opts(asset, bg, AssetRowOptions::default(), cx)
}

/// An asset row with `footer` under its chips: what the host can do with it
/// there, such as the session panel's loop and merge controls on its PR.
pub fn render_asset_row_with(
    asset: &SessionAsset,
    bg: u32,
    footer: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    render_asset_row_opts(
        asset,
        bg,
        AssetRowOptions {
            footer,
            ..Default::default()
        },
        cx,
    )
}

/// An asset row as `options` says: a footer, and chips that can ask the
/// row's agent for something.
pub fn render_asset_row_opts(
    asset: &SessionAsset,
    bg: u32,
    options: AssetRowOptions,
    cx: &App,
) -> AnyElement {
    let AssetRowOptions { footer, agent } = options;
    let t = theme(cx);
    let pr_state = pr_state(asset);
    let key = row_key(asset);

    let mut chips: Vec<AnyElement> = Vec::new();
    if let Some((number, state)) = &pr_state {
        let (color, label) = pr_chip_style(*number, state, &t);
        chips.push(pr_number_chip(
            SharedString::from(format!("asset-pr-{key}")),
            label,
            color,
            pr_menu(asset),
        ));
    }
    if let Some(DetectedState::LocalOnly) = &asset.state {
        chips.push(chip("local only".into(), t.warning, cx));
    }
    if let Some(DetectedState::Pushed {
        unpushed,
        ahead,
        behind,
    }) = &asset.state
    {
        let push = PushState::from_unpushed(Some(*unpushed));
        chips.push(chip(
            push.label(),
            if push.is_pending() {
                t.warning
            } else {
                t.success
            },
            cx,
        ));
        if let Some(counts) = ahead_behind(*ahead, *behind) {
            chips.push(chip(counts, t.text_muted, cx));
        }
    }
    if let Some(pr) = asset.pr.as_ref() {
        chips.extend(readiness_chips_with(pr, &agent, &key, cx));
    }
    if let Some(summary) = asset.ci.clone() {
        chips.push(ci_checks_chip_with(
            SharedString::from(format!("asset-ci-{key}")),
            summary,
            asset.pr.clone(),
            ChecksOnDemand::Held,
            None,
            agent.clone(),
            cx,
        ));
    }
    if let Some(changes) = asset.uncommitted {
        chips.push(chip(
            format!("+{} −{} uncommitted", changes.added, changes.removed),
            t.text_muted,
            cx,
        ));
    }
    let task_state = crate::views::known_tasks::task_state(asset.task.as_ref(), cx);
    if asset.kind == AgentAssetKind::Task
        && let Some(state) = task_state.clone()
    {
        chips.push(chip(state, t.text_secondary, cx));
    }

    let icon_color = match (&asset.kind, &pr_state, &asset.state) {
        (_, Some((_, state)), _) => pr_chip_style(0, state, &t).0,
        (_, None, Some(DetectedState::LocalOnly)) => t.warning,
        (_, None, Some(DetectedState::Pushed { unpushed, .. })) if *unpushed > 0 => t.warning,
        (_, None, Some(DetectedState::Pushed { .. })) => t.success,
        _ => t.text_muted,
    };

    let buttons: Vec<AnyElement> = actions(asset)
        .into_iter()
        .enumerate()
        .map(|(i, action)| {
            let (icon, tip) = match &action {
                Action::Open { label, .. } => ("icons/external-link.svg", *label),
                Action::Copy { label, .. } => ("icons/copy.svg", *label),
            };
            okena_ui::icon_button::icon_button_sized(
                SharedString::from(format!("asset-action-{key}-{i}")),
                icon,
                22.0,
                13.0,
                &t,
            )
            .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx))
            .on_click(move |_, _window, cx| action.run(cx))
            .into_any_element()
        })
        .collect();

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(t.border))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap(px(7.0))
                .child(
                    svg()
                        .path(kind_icon(&asset.kind))
                        .flex_shrink_0()
                        .mt(px(2.0))
                        .size(px(13.0))
                        .text_color(rgb(icon_color)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.0))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_text_ms(cx))
                                .text_color(rgb(t.text_primary))
                                .child(asset.title.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_text_ms(cx))
                                .text_color(rgb(t.text_muted))
                                .child(subtitle(asset, task_state.as_deref())),
                        ),
                )
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(2.0))
                        .children(buttons),
                ),
        )
        .when(!chips.is_empty(), |row| {
            row.child(
                h_flex()
                    .pl(px(20.0))
                    .gap(px(4.0))
                    .flex_wrap()
                    .children(chips),
            )
        })
        .children(footer.map(|footer| div().pl(px(20.0)).pt(px(2.0)).child(footer)))
        .into_any_element()
}

/// Whether `asset` is a pull request still open (or a draft): the one thing a
/// loop can carry.
pub fn is_open_pr(asset: &SessionAsset) -> bool {
    matches!(pr_state(asset), Some((_, PrState::Open | PrState::Draft)))
}

/// What stands between `pr` and merging it, one chip each: conflicts, the
/// review decision, unresolved threads. Shared by every PR row, so a PR reads
/// the same wherever it is listed.
pub fn readiness_chips(pr: &PrInfo, cx: &App) -> Vec<AnyElement> {
    readiness_chips_with(pr, &AgentAsks::None, "", cx)
}

/// [`readiness_chips`], where each obstacle the agent can deal with is a chip
/// that asks it to, as `agent` allows. `key` tells this row's chips apart.
pub fn readiness_chips_with(
    pr: &PrInfo,
    agent: &AgentAsks,
    key: &str,
    cx: &App,
) -> Vec<AnyElement> {
    let t = theme(cx);
    pr_indicator_asks(pr)
        .into_iter()
        .enumerate()
        .map(|(i, (label, tone, ask))| {
            let color = match tone {
                Tone::Bad => t.error,
                Tone::Warn => t.warning,
                Tone::Good => t.success,
                Tone::Muted => t.text_muted,
            };
            match ask.filter(|_| agent.offered()) {
                Some(ask) => ask_chip(
                    SharedString::from(format!("asset-ask-{key}-{i}")),
                    label,
                    color,
                    ask_for(ask, pr, None),
                    agent,
                    cx,
                ),
                None => chip(label, color, cx),
            }
        })
        .collect()
}

/// An obstacle chip that asks the agent to deal with it: a pointer and a hover
/// while the agent runs, and a tooltip saying what will be sent; while it is
/// stopped, only a tooltip saying so.
fn ask_chip(
    id: SharedString,
    label: String,
    color: u32,
    ask: AgentAsk,
    agent: &AgentAsks,
    cx: &App,
) -> AnyElement {
    let selector = format!("asset-ask-{label}");
    let base = div()
        .id(id)
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(3.0))
        .bg(with_alpha(color, 0.15))
        .text_size(ui_text_ms(cx))
        .text_color(rgb(color))
        .child(label);
    match agent {
        AgentAsks::Live(send) => {
            let send = send.clone();
            let tip = ask.tooltip();
            base.cursor_pointer()
                .hover(move |s| s.bg(with_alpha(color, 0.3)))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .on_click(move |_, _window, cx| send(ask.clone(), cx))
                .into_any_element()
        }
        AgentAsks::Stopped => {
            let tip = stopped_tooltip(&ask);
            base.tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
            .into_any_element()
        }
        AgentAsks::None => base.into_any_element(),
    }
}

/// What a chip says while its agent is not running.
fn stopped_tooltip(ask: &AgentAsk) -> String {
    format!(
        "The agent is not running: start it to ask it to {}",
        ask.what
    )
}

/// The CI rollup as a chip that opens the checks list — the same list the
/// project header's CI popover shows. `id` must be unique among its siblings.
pub fn ci_checks_chip(
    id: SharedString,
    summary: CiCheckSummary,
    pr: Option<PrInfo>,
    cx: &App,
) -> AnyElement {
    ci_checks_chip_with(id, summary, pr, ChecksOnDemand::Held, None, AgentAsks::None, cx)
}

/// Where the checks a [`ci_checks_chip_with`] lists stand, for a rollup that
/// arrived as counts only and reads its checks when opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChecksOnDemand {
    /// `summary.checks` is what there is to show.
    Held,
    /// Asked for, not answered yet.
    Loading,
    /// The read failed; opening the chip again retries.
    Failed,
}

/// What a [`ci_checks_chip_with`] runs each time its list opens.
pub type OnChecksOpen = Rc<dyn Fn(&mut Window, &mut App)>;

/// Whether a CI rollup came without its checks: it counts some and lists none.
pub fn checks_left_out(summary: &CiCheckSummary) -> bool {
    summary.checks.is_empty() && summary.total > 0
}

/// [`ci_checks_chip`] for a rollup whose checks may still be on their way
/// (`on_open` runs each time the list opens, to read them), and whose popover
/// — when CI failed on a PR and there is an agent behind the row — ends with
/// a button asking the agent to fix it.
pub fn ci_checks_chip_with(
    id: SharedString,
    summary: CiCheckSummary,
    pr: Option<PrInfo>,
    checks: ChecksOnDemand,
    on_open: Option<OnChecksOpen>,
    agent: AgentAsks,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let (color, label) = ci_chip_style(
        &summary.status,
        summary.passed,
        summary.failed,
        summary.pending,
        &t,
    );
    let fix = ci_ask(&summary, pr.as_ref()).filter(|_| agent.offered());
    let mut popover = Popover::new(id)
        .trigger(ChipTrigger {
            label,
            color,
            selected: false,
        })
        .content(move |_, _window, cx| {
            let t = theme(cx);
            let footer = fix.clone().map(|ask| match &agent {
                AgentAsks::Live(send) => {
                    let send = send.clone();
                    let tip = ask.tooltip();
                    h_flex()
                        .px(px(8.0))
                        .py(px(6.0))
                        .border_t_1()
                        .border_color(rgb(t.border))
                        .child(
                            okena_ui::menu::menu_item(
                                "asset-ci-ask-fix",
                                "icons/sparkles.svg",
                                "Ask the agent to fix",
                                &t,
                            )
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                            })
                            .on_click(cx.listener(
                                move |state, _, window, cx| {
                                    state.dismiss(window, cx);
                                    send(ask.clone(), cx);
                                },
                            )),
                        )
                        .into_any_element()
                }
                _ => div()
                    .px(px(12.0))
                    .py(px(6.0))
                    .border_t_1()
                    .border_color(rgb(t.border))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(stopped_tooltip(&ask))
                    .into_any_element(),
            });
            let frame = v_flex()
                .w(px(360.0))
                .max_h(px(420.0))
                .child(render_ci_checks_header(&summary, pr.as_ref(), &t, cx));
            let note = match checks {
                ChecksOnDemand::Held => None,
                ChecksOnDemand::Loading => Some("Loading checks…"),
                ChecksOnDemand::Failed => Some("Could not load the checks."),
            };
            let frame = match note {
                Some(note) => frame.child(
                    div()
                        .px(px(10.0))
                        .py(px(12.0))
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_muted))
                        .child(note),
                ),
                None => frame.child(render_ci_checks_list(&summary, &t, cx)),
            };
            frame.children(footer)
        });
    if let Some(on_open) = on_open {
        popover = popover.on_open_change(move |open, window, cx| {
            if *open {
                on_open(window, cx);
            }
        });
    }
    popover.into_any_element()
}

/// The PR number as a chip that opens its menu: copy the number, copy the
/// link, open the PR.
fn pr_number_chip(id: SharedString, label: String, color: u32, menu: Vec<Action>) -> AnyElement {
    if menu.is_empty() {
        return ChipTrigger {
            label,
            color,
            selected: false,
        }
        .into_any_element();
    }
    let selector = id.to_string();
    Popover::new(id)
        .trigger(ChipTrigger {
            label,
            color,
            selected: false,
        })
        .content(move |_, _window, cx| {
            let t = theme(cx);
            v_flex()
                .debug_selector({
                    let selector = format!("{selector}-menu");
                    move || selector.clone()
                })
                .py(px(4.0))
                .min_w(px(180.0))
                .children(menu.iter().cloned().enumerate().map(|(i, action)| {
                    let icon = match &action {
                        Action::Open { .. } => "icons/external-link.svg",
                        Action::Copy { .. } => "icons/copy.svg",
                    };
                    okena_ui::menu::menu_item(
                        SharedString::from(format!("asset-pr-menu-{i}")),
                        icon,
                        action.label(),
                        &t,
                    )
                    .on_click(cx.listener(move |state, _, window, cx| {
                        state.dismiss(window, cx);
                        action.run(cx);
                    }))
                }))
        })
        .into_any_element()
}

/// The message a chip sends for `ask` about `pr`: the loop's placeholders,
/// filled the way the loop fills them. `ci` gives the failing checks for
/// [`PrAsk::CiFailed`].
pub fn ask_for(ask: PrAsk, pr: &PrInfo, ci: Option<&CiCheckSummary>) -> AgentAsk {
    let mut vars = BTreeMap::from([
        ("pr".to_string(), format!("PR #{}", pr.number)),
        ("number".to_string(), pr.number.to_string()),
        ("url".to_string(), pr.url.clone()),
    ]);
    let base = pr
        .base
        .clone()
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "the base branch".to_string());
    let what = match ask {
        PrAsk::Review => {
            let readiness = pr.readiness.as_ref();
            let count = readiness.map_or(0, |r| r.unresolved_threads);
            let changes_requested = readiness
                .is_some_and(|r| r.review_decision == Some(ReviewDecision::ChangesRequested));
            vars.insert("count".into(), count.to_string());
            vars.insert(
                "decision".into(),
                if changes_requested {
                    ", and a reviewer requested changes".to_string()
                } else {
                    String::new()
                },
            );
            match count {
                0 => "address the requested changes".to_string(),
                1 => "address the unresolved review thread".to_string(),
                n => format!("address the {n} unresolved review threads"),
            }
        }
        PrAsk::Conflict => {
            let what = format!("resolve the conflicts with {base}");
            vars.insert("base".into(), base);
            what
        }
        PrAsk::Behind => {
            let what = format!("bring {base} into the branch");
            vars.insert("base".into(), base);
            what
        }
        PrAsk::CiFailed => {
            let failing: Vec<String> = ci
                .map(|s| {
                    s.checks
                        .iter()
                        .filter(|c| c.status == CiStatus::Failure)
                        .map(|c| c.name.clone())
                        .collect()
                })
                .unwrap_or_default();
            vars.insert(
                "checks".into(),
                failing
                    .iter()
                    .map(|name| format!("- {name}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            // The loop reads the failing run's log on the daemon; a manual ask
            // leaves the agent to read it, which the brief already tells it to.
            vars.insert("log".into(), String::new());
            match failing.len() {
                1 => "fix the failing check".to_string(),
                _ => "fix the failing checks".to_string(),
            }
        }
    };
    AgentAsk { ask, vars, what }
}

/// The ask a CI rollup offers: only a failure, on a PR still open.
fn ci_ask(summary: &CiCheckSummary, pr: Option<&PrInfo>) -> Option<AgentAsk> {
    let pr = pr.filter(|p| matches!(p.state, PrState::Open | PrState::Draft))?;
    (summary.status == CiStatus::Failure).then(|| ask_for(PrAsk::CiFailed, pr, Some(summary)))
}

/// A brief the loop wrote, as one a person sends: its `[okena loop]` tag
/// becomes `[okena]`, since no loop sent it and the agent should not think one
/// is running. A brief overridden without the tag is left as it is.
pub fn manual_brief(text: &str) -> String {
    match text.strip_prefix("[okena loop]") {
        Some(rest) => format!("[okena]{rest}"),
        None => text.to_string(),
    }
}

/// A stable id fragment for one row, for element ids and the CI popover.
fn row_key(asset: &SessionAsset) -> String {
    asset
        .url
        .clone()
        .or_else(|| {
            asset
                .branch
                .as_ref()
                .map(|b| format!("{}:{b}", asset.project.as_deref().unwrap_or_default()))
        })
        .unwrap_or_else(|| asset.title.clone())
}

/// The pull request's number and state, from the poll when it saw one, else
/// from the PR okena looked up for a registered row.
fn pr_state(asset: &SessionAsset) -> Option<(u32, PrState)> {
    match &asset.state {
        Some(DetectedState::PullRequest { number, state }) => Some((*number, state.clone())),
        _ => asset.pr.as_ref().map(|p| (p.number, p.state.clone())),
    }
}

fn kind_icon(kind: &AgentAssetKind) -> &'static str {
    match kind {
        AgentAssetKind::PullRequest => "icons/git-pull-request.svg",
        AgentAssetKind::Branch => "icons/git-branch.svg",
        AgentAssetKind::Document => "icons/file.svg",
        AgentAssetKind::Task => "icons/bookmark.svg",
        AgentAssetKind::Other => "icons/link.svg",
    }
}

/// Something a row's icon button does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    /// Open a link in the browser.
    Open { url: String, label: &'static str },
    /// Put text on the clipboard, and say so.
    Copy {
        text: String,
        label: &'static str,
        done: &'static str,
    },
}

impl Action {
    fn label(&self) -> &'static str {
        match self {
            Action::Open { label, .. } | Action::Copy { label, .. } => label,
        }
    }

    fn run(&self, cx: &mut App) {
        match self {
            Action::Open { url, .. } => cx.open_url(url),
            Action::Copy { text, done, .. } => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                crate::workspace::toast::ToastManager::success(*done, cx);
            }
        }
    }
}

/// The link a row opens: `preferred` when it has one, else the row's own.
fn link_of(asset: &SessionAsset, preferred: Option<&str>) -> Option<String> {
    preferred
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .or_else(|| asset.url.clone().filter(|u| !u.is_empty()))
}

/// What the PR number chip's menu offers: the number to paste in a
/// conversation, the link, and the PR's page.
fn pr_menu(asset: &SessionAsset) -> Vec<Action> {
    let Some((number, _)) = pr_state(asset) else {
        return Vec::new();
    };
    let mut out = vec![Action::Copy {
        text: format!("#{number}"),
        label: "Copy PR number",
        done: "Copied the pull request number",
    }];
    if let Some(url) = link_of(asset, asset.pr.as_ref().map(|p| p.url.as_str())) {
        let label = if url.contains("github.com/") {
            "Open on GitHub"
        } else {
            "Open pull request"
        };
        out.push(Action::Copy {
            text: url.clone(),
            label: "Copy link",
            done: "Copied the pull request link",
        });
        out.push(Action::Open { url, label });
    }
    out
}

/// The actions a row offers as icon buttons, in the order they are shown, by
/// kind: a task opens its page, a branch copies its name — there is no page
/// for a branch worth leaving okena for, but its name is what you paste next.
/// A PR with a number chip offers its actions on that chip ([`pr_menu`]); one
/// without (registered, not yet looked up) keeps the buttons.
fn actions(asset: &SessionAsset) -> Vec<Action> {
    let link = |preferred: Option<&str>| link_of(asset, preferred);
    let mut out = Vec::new();
    match asset.kind {
        AgentAssetKind::PullRequest if pr_state(asset).is_some() => {}
        AgentAssetKind::PullRequest => {
            if let Some(url) = link(asset.pr.as_ref().map(|p| p.url.as_str())) {
                out.push(Action::Copy {
                    text: url.clone(),
                    label: "Copy link",
                    done: "Copied the pull request link",
                });
                out.push(Action::Open {
                    url,
                    label: "Open pull request",
                });
            }
        }
        AgentAssetKind::Branch => {
            if let Some(branch) = asset.branch.clone().filter(|b| !b.is_empty()) {
                out.push(Action::Copy {
                    text: branch,
                    label: "Copy branch name",
                    done: "Copied the branch name",
                });
            }
            if let Some(url) = link(None) {
                out.push(Action::Open {
                    url,
                    label: "Open branch",
                });
            }
        }
        AgentAssetKind::Task => {
            if let Some(url) = link(asset.task.as_ref().map(|t| t.url.as_str())) {
                out.push(Action::Copy {
                    text: url.clone(),
                    label: "Copy link",
                    done: "Copied the task link",
                });
                out.push(Action::Open {
                    url,
                    label: "Open task",
                });
            }
        }
        AgentAssetKind::Document | AgentAssetKind::Other => {
            if let Some(url) = link(None) {
                out.push(Action::Open {
                    url,
                    label: "Open link",
                });
            }
        }
    }
    out
}

/// A chip as a popover trigger (the CI chip, the PR number): a chip that
/// stays lit while its popover is open.
#[derive(IntoElement)]
struct ChipTrigger {
    label: String,
    color: u32,
    selected: bool,
}

impl Selectable for ChipTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl RenderOnce for ChipTrigger {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let hover = self.color;
        let selector = format!("asset-chip-{}", self.label);
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex_shrink_0()
            .cursor_pointer()
            .hover(move |s| s.bg(with_alpha(hover, 0.3)))
            .px(px(5.0))
            .py(px(1.0))
            .rounded(px(3.0))
            .bg(with_alpha(
                self.color,
                if self.selected { 0.3 } else { 0.15 },
            ))
            .text_size(ui_text_ms(cx))
            .text_color(rgb(self.color))
            .child(self.label)
    }
}

/// How much a readiness indicator asks of you.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Bad,
    Warn,
    Good,
    Muted,
}

/// The readiness indicators a PR row shows: only while the PR is open or a
/// draft. A merged or closed PR has nothing left in its way, and a stale
/// "conflicts" beside "merged" would say otherwise. When okena left readiness
/// out because the repo rejected it recently, the row says so, rather than
/// passing for a clean PR with no reviews.
#[cfg(test)]
fn pr_indicators(pr: &PrInfo) -> Vec<(String, Tone)> {
    pr_indicator_asks(pr)
        .into_iter()
        .map(|(label, tone, _)| (label, tone))
        .collect()
}

/// [`pr_indicators`], each with what its chip can ask the agent to do.
fn pr_indicator_asks(pr: &PrInfo) -> Vec<(String, Tone, Option<PrAsk>)> {
    match (&pr.state, &pr.readiness) {
        (PrState::Open | PrState::Draft, Some(readiness)) => readiness_items(readiness),
        (PrState::Open | PrState::Draft, None) if pr.readiness_unavailable => {
            vec![("readiness unavailable".to_string(), Tone::Muted, None)]
        }
        _ => Vec::new(),
    }
}

/// What stands between a PR and merging it, one compact label each, in the
/// order it is shown. A clean merge says nothing, since it is not in the way.
/// Mergeability GitHub has not worked out yet says so, rather than passing
/// for clean.
#[cfg(test)]
fn readiness_indicators(readiness: &PrReadiness) -> Vec<(String, Tone)> {
    readiness_items(readiness)
        .into_iter()
        .map(|(label, tone, _)| (label, tone))
        .collect()
}

/// [`readiness_indicators`], each with what its chip can ask the agent to do:
/// the obstacles the agent can remove. Waiting on a reviewer, GitHub or an
/// approval is not the agent's to fix, so those stay plain.
fn readiness_items(readiness: &PrReadiness) -> Vec<(String, Tone, Option<PrAsk>)> {
    let mut out = Vec::new();
    match readiness.merge_state {
        MergeState::Conflicting => {
            out.push(("conflicts".to_string(), Tone::Bad, Some(PrAsk::Conflict)))
        }
        MergeState::Behind => {
            out.push(("behind base".to_string(), Tone::Warn, Some(PrAsk::Behind)))
        }
        MergeState::Unknown => out.push(("mergeable unknown".to_string(), Tone::Muted, None)),
        MergeState::Clean => {}
    }
    match readiness.review_decision {
        Some(ReviewDecision::ChangesRequested) => out.push((
            "changes requested".to_string(),
            Tone::Warn,
            Some(PrAsk::Review),
        )),
        Some(ReviewDecision::Approved) => out.push(("approved".to_string(), Tone::Good, None)),
        Some(ReviewDecision::ReviewRequired) => {
            out.push(("review required".to_string(), Tone::Muted, None))
        }
        Some(ReviewDecision::Other) | None => {}
    }
    if readiness.unresolved_threads > 0 {
        let more = if readiness.threads_truncated { "+" } else { "" };
        out.push((
            format!("{}{more} unresolved", readiness.unresolved_threads),
            Tone::Warn,
            Some(PrAsk::Review),
        ));
    }
    out
}

/// Task, repo and — when the title does not already say it — branch. The link
/// only when there is no repo to name, as the only place it came from. Not
/// the kind: the row's icon already says it.
fn subtitle(asset: &SessionAsset, task_state: Option<&str>) -> String {
    let mut parts = Vec::new();
    parts.extend(task_caption(asset, task_state));
    parts.extend(asset.project.clone());
    if let Some(branch) = asset.branch.as_ref().filter(|b| **b != asset.title) {
        parts.push(branch.clone());
    }
    if asset.project.is_none()
        && let Some(url) = &asset.url
    {
        parts.push(url.clone());
    }
    parts.join(" · ")
}

/// How the row names the task an asset is about, ahead of the repo: its key,
/// and where it now stands on the provider once okena has heard. The state is
/// looked up by the caller, which has the app, so this stays plain.
fn task_caption(asset: &SessionAsset, state: Option<&str>) -> Option<String> {
    let task = asset.task.as_ref()?;
    Some(match state {
        Some(state) => format!("{} · {state}", task.display_key),
        None => task.display_key.clone(),
    })
}

/// "↑2 ↓1" against the base branch (`origin/<default>`), not the upstream, or
/// nothing when neither side has moved.
fn ahead_behind(ahead: Option<usize>, behind: Option<usize>) -> Option<String> {
    let parts: Vec<String> = [
        ahead.filter(|n| *n > 0).map(|n| format!("↑{n}")),
        behind.filter(|n| *n > 0).map(|n| format!("↓{n}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: the gpui glob would shadow `#[test]` with
    // `gpui::test`, which expands into itself forever.
    use super::{
        Action, PrAsk, Tone, actions, ahead_behind, ask_for, ci_ask, manual_brief, pr_indicators,
        pr_menu, readiness_indicators, readiness_items, subtitle,
    };
    use okena_core::api::{CiCheck, CiCheckSummary, CiStatus};
    use okena_core::api::{MergeState, PrInfo, PrReadiness, PrState, ReviewDecision};
    use okena_core::harness::AgentAssetKind;
    use okena_core::session_assets::DetectedState;
    use okena_core::session_assets::SessionAsset;

    fn asset(title: &str, branch: Option<&str>, project: Option<&str>) -> SessionAsset {
        SessionAsset {
            kind: AgentAssetKind::PullRequest,
            title: title.into(),
            url: Some("https://github.com/o/r/pull/1".into()),
            project: project.map(Into::into),
            branch: branch.map(Into::into),
            state: None,
            uncommitted: None,
            pr: None,
            ci: None,
            task: None,
            registered: true,
        }
    }

    fn readiness(
        merge_state: MergeState,
        review_decision: Option<ReviewDecision>,
        unresolved_threads: usize,
    ) -> PrReadiness {
        PrReadiness {
            merge_state,
            review_decision,
            unresolved_threads,
            threads_truncated: false,
        }
    }

    fn pr(state: PrState, readiness: PrReadiness) -> PrInfo {
        PrInfo {
            merge_queue: None,
            url: "https://github.com/o/r/pull/1".into(),
            state,
            number: 1,
            base: None,
            readiness: Some(readiness),
            readiness_unavailable: false,
        }
    }

    #[test]
    fn readiness_left_out_for_the_repo_says_so() {
        let mut open = pr(PrState::Open, readiness(MergeState::Clean, None, 0));
        open.readiness = None;
        assert!(
            pr_indicators(&open).is_empty(),
            "nothing said, nothing shown"
        );
        open.readiness_unavailable = true;
        assert_eq!(
            pr_indicators(&open),
            [("readiness unavailable".to_string(), Tone::Muted)]
        );
        open.state = PrState::Merged;
        assert!(pr_indicators(&open).is_empty());
    }

    #[test]
    fn a_merged_or_closed_pr_shows_no_readiness() {
        let stale = readiness(MergeState::Conflicting, None, 2);
        for state in [PrState::Merged, PrState::Closed] {
            assert!(pr_indicators(&pr(state, stale.clone())).is_empty());
        }
        assert_eq!(
            pr_indicators(&pr(PrState::Draft, stale)).len(),
            2,
            "a draft is still in progress"
        );
    }

    #[test]
    fn a_count_beyond_one_page_is_shown_as_a_floor() {
        let mut many = readiness(MergeState::Clean, None, 100);
        many.threads_truncated = true;
        assert_eq!(labels(&many), ["100+ unresolved"]);
    }

    #[test]
    fn a_review_decision_this_build_does_not_know_shows_nothing() {
        assert!(
            labels(&readiness(
                MergeState::Clean,
                Some(ReviewDecision::Other),
                0
            ))
            .is_empty()
        );
    }

    fn labels(r: &PrReadiness) -> Vec<String> {
        readiness_indicators(r)
            .into_iter()
            .map(|(l, _)| l)
            .collect()
    }

    #[test]
    fn a_conflicting_pr_says_so_first() {
        let indicators = readiness_indicators(&readiness(MergeState::Conflicting, None, 0));
        assert_eq!(indicators, [("conflicts".to_string(), Tone::Bad)]);
    }

    #[test]
    fn mergeability_still_being_computed_is_not_shown_as_clean() {
        assert_eq!(
            labels(&readiness(MergeState::Unknown, None, 0)),
            ["mergeable unknown"]
        );
        assert!(labels(&readiness(MergeState::Clean, None, 0)).is_empty());
    }

    #[test]
    fn unresolved_threads_are_a_count() {
        assert_eq!(
            labels(&readiness(MergeState::Clean, None, 2)),
            ["2 unresolved"]
        );
        assert_eq!(
            labels(&readiness(MergeState::Clean, None, 1)),
            ["1 unresolved"]
        );
    }

    #[test]
    fn every_obstacle_shows_in_order() {
        assert_eq!(
            labels(&readiness(
                MergeState::Behind,
                Some(ReviewDecision::ChangesRequested),
                3
            )),
            ["behind base", "changes requested", "3 unresolved"]
        );
        assert_eq!(
            readiness_indicators(&readiness(
                MergeState::Clean,
                Some(ReviewDecision::Approved),
                0
            )),
            [("approved".to_string(), Tone::Good)]
        );
    }

    #[test]
    fn a_task_is_named_ahead_of_the_repo() {
        let mut row = asset("Detect assets", None, Some("okena"));
        row.task = Some(okena_core::tasks::TaskRef {
            id: okena_core::tasks::TaskId::new("linear", "u1"),
            display_key: "QBL-374".into(),
            title: "t".into(),
            url: "http://x".into(),
            parent_id: None,
            parent_key: None,
        });
        assert_eq!(subtitle(&row, None), "QBL-374 · okena");
        // Once okena has heard where the task stands, it follows the key.
        assert_eq!(
            subtitle(&row, Some("In Progress")),
            "QBL-374 · In Progress · okena"
        );
    }

    #[test]
    fn a_state_without_a_task_says_nothing() {
        assert_eq!(
            subtitle(&asset("Detect assets", None, Some("okena")), Some("Done")),
            "okena"
        );
    }

    #[test]
    fn the_branch_is_named_only_when_the_title_does_not_already() {
        assert_eq!(
            subtitle(&asset("feat/x", Some("feat/x"), Some("okena")), None),
            "okena"
        );
        assert_eq!(
            subtitle(&asset("Detect assets", Some("feat/x"), Some("okena")), None),
            "okena · feat/x"
        );
    }

    #[test]
    fn the_link_stands_in_for_a_missing_repo() {
        assert_eq!(
            subtitle(&asset("Detect assets", None, None), None),
            "https://github.com/o/r/pull/1"
        );
    }

    #[test]
    fn ahead_behind_skips_sides_that_have_not_moved() {
        assert_eq!(ahead_behind(Some(2), Some(1)).as_deref(), Some("↑2 ↓1"));
        assert_eq!(ahead_behind(Some(0), Some(3)).as_deref(), Some("↓3"));
        assert_eq!(ahead_behind(Some(0), None), None);
    }

    #[test]
    fn a_pr_offers_its_page_and_its_link() {
        let row = asset("Detect assets", None, Some("okena"));
        assert_eq!(
            actions(&row),
            [
                Action::Copy {
                    text: "https://github.com/o/r/pull/1".into(),
                    label: "Copy link",
                    done: "Copied the pull request link",
                },
                Action::Open {
                    url: "https://github.com/o/r/pull/1".into(),
                    label: "Open pull request",
                },
            ]
        );
    }

    #[test]
    fn a_branch_copies_its_name_and_has_no_page_without_a_link() {
        let mut row = asset("feat/x", Some("feat/x"), Some("okena"));
        row.kind = AgentAssetKind::Branch;
        row.url = None;
        assert_eq!(
            actions(&row),
            [Action::Copy {
                text: "feat/x".into(),
                label: "Copy branch name",
                done: "Copied the branch name",
            }]
        );
    }

    #[test]
    fn a_task_opens_its_own_url_before_the_rows() {
        let mut row = asset("Fix it", None, None);
        row.kind = AgentAssetKind::Task;
        row.url = Some("https://example.com/other".into());
        row.task = Some(okena_core::tasks::TaskRef {
            id: okena_core::tasks::TaskId::new("linear", "u1"),
            display_key: "QBL-1".into(),
            title: "Fix it".into(),
            url: "https://linear.app/x/issue/QBL-1".into(),
            parent_id: None,
            parent_key: None,
        });
        assert!(actions(&row).contains(&Action::Open {
            url: "https://linear.app/x/issue/QBL-1".into(),
            label: "Open task",
        }));
    }

    #[test]
    fn nothing_to_open_offers_nothing() {
        let mut row = asset("Notes", None, None);
        row.kind = AgentAssetKind::Document;
        row.url = None;
        assert!(actions(&row).is_empty());
    }

    fn numbered_pr_row() -> SessionAsset {
        let mut row = asset("feat/widgets", Some("feat/widgets"), Some("widgets"));
        row.url = Some("https://github.com/acme/widgets/pull/4661".into());
        row.state = Some(DetectedState::PullRequest {
            number: 4661,
            state: PrState::Open,
        });
        row
    }

    #[test]
    fn a_numbered_pr_offers_its_actions_on_the_number_chip_not_as_buttons() {
        let row = numbered_pr_row();
        assert!(actions(&row).is_empty(), "no top-right buttons");
        assert_eq!(
            pr_menu(&row),
            [
                Action::Copy {
                    text: "#4661".into(),
                    label: "Copy PR number",
                    done: "Copied the pull request number",
                },
                Action::Copy {
                    text: "https://github.com/acme/widgets/pull/4661".into(),
                    label: "Copy link",
                    done: "Copied the pull request link",
                },
                Action::Open {
                    url: "https://github.com/acme/widgets/pull/4661".into(),
                    label: "Open on GitHub",
                },
            ]
        );
    }

    #[test]
    fn a_pr_menu_without_a_link_still_copies_the_number() {
        let mut row = numbered_pr_row();
        row.url = None;
        assert_eq!(
            pr_menu(&row),
            [Action::Copy {
                text: "#4661".into(),
                label: "Copy PR number",
                done: "Copied the pull request number",
            }]
        );
        // Not a PR on GitHub: the page is not named after it.
        row.url = Some("https://git.example.com/acme/widgets/merge_requests/7".into());
        assert!(pr_menu(&row).contains(&Action::Open {
            url: "https://git.example.com/acme/widgets/merge_requests/7".into(),
            label: "Open pull request",
        }));
    }

    #[test]
    fn rows_other_than_numbered_prs_have_no_number_menu() {
        let mut branch = asset("feat/x", Some("feat/x"), Some("okena"));
        branch.kind = AgentAssetKind::Branch;
        assert!(pr_menu(&branch).is_empty());
        assert!(!actions(&branch).is_empty(), "a branch keeps its buttons");
        // A registered PR okena has not looked up yet has no number chip, so
        // it keeps its buttons.
        assert!(pr_menu(&asset("Detect assets", None, None)).is_empty());
        assert_eq!(actions(&asset("Detect assets", None, None)).len(), 2);
    }

    fn asks(r: &PrReadiness) -> Vec<(String, Option<PrAsk>)> {
        readiness_items(r)
            .into_iter()
            .map(|(label, _, ask)| (label, ask))
            .collect()
    }

    #[test]
    fn only_obstacles_the_agent_can_remove_are_actions() {
        assert_eq!(
            asks(&readiness(
                MergeState::Conflicting,
                Some(ReviewDecision::ChangesRequested),
                2
            )),
            [
                ("conflicts".to_string(), Some(PrAsk::Conflict)),
                ("changes requested".to_string(), Some(PrAsk::Review)),
                ("2 unresolved".to_string(), Some(PrAsk::Review)),
            ]
        );
        assert_eq!(
            asks(&readiness(
                MergeState::Behind,
                Some(ReviewDecision::Approved),
                0
            )),
            [
                ("behind base".to_string(), Some(PrAsk::Behind)),
                ("approved".to_string(), None),
            ]
        );
        assert_eq!(
            asks(&readiness(
                MergeState::Unknown,
                Some(ReviewDecision::ReviewRequired),
                0
            )),
            [
                ("mergeable unknown".to_string(), None),
                ("review required".to_string(), None),
            ]
        );
    }

    fn widgets_pr(
        merge_state: MergeState,
        decision: Option<ReviewDecision>,
        threads: usize,
    ) -> PrInfo {
        let mut p = pr(PrState::Open, readiness(merge_state, decision, threads));
        p.number = 4661;
        p.url = "https://github.com/acme/widgets/pull/4661".into();
        p.base = Some("develop".into());
        p
    }

    /// Render `flow`'s built-in brief as the daemon would, then as the chip
    /// sends it.
    fn rendered(ask: &super::AgentAsk) -> String {
        use okena_knowledge::prompts::{Flow, builtin, render};
        let flow = Flow::from_id(ask.flow()).expect("a known flow");
        let vars: okena_knowledge::prompts::Vars = ask
            .vars
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        let out = render(builtin(flow), &vars);
        assert!(out.unknown.is_empty(), "unfilled: {:?}", out.unknown);
        manual_brief(&out.text)
    }

    #[test]
    fn the_review_ask_renders_the_loops_brief_with_the_count_and_link() {
        let ask = ask_for(PrAsk::Review, &widgets_pr(MergeState::Clean, None, 2), None);
        assert_eq!(
            ask.tooltip(),
            "Ask the agent to address the 2 unresolved review threads"
        );
        assert_eq!(
            ask.done(),
            "Asked the agent to address the 2 unresolved review threads"
        );
        let text = rendered(&ask);
        assert!(
            text.starts_with(
                "[okena] PR #4661 (https://github.com/acme/widgets/pull/4661) has 2 unresolved review thread(s).\n"
            ),
            "{text}"
        );
        assert!(text.contains("gh pr view 4661 --comments"), "{text}");

        let requested = ask_for(
            PrAsk::Review,
            &widgets_pr(MergeState::Clean, Some(ReviewDecision::ChangesRequested), 0),
            None,
        );
        assert_eq!(
            requested.tooltip(),
            "Ask the agent to address the requested changes"
        );
        assert!(
            rendered(&requested)
                .contains("has 0 unresolved review thread(s), and a reviewer requested changes."),
        );
    }

    #[test]
    fn the_conflict_and_behind_asks_name_the_base() {
        let p = widgets_pr(MergeState::Conflicting, None, 0);
        let conflict = ask_for(PrAsk::Conflict, &p, None);
        assert_eq!(
            conflict.tooltip(),
            "Ask the agent to resolve the conflicts with develop"
        );
        assert!(
            rendered(&conflict).starts_with(
                "[okena] PR #4661 (https://github.com/acme/widgets/pull/4661) conflicts with `develop`.\n\nMerge or rebase `develop` into this branch"
            ),
            "{}",
            rendered(&conflict)
        );
        let behind = ask_for(PrAsk::Behind, &p, None);
        assert_eq!(
            behind.tooltip(),
            "Ask the agent to bring develop into the branch"
        );
        assert!(rendered(&behind).contains("is behind `develop`"));

        let mut unknown_base = p.clone();
        unknown_base.base = None;
        assert_eq!(
            ask_for(PrAsk::Conflict, &unknown_base, None).vars["base"],
            "the base branch"
        );
    }

    fn check(name: &str, status: CiStatus) -> CiCheck {
        serde_json::from_value(serde_json::json!({ "name": name, "status": status })).unwrap()
    }

    #[test]
    fn a_failing_ci_offers_to_fix_its_failing_checks_only() {
        let summary = CiCheckSummary {
            status: CiStatus::Failure,
            passed: 1,
            failed: 2,
            pending: 0,
            total: 3,
            checks: vec![
                check("lint", CiStatus::Failure),
                check("build", CiStatus::Success),
                check("test (ubuntu)", CiStatus::Failure),
            ],
        };
        let p = widgets_pr(MergeState::Clean, None, 0);
        let ask = ci_ask(&summary, Some(&p)).expect("a failure is offered");
        assert_eq!(ask.vars["checks"], "- lint\n- test (ubuntu)");
        assert!(rendered(&ask).starts_with("[okena] CI failed on PR #4661"));
        assert_eq!(ask.tooltip(), "Ask the agent to fix the failing checks");

        let green = CiCheckSummary {
            status: CiStatus::Success,
            ..summary.clone()
        };
        assert!(ci_ask(&green, Some(&p)).is_none());
        assert!(ci_ask(&summary, None).is_none(), "no PR to name");
        let mut merged = p;
        merged.state = PrState::Merged;
        assert!(ci_ask(&summary, Some(&merged)).is_none());
    }

    #[test]
    fn an_override_without_the_loop_tag_is_sent_as_written() {
        assert_eq!(manual_brief("[okena loop] fix it"), "[okena] fix it");
        assert_eq!(manual_brief("Please fix it"), "Please fix it");
    }
}

#[cfg(test)]
mod gpui_tests {
    use super::{AgentAsk, AgentAsks, AssetRowOptions, PrAsk, render_asset_row_opts};
    use crate::theme::{AppTheme, GlobalTheme, ThemeMode};
    use gpui::{AppContext as _, Context, IntoElement, Modifiers, Render, TestAppContext, Window};
    use okena_core::api::{MergeState, PrInfo, PrReadiness, PrState};
    use okena_core::harness::AgentAssetKind;
    use okena_core::session_assets::{DetectedState, SessionAsset};
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Copy)]
    enum Mode {
        Plain,
        Stopped,
        Live,
    }

    struct Row {
        mode: Mode,
        sent: Rc<RefCell<Vec<AgentAsk>>>,
    }

    impl Render for Row {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let sent = self.sent.clone();
            let agent = match self.mode {
                Mode::Plain => AgentAsks::None,
                Mode::Stopped => AgentAsks::Stopped,
                Mode::Live => AgentAsks::Live(Rc::new(move |ask, _| sent.borrow_mut().push(ask))),
            };
            render_asset_row_opts(
                &pr_row(),
                0x202020,
                AssetRowOptions {
                    footer: None,
                    agent,
                },
                cx,
            )
        }
    }

    fn pr_row() -> SessionAsset {
        SessionAsset {
            kind: AgentAssetKind::PullRequest,
            title: "feat/widgets".into(),
            url: Some("https://github.com/acme/widgets/pull/4661".into()),
            project: Some("widgets".into()),
            branch: Some("feat/widgets".into()),
            state: Some(DetectedState::PullRequest {
                number: 4661,
                state: PrState::Open,
            }),
            uncommitted: None,
            pr: Some(PrInfo {
                url: "https://github.com/acme/widgets/pull/4661".into(),
                state: PrState::Open,
                number: 4661,
                base: Some("main".into()),
                readiness: Some(PrReadiness {
                    merge_state: MergeState::Conflicting,
                    review_decision: None,
                    unresolved_threads: 2,
                    threads_truncated: false,
                }),
                readiness_unavailable: false,
                merge_queue: None,
            }),
            ci: None,
            task: None,
            registered: true,
        }
    }

    fn open(
        mode: Mode,
        cx: &mut TestAppContext,
    ) -> (Rc<RefCell<Vec<AgentAsk>>>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            let theme = cx.new(|_| AppTheme::new(ThemeMode::Dark, true));
            cx.set_global(GlobalTheme(theme));
            cx.set_global(okena_ui::theme::GlobalThemeProvider(crate::theme::theme));
        });
        let sent = Rc::new(RefCell::new(Vec::new()));
        let for_row = sent.clone();
        let (_, vcx) = cx.add_window_view(move |_, _| Row {
            mode,
            sent: for_row,
        });
        vcx.run_until_parked();
        (sent, vcx)
    }

    #[gpui::test]
    fn clicking_unresolved_asks_the_live_agent_to_address_the_threads(cx: &mut TestAppContext) {
        let (sent, vcx) = open(Mode::Live, cx);
        let chip = vcx
            .debug_bounds("asset-ask-2 unresolved")
            .expect("the unresolved chip");
        vcx.simulate_click(chip.center(), Modifiers::default());
        vcx.run_until_parked();
        let conflict = vcx
            .debug_bounds("asset-ask-conflicts")
            .expect("the conflicts chip");
        vcx.simulate_click(conflict.center(), Modifiers::default());
        vcx.run_until_parked();

        let sent = sent.borrow();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].ask, PrAsk::Review);
        assert_eq!(sent[0].flow(), "loop-review");
        assert_eq!(sent[0].vars["count"], "2");
        assert_eq!(sent[0].vars["pr"], "PR #4661");
        assert_eq!(sent[1].ask, PrAsk::Conflict);
        assert_eq!(sent[1].vars["base"], "main");
    }

    #[gpui::test]
    fn a_stopped_agent_is_not_sent_anything(cx: &mut TestAppContext) {
        let (sent, vcx) = open(Mode::Stopped, cx);
        let chip = vcx
            .debug_bounds("asset-ask-2 unresolved")
            .expect("the chip, with a tooltip saying why");
        vcx.simulate_click(chip.center(), Modifiers::default());
        vcx.run_until_parked();
        assert!(sent.borrow().is_empty());
    }

    #[gpui::test]
    fn without_an_agent_the_chips_are_plain_and_the_number_is_a_menu(cx: &mut TestAppContext) {
        let (_, vcx) = open(Mode::Plain, cx);
        assert!(vcx.debug_bounds("asset-ask-2 unresolved").is_none());
        let number = vcx
            .debug_bounds("asset-chip-PR #4661")
            .expect("the number chip");
        vcx.simulate_click(number.center(), Modifiers::default());
        vcx.run_until_parked();
        let id = "asset-pr-https://github.com/acme/widgets/pull/4661-menu";
        assert!(vcx.debug_bounds(id).is_some(), "the menu opened");
    }
}
