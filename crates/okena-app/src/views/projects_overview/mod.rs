//! The Projects overview: one card per repository, no terminals.
//!
//! In okena every worktree and every agent session is a project of its own,
//! so a grid of project columns shows one real repository many times over.
//! This page folds them back: a card per repository the window shows, leading
//! with what needs you, then its agents, worktrees and open pull requests.
//! Clicking a card opens the repository as focus mode does — its column with
//! its terminals — and clicking a worktree or agent row focuses that one.
//!
//! Hosted by the window, which keeps the search island under it and decides
//! when it shows (`views/window/render.rs`). Reads only the workspace mirror
//! the daemon keeps up to date, plus the GitHub login, asked of the local
//! daemon once, that tells your own pull requests apart.

mod model;
mod render;

pub use model::{CardMembers, card_members};

use crate::workspace::focus::FocusManager;
use crate::workspace::state::{WindowId, Workspace};
use gpui::*;
use okena_core::api::ActionRequest;
use okena_terminal::TerminalsRegistry;
use okena_transport::remote_action::RemoteActionClient;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

pub struct ProjectsOverview {
    workspace: Entity<Workspace>,
    focus_manager: Entity<FocusManager>,
    window_id: WindowId,
    /// Read for whether an agent session's terminal is running here.
    terminals: TerminalsRegistry,
    /// The account the local daemon's `gh` is logged in as, once it answered.
    login: Option<String>,
    login_asked: bool,
    /// The cards to show, by repository id, when the search island narrows
    /// them; `None` shows every card.
    filter: Option<HashSet<String>>,
    /// The page's size as last laid out, for how many columns of cards fit.
    bounds: Rc<RefCell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    _observe: Subscription,
}

impl ProjectsOverview {
    pub fn new(
        workspace: Entity<Workspace>,
        focus_manager: Entity<FocusManager>,
        window_id: WindowId,
        terminals: TerminalsRegistry,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            focus_manager,
            window_id,
            terminals,
            login: None,
            login_asked: false,
            filter: None,
            bounds: Rc::new(RefCell::new(Bounds::default())),
            scroll: ScrollHandle::new(),
            _observe: observe,
        }
    }

    /// Hand over the local daemon's client, and ask it once who `gh` is
    /// logged in as. Until it answers, or if it cannot, nothing is "yours"
    /// and the pull requests from this repository's branches lead instead.
    pub fn set_client(&mut self, client: RemoteActionClient, cx: &mut Context<Self>) {
        if self.login_asked {
            return;
        }
        self.login_asked = true;
        cx.spawn(async move |this, cx| {
            let answer = crate::blocking::unblock(move || {
                client.post_action(ActionRequest::PullRequestsMine)
            })
            .await;
            let login = answer.ok().flatten().and_then(|v| {
                v["login"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            });
            let _ = this.update(cx, |this, cx| {
                this.login = login;
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether the page still wants a client.
    pub fn wants_client(&self) -> bool {
        !self.login_asked
    }

    /// Show only the cards of these repositories, or every card with `None`.
    pub fn set_filter(&mut self, filter: Option<HashSet<String>>, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            cx.notify();
        }
    }

    /// Open a repository as focus mode does: it and its worktrees, in
    /// columns with their terminals.
    fn open_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        let window_id = self.window_id;
        self.focus_manager.update(cx, |fm, cx| {
            workspace.update(cx, |ws, cx| {
                ws.set_focused_project(fm, window_id, Some(project_id), cx);
            });
            cx.notify();
        });
        cx.notify();
    }

    /// Focus one worktree or agent session on its own.
    fn open_checkout(&mut self, project_id: String, cx: &mut Context<Self>) {
        crate::views::components::project_nav::focus_project(
            &self.workspace,
            &self.focus_manager,
            self.window_id,
            &project_id,
            cx,
        );
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: the gpui glob would shadow `#[test]` with
    // `gpui::test`, which expands into itself forever.
    use super::ProjectsOverview;
    use crate::theme::{AppTheme, GlobalTheme, ThemeMode};
    use crate::workspace::focus::FocusManager;
    use crate::workspace::state::{LayoutNode, ProjectData, WindowId, Workspace, WorkspaceData};
    use gpui::AppContext as _;
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
    use okena_terminal::TerminalsRegistry;

    fn project(json: serde_json::Value) -> ProjectData {
        serde_json::from_value(json).unwrap()
    }

    /// Two repositories; the first with a worktree and an agent session
    /// working in it, each with a terminal.
    fn data() -> WorkspaceData {
        let terminal = |id: &str| {
            let mut node = LayoutNode::new_terminal();
            if let LayoutNode::Terminal { terminal_id, .. } = &mut node {
                *terminal_id = Some(id.to_string());
            }
            Some(node)
        };
        let mut widgets = project(serde_json::json!({
            "id": "r1", "name": "widgets", "path": "/src/widgets", "worktree_ids": ["w1"],
        }));
        widgets.layout = terminal("t-r1");
        let mut gadgets = project(serde_json::json!({
            "id": "r2", "name": "gadgets", "path": "/src/gadgets",
        }));
        gadgets.layout = terminal("t-r2");
        let mut wt = project(serde_json::json!({
            "id": "w1", "name": "widgets-feat", "path": "/wt/w1",
            "worktree_info": {
                "parent_project_id": "r1",
                "worktree_path": "/wt/w1",
                "branch_name": "feat/a",
            },
        }));
        wt.layout = terminal("t-w1");
        let mut agent = project(serde_json::json!({
            "id": "s1", "name": "agent one", "path": "/wt/w1",
            "custom_session": "Tidy the widgets",
        }));
        agent.layout = terminal("t-s1");

        let mut data = WorkspaceData::empty();
        data.project_order = ["r1", "r2", "w1", "s1"].map(String::from).to_vec();
        data.projects = vec![widgets, gadgets, wt, agent];
        data
    }

    fn page(cx: &mut TestAppContext) -> (Entity<FocusManager>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            let theme = cx.new(|_| AppTheme::new(ThemeMode::Dark, true));
            cx.set_global(GlobalTheme(theme));
            cx.set_global(okena_ui::theme::GlobalThemeProvider(crate::theme::theme));
        });
        let workspace = cx.new(|_| Workspace::new(data()));
        let focus_manager = cx.new(|_| FocusManager::new());
        let terminals = TerminalsRegistry::default();
        let fm = focus_manager.clone();
        let (_page, vcx) = cx.add_window_view(move |_, cx| {
            ProjectsOverview::new(workspace, fm, WindowId::Main, terminals, cx)
        });
        vcx.simulate_resize(size(px(1000.0), px(800.0)));
        vcx.run_until_parked();
        // The column count follows the width the page was last laid out at,
        // one frame later; draw that frame.
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
        (focus_manager, vcx)
    }

    #[gpui::test]
    fn a_card_per_repository_and_no_terminals(cx: &mut TestAppContext) {
        let (_fm, vcx) = page(cx);
        assert!(vcx.debug_bounds("projects-overview").is_some());
        assert!(vcx.debug_bounds("project-card-r1").is_some());
        assert!(vcx.debug_bounds("project-card-r2").is_some());
        // The worktree and the session are rows on their repository's card,
        // not cards of their own.
        assert!(vcx.debug_bounds("project-card-w1").is_none());
        assert!(vcx.debug_bounds("project-card-s1").is_none());
        assert!(vcx.debug_bounds("project-card-worktree-w1").is_some());
        assert!(vcx.debug_bounds("project-card-agent-s1").is_some());
        // Nothing a project column draws: no start page, no info panel.
        assert!(vcx.debug_bounds("start-terminal-btn").is_none());
        assert!(vcx.debug_bounds("project-column-info").is_none());
    }

    #[gpui::test]
    fn clicking_a_card_focuses_its_project(cx: &mut TestAppContext) {
        let (fm, vcx) = page(cx);
        let card = vcx
            .debug_bounds("project-card-r2")
            .expect("the gadgets card");
        vcx.simulate_click(card.center(), Modifiers::default());
        vcx.run_until_parked();
        vcx.update(|_, cx| {
            let fm = fm.read(cx);
            assert_eq!(fm.focused_project_id().map(String::as_str), Some("r2"));
            assert!(
                !fm.is_focus_individual(),
                "the repository opens with its worktrees"
            );
        });
    }

    #[gpui::test]
    fn clicking_a_row_focuses_that_checkout_alone(cx: &mut TestAppContext) {
        let (fm, vcx) = page(cx);
        let row = vcx
            .debug_bounds("project-card-worktree-w1")
            .expect("the worktree row");
        vcx.simulate_click(row.center(), Modifiers::default());
        vcx.run_until_parked();
        vcx.update(|_, cx| {
            let fm = fm.read(cx);
            assert_eq!(fm.focused_project_id().map(String::as_str), Some("w1"));
            assert!(fm.is_focus_individual());
        });

        let row = vcx
            .debug_bounds("project-card-agent-s1")
            .expect("the agent row");
        vcx.simulate_click(row.center(), Modifiers::default());
        vcx.run_until_parked();
        vcx.update(|_, cx| {
            assert_eq!(
                fm.read(cx).focused_project_id().map(String::as_str),
                Some("s1")
            );
        });
    }
}
