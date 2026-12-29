//! The fleet curator's I/O (`docs/reference/fleet.md`): the desktop's asks
//! (`FleetSort`), the map it reads (`FleetMapGet`), and the curator's own
//! tools (`FleetCuratorTool`: `okena_fleet_snapshot`, `okena_fleet_publish`).
//!
//! The curator is a session like the orchestrator: started here with the
//! `fleet-curator` brief, remembered in `automations_state.json`, resumed
//! when its agent stopped, replaced when it was closed. An ask is told to it
//! through the `fleet-sort` partial once its agent is idle: at once when it
//! is, else on a later minute.
//!
//! Once the person has lines (`okena_core::lines`), those are the map's
//! areas: what the curator publishes is laid out on them, and where it puts
//! work by its own judgement is kept as a proposal.

use okena_automations::AutomationsConfig;
use okena_automations::fleet::{check_lines, check_new_lines, lay_on_lines, take_ideas};
use okena_core::agent_activity::AgentActivity;
use okena_core::fleet_map::{FleetMap, FleetSnapshot};
use serde_json::{Value, json};

use super::{Engine, now_secs};

impl Engine {
    /// The desktop asks for `snapshot` to be sorted.
    pub async fn fleet_sort(
        &mut self,
        config: &AutomationsConfig,
        snapshot: FleetSnapshot,
    ) -> Result<Value, String> {
        if !config.fleet_curator.enabled {
            return Err("the fleet curator is turned off \
                 (automations.fleet_curator.enabled)"
                .into());
        }
        let now = now_secs();
        let reason = self.state.fleet.ask(snapshot, now);
        let (curator, started) = match self.fleet_curator_open(config).await {
            Ok(open) => open,
            Err(e) => {
                // Nothing will tell it: do not leave the ask hanging.
                self.state.fleet.pending = None;
                self.save();
                return Err(e);
            }
        };
        if started {
            // Its brief makes the first sort; nothing to tell it.
            self.state.fleet.pending = None;
            self.state.fleet.told_at = Some(now);
        }
        let told = !started && self.deliver_fleet().await;
        self.save();
        Ok(json!({ "curator": curator, "started": started, "told": told, "reason": reason }))
    }

    /// The curator's session: the open one (its agent resumed if it had
    /// stopped), else a new one. `(id, started)`.
    async fn fleet_curator_open(
        &mut self,
        config: &AutomationsConfig,
    ) -> Result<(String, bool), String> {
        let fc = &config.fleet_curator;
        if let Some(id) = self.state.fleet.curator.clone() {
            let open = self
                .workspace
                .lock()
                .project(&id)
                .filter(|p| p.closed_at.is_none())
                .cloned();
            if let Some(project) = open {
                if self.activity_of(&project) == Some(AgentActivity::Stopped) {
                    self.action(json!({ "action": "agent_restart", "project_id": id }))
                        .await?;
                }
                return Ok((id, false));
            }
        }
        let (home_id, home_path) = self.standing_project(&fc.project, "fleet curator")?;
        let mut start = json!({
            "action": "agent_start_session",
            "goal": "",
            "brief": "fleet_curator",
            "name": "Fleet curator",
            "root": home_path,
            "project_ids": [home_id],
            "purpose": { "kind": "fleet_curator" },
        });
        start["agent_command"] = self.agent_command(fc.agent_command.as_deref()).into();
        if let Some(model) = fc.model.as_deref().filter(|m| !m.trim().is_empty()) {
            start["model"] = model.into();
        }
        let started = self.action(start).await?;
        let id = started
            .as_ref()
            .and_then(|v| v["project_id"].as_str())
            .ok_or("the curator's session started without an id")?
            .to_string();
        self.state.fleet.curator = Some(id.clone());
        Ok((id, true))
    }

    /// Tell the curator to sort, when an ask waits and its agent is idle.
    /// Whether it was told.
    pub async fn deliver_fleet(&mut self) -> bool {
        let Some(curator) = self.state.fleet.curator.clone() else {
            return false;
        };
        if self.state.fleet.pending.is_none() {
            return false;
        }
        let live = self.live(std::slice::from_ref(&curator));
        let Some(live) = live.first() else {
            // Closed: the next ask starts a new one.
            return false;
        };
        let Some(reason) = self.state.fleet.take_pending(live.idle, now_secs()) else {
            return false;
        };
        self.save();
        let vars = okena_knowledge::prompts::Vars::from([("reason", reason)]);
        let text = self.render_text("{>fleet-sort}", &vars);
        match self
            .action(json!({
                "action": "agent_send_instruction",
                "project_id": curator,
                "text": text,
            }))
            .await
        {
            Ok(_) => true,
            Err(e) => {
                log::warn!("[fleet] could not tell the curator to sort: {e}");
                false
            }
        }
    }

    /// The map and how the curator is doing, for the Fleet view.
    pub fn fleet_map_get(&self, config: &AutomationsConfig) -> Value {
        let fleet = &self.state.fleet;
        let curator = fleet.curator.as_ref().and_then(|id| {
            let project = self.workspace.lock().project(id).cloned()?;
            (project.closed_at.is_none()).then(|| {
                json!({
                    "id": project.id,
                    "activity": self.activity_of(&project),
                })
            })
        });
        json!({
            "enabled": config.fleet_curator.enabled,
            "min_minutes": config.fleet_curator.min_minutes,
            "map": fleet.map,
            "fingerprint": fleet.fingerprint,
            "asked_at": fleet.asked_at,
            "sorting": fleet.sorting() && curator.is_some(),
            "curator": curator,
        })
    }

    /// A tool call from the agent in `terminal_id`: the curator's only.
    pub fn fleet_curator_tool(
        &mut self,
        terminal_id: &str,
        tool: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let caller = self.session_of_terminal(terminal_id);
        if caller.is_none() || caller != self.state.fleet.curator {
            return Err(
                "only the fleet curator keeps the fleet map; this session is not it".into(),
            );
        }
        let tool = tool.trim();
        match tool.strip_prefix("okena_").unwrap_or(tool) {
            "fleet_snapshot" => {
                self.seed_lines();
                let book = &self.state.factory.book;
                let rejected: Vec<Value> = book
                    .rejected
                    .iter()
                    .map(|(work, line)| json!({ "work": work, "line": line }))
                    .collect();
                Ok(json!({
                    "snapshot": self.state.fleet.snapshot,
                    "map": self.state.fleet.map,
                    "reason": self.state.fleet.pending,
                    "lines": book.lines,
                    "suggested_lines": book.ideas,
                    "dismissed_lines": book.dismissed,
                    "rejected": rejected,
                }))
            }
            "fleet_publish" => {
                let raw = args.get("map").cloned().unwrap_or_else(|| args.clone());
                let mut map: FleetMap = serde_json::from_value(raw)
                    .map_err(|e| format!("the map does not read: {e}"))?;
                self.seed_lines();
                let lined = !self.state.factory.book.lines.is_empty();
                if lined {
                    check_new_lines(&map.new_lines)?;
                    check_lines(&map, &self.state.factory.book)?;
                } else {
                    // The areas become the lines: there is none to add.
                    map.new_lines.clear();
                }
                // A session gone since (a topic left to finish keeps its
                // place, not its agents) is dropped, not an error.
                let mut dropped: Vec<String> = Vec::new();
                if let Some(snapshot) = &self.state.fleet.snapshot {
                    for topic in &mut map.topics {
                        topic.sessions.retain(|id| {
                            let known = snapshot.sessions.iter().any(|s| &s.id == id);
                            if !known {
                                dropped.push(id.clone());
                            }
                            known
                        });
                    }
                }
                let ideas = take_ideas(
                    &mut map,
                    &self.state.factory.book,
                    self.state.fleet.snapshot.as_ref(),
                );
                let (proposals, moved) = lay_on_lines(
                    &mut map,
                    &self.state.factory.book,
                    self.state.fleet.snapshot.as_ref(),
                );
                if lined {
                    map.validate_content()?;
                    self.state.factory.book.proposals = proposals;
                    self.state.factory.book.ideas = ideas;
                } else {
                    map.validate()?;
                }
                map.published_at = (now_secs() as u64) * 1000;
                let (areas, topics) = (map.areas.len(), map.topics.len());
                self.state.fleet.map = Some(map);
                // The first map there is gives the first lines.
                self.seed_lines();
                self.save();
                Ok(json!({
                    "published": true,
                    "areas": areas,
                    "topics": topics,
                    "dropped": dropped,
                    "moved": moved,
                }))
            }
            other => Err(format!("unknown fleet tool `{other}`")),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::automations::orchestrator::tests::{answer_all, engine};
    use okena_core::fleet_map::{FleetSnapshot, SnapshotSession};
    use okena_core::lines::LineEdit;
    use serde_json::json;

    fn snapshot(ids: &[&str]) -> FleetSnapshot {
        FleetSnapshot {
            space: "Work".into(),
            sessions: ids
                .iter()
                .map(|id| SnapshotSession {
                    id: id.to_string(),
                    name: id.to_string(),
                    machine: "mac".into(),
                    ..Default::default()
                })
                .collect(),
            runs: Vec::new(),
            taken_at: 0,
        }
    }

    fn map(sessions: &[&str]) -> serde_json::Value {
        json!({
            "headline": "All quiet.",
            "areas": [{ "id": "harness", "title": "Harness" }],
            "topics": [{
                "id": "fleet", "area": "harness", "title": "Fleet view",
                "summary": "A canvas of all work.", "state": "to_finish",
                "sessions": sessions,
            }],
        })
    }

    #[tokio::test]
    async fn only_the_curator_reads_the_snapshot_and_publishes() {
        let (mut engine, rx) = engine();
        let _sent = answer_all(rx);
        engine.state.fleet.curator = Some("orch".into());
        engine.state.fleet.ask(snapshot(&["worker"]), 100);

        let e = engine
            .fleet_curator_tool(
                "t-worker",
                "okena_fleet_publish",
                &json!({ "map": map(&[]) }),
            )
            .unwrap_err();
        assert!(e.contains("only the fleet curator"), "{e}");
        assert!(engine.state.fleet.map.is_none());

        let out = engine
            .fleet_curator_tool("t-orch", "okena_fleet_snapshot", &json!({}))
            .unwrap();
        assert_eq!(out["snapshot"]["sessions"][0]["id"], "worker");

        // A session closed since stays out of the map; the rest is kept.
        let out = engine
            .fleet_curator_tool(
                "t-orch",
                "okena_fleet_publish",
                &json!({ "map": map(&["worker", "gone"]) }),
            )
            .unwrap();
        assert_eq!(out["dropped"], json!(["gone"]));
        let kept = engine.state.fleet.map.as_ref().unwrap();
        assert_eq!(kept.topics[0].sessions, ["worker"]);
        assert!(kept.published_at > 0);

        // A map that does not hold together is refused whole.
        let mut bad = map(&[]);
        bad["topics"][0]["area"] = json!("nowhere");
        assert!(
            engine
                .fleet_curator_tool("t-orch", "okena_fleet_publish", &json!({ "map": bad }))
                .is_err()
        );
        assert_eq!(
            engine.state.fleet.map.as_ref().unwrap().headline.as_deref(),
            Some("All quiet.")
        );
    }

    #[tokio::test]
    async fn the_curator_sorts_onto_the_persons_lines() {
        let (mut engine, _rx) = engine();
        engine.state.fleet.curator = Some("orch".into());
        engine.state.fleet.ask(snapshot(&["worker"]), 100);
        let publish = |engine: &mut crate::automations::Engine, map: serde_json::Value| {
            engine.fleet_curator_tool("t-orch", "okena_fleet_publish", &map)
        };
        // The first map gives the first lines, and what is on them stays a
        // proposal.
        publish(&mut engine, map(&["worker"])).unwrap();
        let read = engine
            .fleet_curator_tool("t-orch", "okena_fleet_snapshot", &json!({}))
            .unwrap();
        assert_eq!(read["lines"][0]["id"], "harness");
        assert_eq!(
            engine.state.factory.book.proposals[0].work, "topic:fleet",
            "{:?}",
            engine.state.factory.book
        );

        // It cannot rename the line, and an area of its own is refused.
        let mut renamed = map(&["worker"]);
        renamed["areas"][0]["title"] = json!("Mine now");
        publish(&mut engine, renamed.clone()).unwrap();
        assert_eq!(
            engine.state.fleet.map.as_ref().unwrap().areas[0].title,
            "Harness"
        );
        renamed["areas"][0]["id"] = json!("new");
        renamed["topics"][0]["area"] = json!("new");
        let e = publish(&mut engine, renamed).unwrap_err();
        assert!(
            e.contains("`fleet` in `new`") && e.contains("`harness`"),
            "{e}"
        );
        assert_eq!(engine.state.factory.book.proposals.len(), 1);

        // A no holds on the next sort, and the curator is told of it.
        engine
            .lines_edit(LineEdit::Answer {
                work: "topic:fleet".into(),
                line: "harness".into(),
                yes: false,
            })
            .unwrap();
        let out = publish(&mut engine, map(&["worker"])).unwrap();
        assert_eq!(out["moved"], json!(["fleet"]));
        assert!(engine.state.factory.book.proposals.is_empty());
        assert_eq!(
            engine.state.fleet.map.as_ref().unwrap().topics[0].area,
            "unsorted"
        );
        let read = engine
            .fleet_curator_tool("t-orch", "okena_fleet_snapshot", &json!({}))
            .unwrap();
        assert_eq!(
            read["rejected"],
            json!([{ "work": "topic:fleet", "line": "harness" }])
        );
    }
}
