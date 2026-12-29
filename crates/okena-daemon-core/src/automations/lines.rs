//! The person's lines (`okena_core::lines`): their edits, the first lines
//! made from the curator's areas, and the kept fleet map laid out on them.

use okena_automations::fleet::lay_on_lines;
use okena_core::lines::LineEdit;
use serde_json::Value;

use super::Engine;

impl Engine {
    /// Apply a person's edit and reply with the new book.
    pub(super) fn lines_edit(&mut self, edit: LineEdit) -> Result<Value, String> {
        self.seed_lines();
        self.state.factory.book.apply(edit)?;
        self.lay_kept_map();
        self.save();
        serde_json::to_value(&self.state.factory.book).map_err(|e| e.to_string())
    }

    /// Make the first lines from the map the curator published, once. Where
    /// it put the work becomes its proposals, so nothing falls off its area.
    pub(super) fn seed_lines(&mut self) {
        if !self.factory_on() {
            return;
        }
        let Some(map) = &mut self.state.fleet.map else {
            return;
        };
        let book = &mut self.state.factory.book;
        if !book.seed(&map.areas) {
            return;
        }
        book.proposals = lay_on_lines(map, book, self.state.fleet.snapshot.as_ref()).0;
        self.save();
    }

    /// Show an edit in the kept map at once, not only after the next sort.
    /// This is no sort: it settles proposals and makes no new ones.
    fn lay_kept_map(&mut self) {
        let Some(map) = &mut self.state.fleet.map else {
            return;
        };
        let book = &mut self.state.factory.book;
        let (open, _) = lay_on_lines(map, book, self.state.fleet.snapshot.as_ref());
        book.proposals
            .retain(|p| open.iter().any(|o| o.work == p.work && o.line == p.line));
    }
}

#[cfg(test)]
mod tests {
    use crate::automations::orchestrator::tests::engine;
    use okena_automations::AutomationsConfig;
    use okena_automations::state::AutomationsState;
    use okena_core::factory::{FactoryCall, FactoryState};
    use okena_core::lines::LineEdit;
    use serde_json::json;

    /// A state file from before there were lines, with a curator's map.
    fn old_state() -> AutomationsState {
        serde_json::from_value(json!({
            "reviewer_rotation": 2,
            "fleet": { "curator": "orch", "map": {
                "areas": [
                    { "id": "erp", "title": "ERP", "summary": "Accounting systems." },
                    { "id": "mobile", "title": "Mobile" },
                ],
                "topics": [{
                    "id": "lab", "area": "erp", "title": "ERP lab",
                    "summary": "A lab.", "state": "in_progress",
                    "links": [{ "kind": "change", "id": "add-lab" }],
                }],
                "published_at": 5,
            }},
        }))
        .expect("an old state file loads")
    }

    #[tokio::test]
    async fn an_old_state_gets_its_lines_from_the_map_once() {
        let (mut engine, _rx) = engine();
        engine.state = old_state();
        let config = AutomationsConfig::default();
        let get = engine.factory(&config, FactoryCall::Get).await.unwrap();
        let state: FactoryState = serde_json::from_value(get).unwrap();
        let titles: Vec<&str> = state.book.lines.iter().map(|l| l.title.as_str()).collect();
        assert_eq!(titles, ["ERP", "Mobile"]);
        assert!(state.book.pins.is_empty());
        assert_eq!(state.book.proposals[0].work, "change:add-lab");

        for id in ["erp", "mobile"] {
            let edit = LineEdit::Remove { id: id.into() };
            engine
                .factory(&config, FactoryCall::EditLines { edit })
                .await
                .unwrap();
        }
        // Kept through a restart, too.
        engine.state =
            serde_json::from_value(serde_json::to_value(&engine.state).unwrap()).unwrap();
        let get = engine.factory(&config, FactoryCall::Get).await.unwrap();
        assert_eq!(get["book"]["lines"], json!([]));
    }

    #[tokio::test]
    async fn moving_work_takes_its_old_pins_along_in_one_edit() {
        let (mut engine, _rx) = engine();
        engine.state = old_state();
        engine.seed_lines();
        let edit = |ids: &[&str], line: Option<&str>| -> LineEdit {
            serde_json::from_value(json!({ "edit": "place", "ids": ids, "line": line })).unwrap()
        };
        let area = |engine: &crate::automations::Engine| {
            engine.state.fleet.map.as_ref().unwrap().topics[0]
                .area
                .clone()
        };
        engine
            .lines_edit(edit(&["change:add-lab"], Some("erp")))
            .unwrap();
        // Moved as the topic it is on the factory, then known by its change.
        let ids = ["topic:lab", "change:add-lab"];
        let book = engine.lines_edit(edit(&ids, Some("mobile"))).unwrap();
        assert_eq!(book["pins"], json!({ "topic:lab": "mobile" }));
        assert_eq!(area(&engine), "mobile");
        let book = engine
            .lines_edit(edit(&["change:add-lab", "topic:lab"], Some("erp")))
            .unwrap();
        assert_eq!(book["pins"], json!({ "change:add-lab": "erp" }));
        assert_eq!(area(&engine), "erp", "the topic's own old pin is gone");
        let book = engine.lines_edit(edit(&ids, None)).unwrap();
        assert_eq!(book["pins"], json!({}));
    }

    #[tokio::test]
    async fn an_edit_shows_in_the_map_at_once() {
        let (mut engine, _rx) = engine();
        engine.state = old_state();
        let edit = LineEdit::Put {
            id: "erp".into(),
            title: "Accounting".into(),
            summary: String::new(),
            projects: vec![],
            changes: vec![],
            labels: vec![],
            tickets: vec![],
            words: vec![],
            repos: vec![],
        };
        let book = engine.lines_edit(edit).unwrap();
        assert_eq!(book["lines"][0]["title"], "Accounting");
        assert_eq!(book["proposals"][0]["line"], "erp", "still open");
        let area = |engine: &crate::automations::Engine| {
            let map = engine.state.fleet.map.clone().unwrap();
            (map.areas[0].title.clone(), map.topics[0].area.clone())
        };
        assert_eq!(area(&engine), ("Accounting".into(), "erp".into()));

        let pin = |line: Option<&str>| LineEdit::Pin {
            work: "change:add-lab".into(),
            line: line.map(Into::into),
        };
        let book = engine.lines_edit(pin(Some("mobile"))).unwrap();
        assert_eq!(book["proposals"], json!([]));
        assert_eq!(area(&engine).1, "mobile");
        // Taking the pin away is not the curator proposing the same line.
        let book = engine.lines_edit(pin(None)).unwrap();
        assert_eq!(book["proposals"], json!([]));

        assert!(
            engine
                .lines_edit(LineEdit::Remove { id: "gone".into() })
                .is_err()
        );
    }
}
