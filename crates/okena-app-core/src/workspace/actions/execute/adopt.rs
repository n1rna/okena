//! Taking over a conversation an agent had outside okena
//! (`AgentAdoptSession`): what an import from another tool does with an
//! in-flight agent.
//!
//! The session is made closed, with no pane and nothing started. Its stored
//! launch names the conversation the way okena's own launches do
//! (`--session-id <id>`), so `AgentReopen` resumes it like any closed session
//! (`agent_resume`). Starting it here would run a second agent on a
//! conversation the other tool may still have open.

use okena_core::tasks::TaskRef;
use okena_terminal::shell_config::ShellType;

use super::*;

/// What `AgentAdoptSession` carries.
pub(super) struct Adoption {
    pub name: String,
    pub root: String,
    pub conversation: String,
    pub project_ids: Vec<String>,
    pub agent_command: Option<String>,
    pub task: Option<TaskRef>,
}

pub(super) fn adopt(
    ws: &mut Workspace,
    window_id: WindowId,
    _focus_manager: &mut FocusManager,
    adoption: Adoption,
    settings: &AppSettings,
    cx: &mut impl WorkspaceCx,
) -> ActionResult {
    let Adoption {
        name,
        root,
        conversation,
        project_ids,
        agent_command,
        task,
    } = adoption;
    // The id ends up as an argument of the agent's command line.
    let conversation = conversation.trim().to_string();
    if uuid::Uuid::parse_str(&conversation).is_err() {
        return ActionResult::Err("the conversation id is not a UUID".into());
    }
    if !std::path::Path::new(&root).is_dir() {
        return ActionResult::Err(format!("working directory not found: {root}"));
    }
    for id in &project_ids {
        if ws.project(id).is_none() {
            return ActionResult::Err(format!("project not found: {id}"));
        }
    }
    let command = match super::agent_context::launch_command(settings, agent_command.as_deref()) {
        command if command.is_empty() => "claude".to_string(),
        command => command,
    };
    // One program: its options come from settings when it is resumed.
    let command = command
        .split_whitespace()
        .next()
        .unwrap_or("claude")
        .to_string();
    let launch = ShellType::Custom {
        path: command.clone(),
        args: vec!["--session-id".to_string(), conversation.clone()],
    };
    if !super::agent_resume::resumable(&launch, false)
        || super::agent_resume::program(&command) != "claude"
    {
        return ActionResult::Err(format!(
            "okena cannot resume a conversation of {command} by its id"
        ));
    }

    let holds = |p: &ProjectData| match &p.default_shell {
        Some(ShellType::Custom { args, .. }) => {
            super::agent_resume::session_id_of(args) == Some(conversation.as_str())
        }
        _ => false,
    };
    if let Some(existing) = ws.projects().iter().find(|p| holds(p)) {
        return ActionResult::Ok(Some(serde_json::json!({
            "project_id": existing.id,
            "existing": true,
        })));
    }

    let label = match name.trim() {
        "" => conversation.clone(),
        name => name.to_string(),
    };
    let session_id = match ws.add_project(
        label.clone(),
        root.clone(),
        // No pane: reopening gives the agent one.
        false,
        &settings.hooks,
        window_id,
        cx,
    ) {
        Ok(id) => id,
        Err(e) => return ActionResult::Err(format!("could not create the session: {e}")),
    };
    ws.place_in_space_of(&session_id, &project_ids);
    let now = super::tasks::now_millis();
    if let Some(p) = ws.data.projects.iter_mut().find(|p| p.id == session_id) {
        p.custom_session = Some(label);
        p.task_ref = task.clone();
        p.default_shell = Some(launch);
        p.layout = None;
        p.closed_at = Some(now);
    }
    if let Some(task) = task {
        for id in &project_ids {
            if let Some(p) = ws.data.projects.iter_mut().find(|p| &p.id == id)
                && p.worktree_info.is_some()
                && p.task_ref.is_none()
            {
                p.task_ref = Some(task.clone());
            }
        }
    }
    ws.notify_data(cx);
    ActionResult::Ok(Some(serde_json::json!({
        "project_id": session_id,
        "existing": false,
    })))
}

#[cfg(test)]
mod tests {
    use super::super::reconnect_shell_tests::{RecordingBackend, TestCx};
    use super::super::{ActionResult, AppSettings, execute_action};
    use crate::workspace::focus::FocusManager;
    use crate::workspace::state::{WindowId, Workspace, WorkspaceData};
    use okena_core::api::ActionRequest;
    use okena_terminal::TerminalsRegistry;
    use okena_terminal::shell_config::ShellType;
    use std::sync::Arc;

    const CONVERSATION: &str = "0b6c2f0e-5a57-4c0e-9d59-6f1f3a1f2a11";

    struct Daemon {
        ws: Workspace,
        fm: FocusManager,
        backend: RecordingBackend,
        terminals: TerminalsRegistry,
        settings: AppSettings,
    }

    impl Daemon {
        fn new(worktree: &str) -> Self {
            let data: WorkspaceData = serde_json::from_value(serde_json::json!({
                "version": 2,
                "projects": [
                    { "id": "repo", "name": "app", "path": "/p/app", "layout": null,
                      "worktree_ids": ["wt"] },
                    { "id": "wt", "name": "app (feat/x)", "path": worktree, "layout": null,
                      "worktree_info": {
                          "parent_project_id": "repo", "main_repo_path": "/p/app",
                          "worktree_path": worktree, "branch_name": "feat/x",
                      } },
                ],
                "project_order": ["repo", "wt"],
                "folders": [],
            }))
            .expect("workspace fixture");
            Self {
                ws: Workspace::new(data),
                fm: FocusManager::new(),
                backend: RecordingBackend::default(),
                terminals: Arc::new(Default::default()),
                settings: AppSettings::default(),
            }
        }

        fn run(&mut self, action: ActionRequest) -> ActionResult {
            execute_action(
                action,
                &mut self.ws,
                WindowId::Main,
                &mut self.fm,
                &self.backend,
                &self.terminals,
                &self.settings,
                &mut TestCx,
            )
        }

        fn adopt(&mut self, root: &str, conversation: &str, command: Option<&str>) -> ActionResult {
            self.run(ActionRequest::AgentAdoptSession {
                name: "ACME-7".into(),
                root: root.into(),
                conversation: conversation.into(),
                project_ids: vec!["wt".into()],
                agent_command: command.map(str::to_string),
                task: serde_json::from_value(serde_json::json!({
                    "id": { "provider": "linear", "external_id": "u7" },
                    "display_key": "ACME-7", "title": "", "url": "https://example.com/ACME-7",
                }))
                .expect("task ref"),
            })
        }
    }

    fn payload(result: ActionResult) -> serde_json::Value {
        match result {
            ActionResult::Ok(Some(value)) => value,
            ActionResult::Ok(None) => panic!("no payload"),
            ActionResult::Err(e) => panic!("expected success, got: {e}"),
        }
    }

    #[test]
    fn an_adopted_conversation_is_a_closed_session_that_reopens_by_its_id() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_string_lossy().into_owned();
        let mut d = Daemon::new(&root);

        let reply = payload(d.adopt(&root, CONVERSATION, None));
        assert_eq!(reply["existing"], false);
        let id = reply["project_id"].as_str().expect("id").to_string();

        // Nothing was started.
        assert!(d.backend.created_shells.lock().unwrap().is_empty());
        let session = d.ws.project(&id).expect("session").clone();
        assert!(session.closed_at.is_some());
        assert!(session.layout.is_none());
        assert!(session.is_any_agent_session());
        assert_eq!(session.path, root);
        assert_eq!(
            session.task_ref.as_ref().map(|t| t.display_key.as_str()),
            Some("ACME-7")
        );
        // The worktree it was held in is labelled by the task too.
        assert_eq!(
            d.ws.project("wt")
                .and_then(|p| p.task_ref.as_ref())
                .map(|t| t.display_key.as_str()),
            Some("ACME-7")
        );

        // Reopening resumes that conversation.
        let reopened = d.run(ActionRequest::AgentReopen {
            project_id: id.clone(),
            fresh: false,
        });
        assert!(matches!(reopened, ActionResult::Ok(_)));
        let spawned = d
            .backend
            .created_shells
            .lock()
            .unwrap()
            .last()
            .cloned()
            .flatten();
        match spawned {
            Some(ShellType::Custom { path, args }) => {
                assert_eq!(path, "claude");
                assert_eq!(
                    args[..2],
                    ["--resume".to_string(), CONVERSATION.to_string()]
                );
            }
            other => panic!("expected the resume command, got {other:?}"),
        }
        assert!(d.ws.project(&id).expect("session").closed_at.is_none());
    }

    #[test]
    fn adopting_twice_keeps_one_session() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_string_lossy().into_owned();
        let mut d = Daemon::new(&root);
        let first = payload(d.adopt(&root, CONVERSATION, None));
        let again = payload(d.adopt(&root, CONVERSATION, None));
        assert_eq!(again["existing"], true);
        assert_eq!(again["project_id"], first["project_id"]);
        assert_eq!(d.ws.projects().len(), 3);
    }

    #[test]
    fn what_cannot_be_resumed_by_id_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_string_lossy().into_owned();
        let mut d = Daemon::new(&root);
        let refused = |result: ActionResult| match result {
            ActionResult::Err(e) => e,
            ActionResult::Ok(_) => panic!("expected a refusal"),
        };
        assert!(refused(d.adopt(&root, "--dangerously-skip-permissions", None)).contains("UUID"));
        assert!(refused(d.adopt(&root, CONVERSATION, Some("codex"))).contains("codex"));
        assert!(refused(d.adopt("/nowhere/at/all", CONVERSATION, None)).contains("not found"));
        assert_eq!(d.ws.projects().len(), 2);
    }
}
