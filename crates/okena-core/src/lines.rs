//! Lines: the lasting product areas a person sorts their work into (ERP,
//! Receivables, Internal tools).
//!
//! A person owns them: the name, the order, and the [`LineRules`] for what
//! belongs in each. The fleet curator only proposes a line for work the rules
//! miss. [`place`] says which line a piece of work is on. Pure; the daemon
//! keeps the [`LineBook`] in `automations_state.json`.

use crate::fleet::TopicKey;
use crate::fleet_map::{Area, TEXT_MAX, TITLE_MAX, check_id, check_text, is_unsorted};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What belongs in a line by itself. A match on any one entry is enough;
/// all compare without case.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LineRules {
    /// Task projects, by provider group id or by name.
    pub projects: Vec<String>,
    /// Words in an OpenSpec change's name, between its dashes.
    pub changes: Vec<String>,
    pub labels: Vec<String>,
    /// Tickets: a team's prefix (`NAC`) or one ticket's key.
    pub tickets: Vec<String>,
    /// Words or phrases in the title of a ticket or the name of an agent, for
    /// work with no spec.
    pub words: Vec<String>,
    /// Repositories, by name.
    pub repos: Vec<String>,
}

/// A line the curator thinks is missing, with the work it would hold.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LineIdea {
    pub line: Line,
    /// Id and title of each piece of work that would go on it.
    pub work: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    /// A short slug, kept for as long as the line exists.
    pub id: String,
    pub title: String,
    pub summary: String,
    pub rules: LineRules,
}

/// What the curator thinks a piece of work belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineProposal {
    /// The work, by [`TopicKey::id`].
    pub work: String,
    pub title: String,
    /// The line, by id.
    pub line: String,
}

/// Everything about lines that is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LineBook {
    /// In the person's order.
    pub lines: Vec<Line>,
    /// Work the person put on a line: work id to line id.
    pub pins: BTreeMap<String, String>,
    /// The curator's proposals nobody answered yet.
    pub proposals: Vec<LineProposal>,
    /// `(work, line)` the person said no to: never proposed again.
    pub rejected: BTreeSet<(String, String)>,
    /// Lines the curator suggests to add, nobody answered yet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ideas: Vec<LineIdea>,
    /// Ids of suggested lines the person said no to: never suggested again.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub dismissed: BTreeSet<String>,
    /// Lines were made once from the curator's areas.
    pub seeded: bool,
}

/// A person's edit of the book.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case")]
pub enum LineEdit {
    /// Add a line, or change the one with this id.
    Put {
        id: String,
        title: String,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        projects: Vec<String>,
        #[serde(default)]
        changes: Vec<String>,
        #[serde(default)]
        labels: Vec<String>,
        #[serde(default)]
        tickets: Vec<String>,
        #[serde(default)]
        words: Vec<String>,
        #[serde(default)]
        repos: Vec<String>,
    },
    Remove {
        id: String,
    },
    /// Move a line to this place in the order.
    Move {
        id: String,
        to: usize,
    },
    /// Put work on a line; `None` lets the rules decide again.
    Pin {
        work: String,
        line: Option<String>,
    },
    /// Put one piece of work on a line by every id it is known by, strongest
    /// first. The pin is kept under the first and taken off the others: an
    /// old one there would take the work back once it is known by that id.
    /// `None` lets the rules decide again.
    Place {
        ids: Vec<String>,
        line: Option<String>,
    },
    /// Answer a line the curator suggests: yes adds it with its work, no
    /// remembers the refusal.
    AnswerIdea {
        id: String,
        yes: bool,
    },
    /// Answer a proposal: yes pins it, no remembers the refusal.
    Answer {
        work: String,
        line: String,
        yes: bool,
    },
}

impl From<Line> for LineEdit {
    fn from(line: Line) -> Self {
        let rules = line.rules;
        LineEdit::Put {
            id: line.id,
            title: line.title,
            summary: line.summary,
            projects: rules.projects,
            changes: rules.changes,
            labels: rules.labels,
            tickets: rules.tickets,
            words: rules.words,
            repos: rules.repos,
        }
    }
}

impl LineBook {
    pub fn line(&self, id: &str) -> Option<&Line> {
        self.lines.iter().find(|l| l.id == id)
    }

    /// Apply a person's edit, or say why not and change nothing.
    pub fn apply(&mut self, edit: LineEdit) -> Result<(), String> {
        match edit {
            LineEdit::Put {
                id,
                title,
                summary,
                projects,
                changes,
                labels,
                tickets,
                words,
                repos,
            } => {
                check_id("line", &id)?;
                if is_unsorted(&id) {
                    return Err(format!("line id `{id}` is kept for work on no line"));
                }
                check_text("the line's title", &title, TITLE_MAX)?;
                if !summary.trim().is_empty() {
                    check_text("the line's summary", &summary, TEXT_MAX)?;
                }
                let at = self.lines.iter().position(|l| l.id == id);
                if at.is_none()
                    && let Some(other) = self.lines.iter().find(|l| l.id.eq_ignore_ascii_case(&id))
                {
                    return Err(format!("there is already a line `{}`", other.id));
                }
                let line = Line {
                    id,
                    title: title.trim().to_string(),
                    summary: summary.trim().to_string(),
                    rules: LineRules {
                        projects: entries(projects),
                        changes: entries(changes),
                        labels: entries(labels),
                        tickets: entries(tickets),
                        words: entries(words),
                        repos: entries(repos),
                    },
                };
                self.ideas.retain(|i| i.line.id != line.id);
                match at.and_then(|i| self.lines.get_mut(i)) {
                    Some(kept) => *kept = line,
                    None => self.lines.push(line),
                }
                // Lines of a person's own are never added to from a map,
                // also not after they removed them all.
                self.seeded = true;
            }
            LineEdit::Remove { id } => {
                let at = self.position(&id)?;
                self.lines.remove(at);
                self.pins.retain(|_, line| *line != id);
                self.proposals.retain(|p| p.line != id);
                self.seeded = true;
            }
            LineEdit::Move { id, to } => {
                let at = self.position(&id)?;
                let line = self.lines.remove(at);
                self.lines.insert(to.min(self.lines.len()), line);
            }
            LineEdit::Pin { work, line: None } => {
                self.pins.remove(&work);
            }
            LineEdit::Pin {
                work,
                line: Some(line),
            } => self.pin(work, line)?,
            LineEdit::Place { ids, line } => {
                if let Some(line) = &line {
                    let work = ids.first().cloned().unwrap_or_default();
                    self.pin(work, line.clone())?;
                    self.proposals.retain(|p| !ids.contains(&p.work));
                }
                let kept = usize::from(line.is_some());
                for id in ids.into_iter().skip(kept) {
                    if let Some(line) = &line {
                        self.rejected.remove(&(id.clone(), line.clone()));
                    }
                    self.pins.remove(&id);
                }
            }
            LineEdit::AnswerIdea { id, yes } => {
                let at = self
                    .ideas
                    .iter()
                    .position(|i| i.line.id == id)
                    .ok_or_else(|| format!("the line `{id}` is not suggested any more"))?;
                let idea = self.ideas.remove(at);
                if !yes {
                    self.dismissed.insert(id);
                    return Ok(());
                }
                if self.line(&id).is_none() {
                    self.lines.push(idea.line);
                }
                self.seeded = true;
                for (work, _) in idea.work {
                    // Placed by hand meanwhile: that stays.
                    if !self.pins.contains_key(&work) {
                        self.pin(work, id.clone())?;
                    }
                }
            }
            LineEdit::Answer {
                work,
                line,
                yes: true,
            } => self.pin(work, line)?,
            LineEdit::Answer {
                work,
                line,
                yes: false,
            } => {
                self.position(&line)?;
                self.proposals.retain(|p| p.work != work || p.line != line);
                self.rejected.insert((work, line));
            }
        }
        Ok(())
    }

    /// The person's word on `work`: it settles the proposal for it, and takes
    /// back an earlier no to the same line.
    fn pin(&mut self, work: String, line: String) -> Result<(), String> {
        if work.trim().is_empty() {
            return Err("no work was named to put on the line".into());
        }
        self.position(&line)?;
        self.proposals.retain(|p| p.work != work);
        self.rejected.remove(&(work.clone(), line.clone()));
        self.pins.insert(work, line);
        Ok(())
    }

    fn position(&self, id: &str) -> Result<usize, String> {
        self.lines
            .iter()
            .position(|l| l.id == id)
            .ok_or_else(|| format!("there is no line `{id}`"))
    }

    /// Make the first lines from the curator's areas, once: not when there
    /// are lines, or were. Whether it made any.
    pub fn seed(&mut self, areas: &[Area]) -> bool {
        if self.seeded || !self.lines.is_empty() {
            return false;
        }
        self.lines = areas
            .iter()
            .filter(|a| !is_unsorted(&a.id))
            .map(|a| Line {
                id: a.id.clone(),
                title: a.title.trim().to_string(),
                summary: a
                    .summary
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .chars()
                    .take(TEXT_MAX)
                    .collect(),
                rules: LineRules::default(),
            })
            .collect();
        self.seeded = !self.lines.is_empty();
        self.seeded
    }
}

/// A rule's entries as kept: trimmed, none empty, none twice.
fn entries(raw: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in raw {
        let entry = entry.trim();
        if !entry.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(entry)) {
            out.push(entry.to_string());
        }
    }
    out
}

/// What [`place`] needs to know of a piece of work.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkFacts {
    /// Its id, and any other id it was known by ([`TopicKey::id`]).
    pub ids: Vec<String>,
    /// Task project ids and names.
    pub projects: Vec<String>,
    pub change: Option<String>,
    pub labels: Vec<String>,
    /// Its tickets, by key.
    pub tickets: Vec<String>,
    /// What it is called: titles and names, for work with no spec.
    pub texts: Vec<String>,
    pub repo: Option<String>,
    /// The line of the session that started it.
    pub starter: Option<String>,
}

impl WorkFacts {
    pub fn of(key: &TopicKey) -> Self {
        Self {
            ids: vec![key.id()],
            ..Default::default()
        }
    }
}

/// Why work is on its line, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlacedBy {
    Pin,
    Rule,
    Starter,
    /// The curator proposes it; the person has not answered.
    Proposal,
}

/// The line `work` is on; `None` is Unsorted. A pin wins, then a rule
/// (project, change, ticket, label, word, repository, each over the lines in order), then
/// the starter's line, then an open proposal. A line that no longer exists
/// counts for nothing.
pub fn place<'a>(book: &'a LineBook, work: &WorkFacts) -> Option<(&'a Line, PlacedBy)> {
    let line = |id: &str| book.lines.iter().find(|l| l.id == id);
    if let Some(l) = work
        .ids
        .iter()
        .find_map(|w| book.pins.get(w))
        .and_then(|id| line(id))
    {
        return Some((l, PlacedBy::Pin));
    }
    let any = |rules: &[String], have: &[&str]| {
        rules
            .iter()
            .any(|r| have.iter().any(|h| h.eq_ignore_ascii_case(r.trim())))
    };
    let projects: Vec<&str> = work.projects.iter().map(String::as_str).collect();
    let words: Vec<&str> = work.change.iter().flat_map(|c| c.split('-')).collect();
    let labels: Vec<&str> = work.labels.iter().map(String::as_str).collect();
    let repo: Vec<&str> = work.repo.iter().map(String::as_str).collect();
    let by_rule = [
        book.lines
            .iter()
            .find(|l| any(&l.rules.projects, &projects)),
        book.lines.iter().find(|l| {
            any(&l.rules.changes, &words)
                || work
                    .change
                    .as_deref()
                    .is_some_and(|c| any(&l.rules.changes, &[c]))
        }),
        book.lines.iter().find(|l| {
            work.tickets
                .iter()
                .any(|key| l.rules.tickets.iter().any(|rule| is_ticket_of(key, rule)))
        }),
        book.lines.iter().find(|l| any(&l.rules.labels, &labels)),
        book.lines.iter().find(|l| {
            work.texts
                .iter()
                .any(|text| l.rules.words.iter().any(|words| says(text, words)))
        }),
        book.lines.iter().find(|l| any(&l.rules.repos, &repo)),
    ]
    .into_iter()
    .flatten()
    .next();
    if let Some(l) = by_rule {
        return Some((l, PlacedBy::Rule));
    }
    if let Some(l) = work.starter.as_deref().and_then(line) {
        return Some((l, PlacedBy::Starter));
    }
    book.proposals
        .iter()
        .find(|p| work.ids.contains(&p.work))
        .and_then(|p| line(&p.line))
        .map(|l| (l, PlacedBy::Proposal))
}

/// Whether the ticket `key` is the one `rule` names, or of its team.
fn is_ticket_of(key: &str, rule: &str) -> bool {
    let rule = rule.trim().trim_end_matches(['-', '*']);
    key.eq_ignore_ascii_case(rule)
        || key
            .rsplit_once('-')
            .is_some_and(|(team, _)| team.eq_ignore_ascii_case(rule))
}

/// Whether `text` has `words` in it, whole and in that order.
fn says(text: &str, words: &str) -> bool {
    let split = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let (text, words) = (split(text), split(words));
    !words.is_empty() && text.windows(words.len()).any(|w| w == words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> LineBook {
        let line = |id: &str, rules: LineRules| Line {
            id: id.into(),
            title: id.to_uppercase(),
            rules,
            ..Default::default()
        };
        LineBook {
            lines: vec![
                line(
                    "erp",
                    LineRules {
                        changes: vec!["erp".into(), "connectivity".into()],
                        ..Default::default()
                    },
                ),
                line(
                    "tools",
                    LineRules {
                        projects: vec!["Internal tools".into()],
                        repos: vec!["okena".into()],
                        ..Default::default()
                    },
                ),
            ],
            ..Default::default()
        }
    }

    fn placed(b: &LineBook, w: &WorkFacts) -> Option<(String, PlacedBy)> {
        place(b, w).map(|(l, by)| (l.id.clone(), by))
    }

    #[test]
    fn the_strongest_reason_wins() {
        let mut b = book();
        let mut w = WorkFacts {
            ids: vec!["change:add-erp-lab".into()],
            ..Default::default()
        };
        assert_eq!(placed(&b, &w), None);
        b.proposals.push(LineProposal {
            work: "change:add-erp-lab".into(),
            title: String::new(),
            line: "tools".into(),
        });
        assert_eq!(placed(&b, &w), Some(("tools".into(), PlacedBy::Proposal)));
        w.starter = Some("tools".into());
        assert_eq!(placed(&b, &w), Some(("tools".into(), PlacedBy::Starter)));
        w.repo = Some("Okena".into());
        w.change = Some("add-erp-lab".into());
        // The change's name says more than the repository it is built in.
        assert_eq!(placed(&b, &w), Some(("erp".into(), PlacedBy::Rule)));
        b.pins.insert("change:add-erp-lab".into(), "tools".into());
        assert_eq!(placed(&b, &w), Some(("tools".into(), PlacedBy::Pin)));
    }

    #[test]
    fn a_word_is_matched_whole_and_a_gone_line_holds_nothing() {
        let mut b = book();
        let mut w = WorkFacts {
            ids: vec!["w".into()],
            change: Some("fix-interpreter".into()),
            ..Default::default()
        };
        assert_eq!(placed(&b, &w), None);
        b.pins.insert("w".into(), "gone".into());
        w.change = Some("add-connectivity-foundations".into());
        assert_eq!(placed(&b, &w), Some(("erp".into(), PlacedBy::Rule)));
    }

    fn put(id: &str, title: &str) -> LineEdit {
        LineEdit::Put {
            id: id.into(),
            title: title.into(),
            summary: String::new(),
            projects: vec![],
            changes: vec![],
            labels: vec![],
            tickets: vec![],
            words: vec![],
            repos: vec![" okena ".into(), String::new(), "Okena".into()],
        }
    }

    fn ids(b: &LineBook) -> Vec<&str> {
        b.lines.iter().map(|l| l.id.as_str()).collect()
    }

    fn proposal(work: &str, line: &str) -> LineProposal {
        LineProposal {
            work: work.into(),
            title: work.into(),
            line: line.into(),
        }
    }

    #[test]
    fn put_adds_at_the_end_and_changes_in_place() {
        let mut b = book();
        b.apply(put("mobile", " Mobile ")).unwrap();
        assert_eq!(ids(&b), ["erp", "tools", "mobile"]);
        assert_eq!(b.lines[2].title, "Mobile");
        assert_eq!(b.lines[2].rules.repos, ["okena"]);
        b.apply(put("erp", "Accounting")).unwrap();
        assert_eq!(ids(&b), ["erp", "tools", "mobile"]);
        assert_eq!(b.lines[0].title, "Accounting");
    }

    #[test]
    fn a_bad_line_is_refused_and_changes_nothing() {
        let mut b = book();
        let before = b.clone();
        for bad in [
            put("two words", "T"),
            put("", "T"),
            put("ERP", "Same id in capitals"),
            put("unsorted", "T"),
            put("ok", "  "),
            put("ok", &"x".repeat(TITLE_MAX + 1)),
            LineEdit::Remove { id: "gone".into() },
            LineEdit::Move {
                id: "gone".into(),
                to: 0,
            },
            LineEdit::Pin {
                work: "w".into(),
                line: Some("gone".into()),
            },
            LineEdit::Answer {
                work: "w".into(),
                line: "gone".into(),
                yes: true,
            },
        ] {
            assert!(b.apply(bad.clone()).is_err(), "{bad:?}");
            assert_eq!(b, before, "{bad:?}");
        }
    }

    #[test]
    fn move_keeps_every_line_and_stops_at_the_end() {
        let mut b = book();
        let to = |id: &str, to| LineEdit::Move { id: id.into(), to };
        b.apply(to("tools", 0)).unwrap();
        assert_eq!(ids(&b), ["tools", "erp"]);
        b.apply(to("tools", 99)).unwrap();
        assert_eq!(ids(&b), ["erp", "tools"]);
    }

    #[test]
    fn remove_takes_the_lines_pins_and_proposals_with_it() {
        let mut b = book();
        b.pins.insert("a".into(), "erp".into());
        b.pins.insert("b".into(), "tools".into());
        b.proposals = vec![proposal("c", "erp"), proposal("d", "tools")];
        b.apply(LineEdit::Remove { id: "erp".into() }).unwrap();
        assert_eq!(ids(&b), ["tools"]);
        assert_eq!(b.pins.keys().collect::<Vec<_>>(), ["b"]);
        assert_eq!(b.proposals, [proposal("d", "tools")]);
    }

    #[test]
    fn an_answer_settles_the_proposal() {
        let mut b = book();
        b.proposals = vec![proposal("a", "erp"), proposal("b", "erp")];
        let answer = |work: &str, yes| LineEdit::Answer {
            work: work.into(),
            line: "erp".into(),
            yes,
        };
        b.apply(answer("a", true)).unwrap();
        b.apply(answer("b", false)).unwrap();
        assert!(b.proposals.is_empty());
        assert_eq!(b.pins.get("a").map(String::as_str), Some("erp"));
        assert!(!b.pins.contains_key("b"));
        assert!(b.rejected.contains(&("b".into(), "erp".into())));

        // Putting it there by hand is a change of mind.
        let pin = |line: Option<&str>| LineEdit::Pin {
            work: "b".into(),
            line: line.map(Into::into),
        };
        b.apply(pin(Some("erp"))).unwrap();
        assert!(b.rejected.is_empty());
        b.apply(pin(None)).unwrap();
        assert!(!b.pins.contains_key("b"));
    }

    #[test]
    fn placing_work_leaves_one_pin_whatever_it_was_pinned_by() {
        let mut b = book();
        let ids = |ids: &[&str]| -> Vec<String> { ids.iter().map(|i| i.to_string()).collect() };
        b.pins.insert("project:linear:p".into(), "erp".into());
        b.pins.insert("other".into(), "erp".into());
        b.proposals = vec![proposal("change:c", "erp"), proposal("d", "erp")];
        b.rejected.insert(("change:c".into(), "tools".into()));
        let work = ids(&["topic:t", "change:c", "project:linear:p"]);
        let place_on = |line: Option<&str>| LineEdit::Place {
            ids: work.clone(),
            line: line.map(Into::into),
        };
        let before = b.clone();
        assert!(b.apply(place_on(Some("gone"))).is_err());
        let nothing = LineEdit::Place {
            ids: vec![],
            line: Some("tools".into()),
        };
        assert!(b.apply(nothing).is_err());
        assert_eq!(b, before);

        b.apply(place_on(Some("tools"))).unwrap();
        assert_eq!(b.pins.keys().collect::<Vec<_>>(), ["other", "topic:t"]);
        assert_eq!(b.proposals, [proposal("d", "erp")]);
        assert!(b.rejected.is_empty());
        // It becomes a spec, whose change and project come first.
        let grown = WorkFacts {
            ids: ids(&["change:c", "project:linear:p", "topic:t"]),
            ..Default::default()
        };
        assert_eq!(placed(&b, &grown), Some(("tools".into(), PlacedBy::Pin)));

        b.apply(place_on(None)).unwrap();
        assert_eq!(b.pins.keys().collect::<Vec<_>>(), ["other"]);
    }

    #[test]
    fn lines_are_seeded_once_and_not_after_a_person_removed_them() {
        let area = |id: &str| Area {
            id: id.into(),
            title: id.to_uppercase(),
            summary: Some("What it is.".into()),
        };
        let mut b = LineBook::default();
        assert!(!b.seed(&[]), "no areas yet: wait for some");
        assert!(b.seed(&[area("erp"), area("unsorted"), area("mobile")]));
        assert_eq!(ids(&b), ["erp", "mobile"]);
        assert_eq!(b.lines[0].summary, "What it is.");
        assert!(b.pins.is_empty());
        for id in ["erp", "mobile"] {
            b.apply(LineEdit::Remove { id: id.into() }).unwrap();
        }
        assert!(!b.seed(&[area("erp")]));
        assert!(b.lines.is_empty());

        let mut own = LineBook::default();
        own.apply(put("mine", "Mine")).unwrap();
        own.apply(LineEdit::Remove { id: "mine".into() }).unwrap();
        assert!(!own.seed(&[area("erp")]));
    }

    #[test]
    fn a_ticket_goes_by_its_team_and_work_without_a_spec_by_its_words() {
        let mut b = book();
        b.lines[0].rules.tickets = vec!["NAC".into()];
        b.lines[1].rules.words = vec!["sentry".into(), "opening balance".into()];
        let work = |tickets: &[&str], texts: &[&str]| WorkFacts {
            tickets: tickets.iter().map(|t| t.to_string()).collect(),
            texts: texts.iter().map(|t| t.to_string()).collect(),
            ..Default::default()
        };
        let rule = |id: &str| Some((id.to_string(), PlacedBy::Rule));
        assert_eq!(placed(&b, &work(&["nac-12"], &[])), rule("erp"));
        assert_eq!(placed(&b, &work(&["NACX-12"], &[])), None);
        assert_eq!(
            placed(&b, &work(&[], &["Fix [Sentry] crash"])),
            rule("tools")
        );
        assert_eq!(
            placed(&b, &work(&[], &["QuickBooks Opening-balance"])),
            rule("tools")
        );
        assert_eq!(placed(&b, &work(&[], &["Balance opening"])), None);
    }

    #[test]
    fn a_suggested_line_is_added_with_its_work_or_never_suggested_again() {
        let idea = LineIdea {
            line: Line {
                id: "bugs".into(),
                title: "Small tickets".into(),
                ..Default::default()
            },
            work: vec![
                ("ticket:NAC-1".into(), "One".into()),
                ("ticket:NAC-2".into(), "Two".into()),
            ],
        };
        let mut b = book();
        b.ideas.push(idea.clone());
        b.pins.insert("ticket:NAC-2".into(), "erp".into());
        b.apply(LineEdit::AnswerIdea {
            id: "bugs".into(),
            yes: true,
        })
        .unwrap();
        assert!(b.line("bugs").is_some() && b.ideas.is_empty());
        assert_eq!(b.pins["ticket:NAC-1"], "bugs");
        assert_eq!(
            b.pins["ticket:NAC-2"], "erp",
            "what the person placed stays"
        );
        let mut b = book();
        b.ideas.push(idea);
        b.apply(LineEdit::AnswerIdea {
            id: "bugs".into(),
            yes: false,
        })
        .unwrap();
        assert!(b.line("bugs").is_none() && b.dismissed.contains("bugs"));
        assert!(
            b.apply(LineEdit::AnswerIdea {
                id: "bugs".into(),
                yes: true
            })
            .is_err()
        );
    }
}
