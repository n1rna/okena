//! The factory floor: a space's work as lines with their specs, and beside
//! them the **threads**: the open agent sessions that are not part of a spec.
//!
//! A **spec** is work with an OpenSpec change or a project run. A run and the
//! change it builds are one spec, however many sessions are on it: its owner,
//! its builder, their workers. [`crate::lines::place`] says which line each is
//! on; what it does not place is Unsorted. Every other topic of the fleet is
//! **loose work**, placed the same way: a thread is on the line of its topic.
//!
//! Pure: [`build`] reads what the fleet view already collects. The stage and
//! the parts of a spec with a run are [`crate::spec_board`]'s.
//! See `docs/reference/fleet.md`.

use crate::agent_activity::AgentActivity;
use crate::agent_studio::Urgency;
use crate::factory::{FactoryState, PartDelivery, Revision, RevisionStatus};
use crate::fleet::{
    Activity, FleetInput, FleetSession, Heat, Topic, TopicKey, assemble, heat_of, same_session,
    starters, with_map,
};
use crate::fleet_map::{FleetMap, MapTopic, TopicLink, TopicState};
use crate::lines::{Line, LineBook, PlacedBy, WorkFacts, place};
use crate::project_run::{ClosePhase, ProjectRun, QaPhase, RunStatus, TicketRole};
use crate::project_studio::{ProjectStudioInput, SessionFacts};
use crate::spec_board::{self, SpecBoard, Stage, Standing, stage_of};
use crate::spec_work::SpecLink;
use crate::work_facts::{
    RunSource, SessionSource, WorkSource, facts, in_order, project_change, topic_change,
    topic_project,
};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

/// The most cards that say what needs you: past a handful it is a list.
pub const NEEDS_SHOWN: usize = 4;

/// What [`build`] reads.
pub struct FloorInput<'a> {
    pub fleet: &'a FleetInput,
    /// The curator's map, when it has published one and is on.
    pub map: Option<&'a FleetMap>,
    pub book: &'a LineBook,
    /// The project runs of the space, each with its machine.
    pub runs: &'a [(String, ProjectRun)],
    /// The spec owners and revisions of the space, by machine.
    pub factories: &'a [(String, FactoryState)],
    /// What each session says of the change it is on, by session id.
    pub links: &'a HashMap<String, SpecLink>,
    /// Tickets' labels, by ticket key.
    pub labels: &'a HashMap<String, Vec<String>>,
}

/// How a piece of work stands: what its colour says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mood {
    NeedsYou,
    Failed,
    Running,
    #[default]
    Quiet,
    Done,
}

/// How soon a need wants an answer, soonest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NeedRank {
    /// An agent stands still until it is answered.
    Blocking,
    /// Something failed, or a merge or a build is held for you.
    Failing,
    /// A proposed revision: nothing is sent before you agree.
    Revision,
    /// Finished work to look at.
    Review,
}

/// What a need's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeedAction {
    /// Open this session's terminal.
    Session(String),
    /// Open this revision, to answer it.
    Revision(RevisionRef),
    /// Open the work itself.
    Open,
}

/// A revision and the machine that keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionRef {
    /// The machine, by connection id.
    pub machine: String,
    pub id: String,
}

/// What one spec asks of you.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Need {
    pub rank: NeedRank,
    /// In a word or two, for a pill: `Asks you`.
    pub word: String,
    /// What is asked, in a sentence.
    pub text: String,
    pub button: &'static str,
    pub action: NeedAction,
}

/// Which line a piece of work is on, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    /// The id to pin the work by.
    pub work: String,
    /// Every id it is known by, `work` first ([`TopicKey::id`]).
    pub ids: Vec<String>,
    pub by: Option<PlacedBy>,
}

/// A row under a spec: who is on it, and how its parts and tests stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleKind {
    Owner,
    /// The agent that writes a spec nobody owns yet.
    Shaper,
    Builder,
    Parts,
    Qa,
    Revision,
}

impl RoleKind {
    pub const fn label(self) -> &'static str {
        match self {
            RoleKind::Owner => "Spec owner",
            RoleKind::Shaper => "Shaping agent",
            RoleKind::Builder => "Builder",
            RoleKind::Parts => "Parts",
            RoleKind::Qa => "QA",
            RoleKind::Revision => "Revision",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub kind: RoleKind,
    pub detail: String,
    pub right: String,
    pub mood: Mood,
    /// Its session, while it is open.
    pub session: Option<String>,
}

/// The task manager's project a spec is built in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecProject {
    pub provider: String,
    pub group: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub title: String,
    pub change: Option<String>,
    pub project: Option<SpecProject>,
    pub stage: Stage,
    /// One line on where it stands.
    pub detail: String,
    pub roles: Vec<Role>,
    pub mood: Mood,
    /// Its state in a word or two; the need's own word when it needs you.
    pub word: String,
    pub need: Option<Need>,
    /// The revision its [`RoleKind::Revision`] row is about.
    pub revision: Option<RevisionRef>,
    /// Its open sessions, the ones that speak for it first.
    pub sessions: Vec<String>,
    pub last_active_ms: u64,
    pub placed: Placement,
}

impl Spec {
    /// Whether there is anything to open: its project's studio or a session.
    pub fn opens(&self) -> bool {
        self.project.is_some() || !self.sessions.is_empty()
    }

    /// The session a new agent on the spec starts beside: its builder's, else
    /// its owner's, else any that is open.
    pub fn beside(&self) -> Option<&str> {
        let of = |kind| {
            let role = self.roles.iter().find(|r| r.kind == kind)?;
            role.session.as_deref()
        };
        of(RoleKind::Builder)
            .or_else(|| of(RoleKind::Owner))
            .or_else(|| self.sessions.first().map(String::as_str))
    }
}

/// Work without a spec: one topic of the fleet, which is placed on a line as
/// one. Its sessions are listed as [`Thread`]s.
#[derive(Clone, Debug, PartialEq)]
pub struct Loose {
    pub title: String,
    /// Its ticket and how many agents.
    pub detail: String,
    pub topic: Topic,
    /// Its open agents, the one to look at first in front.
    pub sessions: Vec<String>,
    /// How the first of them stands, in a word or two.
    pub word: String,
    pub mood: Mood,
    pub placed: Placement,
}

/// An open agent session that is not part of a spec.
#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    pub session: String,
    pub name: String,
    /// Its first ticket's key.
    pub ticket: Option<String>,
    pub repo: Option<String>,
    /// What it asks, or its last status.
    pub doing: Option<String>,
    pub activity: Activity,
    /// Its state in a word or two.
    pub word: String,
    pub mood: Mood,
    pub last_active_ms: u64,
    /// The session that started it.
    pub starter: Option<String>,
    /// The line it is on, by id; `None` is Unsorted.
    pub line: Option<String>,
    /// How the work it is on is placed. Threads on one piece of work share it.
    pub placed: Placement,
}

impl Thread {
    pub fn waits(&self) -> bool {
        heat_of(&self.activity) == Heat::NeedsYou
    }

    fn standing(&self) -> (u8, u64) {
        let rank = match &self.activity {
            Activity::NeedsYou(Urgency::Review) => 1,
            Activity::NeedsYou(_) => 0,
            Activity::Working => WORKING,
            _ => 3,
        };
        (rank, self.last_active_ms)
    }
}

/// The rank of a thread at work, in [`Thread::standing`].
const WORKING: u8 = 2;

/// Which threads to list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadsOf {
    All,
    /// Those on one line, by id; `None` is Unsorted.
    Line(Option<String>),
}

/// `threads` as they are listed, each with how deep it is under who started
/// it: what waits on you, what works, then the most recently active. One and
/// its sub-agents go together, as the most urgent of them. Those at work go by
/// name: they are active all the time, and rows must not swap under the
/// pointer.
fn listed<'a>(threads: &[&'a Thread]) -> Vec<(usize, &'a Thread)> {
    type Key<'k> = (u8, Reverse<u64>, &'k str);
    fn family<'a>(
        i: usize,
        depth: usize,
        threads: &[&'a Thread],
        under: &[Vec<usize>],
    ) -> (Key<'a>, Vec<(usize, &'a Thread)>) {
        let me = threads[i];
        let (mut rank, mut active) = me.standing();
        let mut rows = vec![(depth, me)];
        for (key, more) in sorted(&under[i], depth + 1, threads, under) {
            rank = rank.min(key.0);
            active = active.max(more.iter().map(|r| r.1.last_active_ms).max().unwrap_or(0));
            rows.extend(more);
        }
        let active = if rank == WORKING { 0 } else { active };
        ((rank, Reverse(active), &me.name), rows)
    }
    fn sorted<'a>(
        of: &[usize],
        depth: usize,
        threads: &[&'a Thread],
        under: &[Vec<usize>],
    ) -> Vec<(Key<'a>, Vec<(usize, &'a Thread)>)> {
        let mut out: Vec<_> = of
            .iter()
            .map(|&i| family(i, depth, threads, under))
            .collect();
        out.sort_by_key(|(key, _)| *key);
        out
    }

    let at: HashMap<&str, usize> = threads
        .iter()
        .enumerate()
        .map(|(i, t)| (t.session.as_str(), i))
        .collect();
    let mut up: Vec<Option<usize>> = threads
        .iter()
        .map(|t| at.get(t.starter.as_deref()?).copied())
        .collect();
    // Sessions that started each other in a circle: the first listed is on top.
    for i in 0..up.len() {
        let mut from = up[i];
        for _ in 0..up.len() {
            match from {
                Some(j) if j == i => {
                    up[i] = None;
                    break;
                }
                Some(j) => from = up[j],
                None => break,
            }
        }
    }
    let mut under: Vec<Vec<usize>> = vec![Vec::new(); threads.len()];
    let mut top = Vec::new();
    for (i, up) in up.into_iter().enumerate() {
        match up {
            Some(up) => under[up].push(i),
            None => top.push(i),
        }
    }
    sorted(&top, 0, threads, &under)
        .into_iter()
        .flat_map(|(_, rows)| rows)
        .collect()
}

/// The curator thinks this work belongs on the line it is listed under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// The work as the proposal names it.
    pub work: String,
    pub title: String,
    pub detail: String,
}

/// A line with its work, or what is Unsorted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FloorLine {
    /// `None`: Unsorted.
    pub line: Option<Line>,
    /// What needs you first, then what runs, by title inside each.
    pub specs: Vec<Spec>,
    pub loose: Vec<Loose>,
    pub suggests: Vec<Suggestion>,
}

impl FloorLine {
    /// Specs that wait on you, and all of them.
    pub fn waiting(&self) -> (usize, usize) {
        (
            self.specs.iter().filter(|s| s.need.is_some()).count(),
            self.specs.len(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.specs.is_empty() && self.loose.is_empty()
    }

    fn needs(&self) -> impl Iterator<Item = (u64, NeedCard)> {
        let line = self.line.as_ref().map(|l| l.title.clone());
        self.specs.iter().filter_map(move |s| {
            let card = NeedCard {
                work: s.placed.work.clone(),
                title: s.title.clone(),
                line: line.clone(),
                need: s.need.clone()?,
            };
            Some((s.last_active_ms, card))
        })
    }
}

/// A card at the top of the factory: a spec that waits on you.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedCard {
    /// The spec, by [`Placement::work`].
    pub work: String,
    pub title: String,
    /// Its line's title; `None` when Unsorted.
    pub line: Option<String>,
    pub need: Need,
}

/// The factory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Floor {
    /// In the person's order, empty ones too.
    pub lines: Vec<FloorLine>,
    pub unsorted: FloorLine,
    /// At most [`NEEDS_SHOWN`], most urgent first.
    pub needs: Vec<NeedCard>,
    /// Every thread, in no order: see [`Floor::threads_of`].
    pub threads: Vec<Thread>,
}

impl Floor {
    /// The lines, then Unsorted.
    pub fn all(&self) -> impl Iterator<Item = &FloorLine> {
        self.lines.iter().chain(std::iter::once(&self.unsorted))
    }

    /// The line with this id; `None` is Unsorted.
    pub fn line(&self, id: Option<&str>) -> Option<&FloorLine> {
        match id {
            None => Some(&self.unsorted),
            Some(id) => self
                .lines
                .iter()
                .find(|l| l.line.as_ref().is_some_and(|l| l.id == id)),
        }
    }

    pub fn spec(&self, work: &str) -> Option<&Spec> {
        self.all()
            .flat_map(|l| &l.specs)
            .find(|s| s.placed.work == work)
    }

    /// The threads of `of` in the order to list them, each with how deep it is
    /// under who started it.
    pub fn threads_of(&self, of: &ThreadsOf) -> Vec<(usize, &Thread)> {
        listed(&self.on(of).collect::<Vec<_>>())
    }

    /// The threads of `of` that wait on you, and all of them.
    pub fn threads_waiting(&self, of: &ThreadsOf) -> (usize, usize) {
        let waiting = self.on(of).filter(|t| t.waits()).count();
        (waiting, self.on(of).count())
    }

    fn on(&self, of: &ThreadsOf) -> impl Iterator<Item = &Thread> {
        self.threads.iter().filter(move |t| match of {
            ThreadsOf::All => true,
            ThreadsOf::Line(line) => t.line == *line,
        })
    }

    /// Specs that wait on you, and all of them.
    pub fn waiting(&self) -> (usize, usize) {
        self.all()
            .map(FloorLine::waiting)
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    /// How many specs are at each stage, in order.
    pub fn stages(&self) -> [(Stage, usize); 4] {
        Stage::ALL.map(|stage| {
            let n = self
                .all()
                .flat_map(|l| &l.specs)
                .filter(|s| s.stage == stage)
                .count();
            (stage, n)
        })
    }
}

/// A new line's id: its title as a slug no line of `book` has.
pub fn line_id(title: &str, book: &LineBook) -> String {
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(40);
    let slug = slug.trim_end_matches('-');
    let slug = if slug.is_empty() { "line" } else { slug };
    let free = |id: &str| !book.lines.iter().any(|l| l.id == id);
    if free(slug) {
        return slug.to_string();
    }
    (2..)
        .map(|n| format!("{slug}-{n}"))
        .find(|id| free(id))
        .unwrap_or_else(|| slug.to_string())
}

/// The entries of a rule as typed, between commas or on lines of their own.
pub fn rule_entries(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in text
        .split([',', '\n'])
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(entry)) {
            out.push(entry.to_string());
        }
    }
    out
}

// ─── Which work is a spec ───────────────────────────────────────────────────

/// A spec while it is being put together: indices into the input.
#[derive(Default)]
struct Draft {
    change: Option<String>,
    runs: Vec<usize>,
    sessions: Vec<usize>,
    topics: Vec<usize>,
    /// Its owner, by the daemon's session id, open or not.
    owner: Option<String>,
}

fn position(sessions: &[FleetSession], id: &str) -> Option<usize> {
    sessions.iter().position(|s| same_session(&s.id, id))
}

/// Every session a run names, the builder first.
pub fn run_sessions(run: &ProjectRun) -> impl Iterator<Item = &str> {
    run.lead
        .iter()
        .chain(run.tickets.iter().filter_map(|t| t.session.as_ref()))
        .chain(&run.qa.session)
        .chain(&run.close.session)
        .map(String::as_str)
}

struct Drafts<'a> {
    input: &'a FloorInput<'a>,
    all: Vec<Draft>,
    /// The draft each session is in.
    of: HashMap<usize, usize>,
}

impl<'a> Drafts<'a> {
    fn for_change(&mut self, change: &str) -> usize {
        match self
            .all
            .iter()
            .position(|d| d.change.as_deref() == Some(change))
        {
            Some(i) => i,
            None => {
                self.all.push(Draft {
                    change: Some(change.to_string()),
                    ..Default::default()
                });
                self.all.len() - 1
            }
        }
    }

    fn for_project(&self, provider: &str, group: &str) -> Option<usize> {
        self.all.iter().position(|d| {
            d.runs.iter().any(|&r| {
                let spec = &self.input.runs[r].1.spec;
                spec.provider == provider && spec.group_id == group
            })
        })
    }

    fn join(&mut self, session: usize, draft: usize) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.of.entry(session) {
            e.insert(draft);
            self.all[draft].sessions.push(session);
        }
    }

    /// The change a run builds: the one it was started with, else the one the
    /// curator, a session of its project or one of its own agents names.
    fn change_of(&self, run: &ProjectRun) -> Option<String> {
        let spec = &run.spec;
        if let Some(c) = run.change() {
            return Some(c.to_string());
        }
        let sessions = &self.input.fleet.sessions;
        let links = sessions
            .iter()
            .filter_map(|s| Some((self.input.links.get(&s.id)?, s.change.as_deref()?)));
        let linked = project_change(
            (&spec.provider, &spec.group_id),
            &spec.group_name,
            spec.group_url.as_deref(),
            self.input.map,
            links,
        )
        .map(str::to_string);
        linked.or_else(|| {
            run_sessions(run)
                .filter_map(|id| position(sessions, id))
                .find_map(|i| sessions[i].change.clone())
        })
    }
}

fn drafts<'a>(input: &'a FloorInput<'a>) -> Drafts<'a> {
    let sessions = &input.fleet.sessions;
    let mut d = Drafts {
        input,
        all: Vec::new(),
        of: HashMap::new(),
    };
    for (r, (_, run)) in input.runs.iter().enumerate() {
        let at = match d.change_of(run) {
            Some(change) => d.for_change(&change),
            None => d
                .for_project(&run.spec.provider, &run.spec.group_id)
                .unwrap_or_else(|| {
                    d.all.push(Draft::default());
                    d.all.len() - 1
                }),
        };
        d.all[at].runs.push(r);
        for i in run_sessions(run).filter_map(|id| position(sessions, id)) {
            d.join(i, at);
        }
    }
    for (_, state) in input.factories {
        for owner in &state.owners {
            // One that is only being started has no session yet.
            if owner.session.is_empty() {
                continue;
            }
            let at = d.for_change(&owner.change);
            // Of two machines' owners, the one that is open.
            let had = d.all[at].owner.as_deref();
            if had.is_none_or(|had| position(sessions, had).is_none()) {
                d.all[at].owner = Some(owner.session.clone());
            }
            if let Some(i) = position(sessions, &owner.session) {
                d.join(i, at);
            }
        }
    }
    for (i, s) in sessions.iter().enumerate() {
        if let Some(change) = &s.change
            && !d.of.contains_key(&i)
        {
            let at = d.for_change(change);
            d.join(i, at);
        }
    }
    // A ticket of a run at work is the run's, whoever started an agent on it.
    for (i, s) in sessions.iter().enumerate() {
        if d.of.contains_key(&i) {
            continue;
        }
        let at = d.all.iter().position(|draft| {
            draft
                .runs
                .iter()
                .map(|&r| &input.runs[r].1)
                .filter(|r| r.status.is_active())
                .any(|r| {
                    r.tickets
                        .iter()
                        .any(|t| s.tickets.iter().any(|mine| mine.key == t.key))
                })
        });
        if let Some(at) = at {
            d.join(i, at);
        }
    }
    // The curator's topics: one about a single change is that spec, with
    // nobody on it too; one about a run's project is the run's.
    let mut on_topic: HashSet<usize> = HashSet::new();
    for (n, t) in input.map.iter().flat_map(|m| m.topics.iter().enumerate()) {
        let done = t.state == TopicState::Done;
        let at = match topic_change(t) {
            Some(c) if !done => Some(d.for_change(c)),
            Some(c) => d.all.iter().position(|s| s.change.as_deref() == Some(c)),
            None => topic_project(t).and_then(|(p, g, _)| d.for_project(p, g)),
        };
        let mine = t.sessions.iter().filter_map(|id| position(sessions, id));
        match at {
            Some(at) => {
                d.all[at].topics.push(n);
                for i in mine {
                    d.join(i, at);
                }
            }
            None => on_topic.extend(mine),
        }
    }
    // An agent a spec's agent started is on the spec, unless the curator put
    // it on work of its own.
    let starters = starters(sessions);
    for i in 0..sessions.len() {
        if d.of.contains_key(&i) || on_topic.contains(&i) {
            continue;
        }
        let mut seen = HashSet::new();
        let mut at = i;
        while seen.insert(at) {
            if let Some(&spec) = d.of.get(&at) {
                d.join(i, spec);
                break;
            }
            match starters[at] {
                Some(up) if on_topic.contains(&up) => break,
                Some(up) => at = up,
                None => {
                    // Its starter closed, but a run still names it.
                    let by = sessions[at].started_by.as_deref();
                    let of_run = by.and_then(|by| {
                        d.all.iter().position(|draft| {
                            draft.runs.iter().any(|&r| {
                                run_sessions(&input.runs[r].1).any(|s| same_session(s, by))
                            })
                        })
                    });
                    if let Some(spec) = of_run {
                        d.join(i, spec);
                    }
                    break;
                }
            }
        }
    }
    d
}

// ─── One spec ───────────────────────────────────────────────────────────────

/// `add-erp-lab` as words: `Add erp lab`.
pub fn words(change: &str) -> String {
    let text = change.replace('-', " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => text,
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `text` as a sentence of its own: a capital first.
fn sentence(text: &str) -> String {
    let text = text.trim();
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn activity_of(a: &Activity) -> AgentActivity {
    match a {
        Activity::NeedsYou(Urgency::Review) => AgentActivity::ReadyForReview,
        Activity::NeedsYou(_) => AgentActivity::NeedsInput,
        Activity::Working => AgentActivity::Working,
        Activity::InReview | Activity::Idle { .. } => AgentActivity::Waiting,
    }
}

fn state_word(s: &FleetSession) -> (String, Mood) {
    match (&s.activity, heat_of(&s.activity)) {
        (Activity::NeedsYou(Urgency::Review), _) => ("Your turn".into(), Mood::NeedsYou),
        (_, Heat::NeedsYou) => ("Asks you".into(), Mood::NeedsYou),
        (_, Heat::Working) => ("Working".into(), Mood::Running),
        (Activity::InReview, _) => ("In review".into(), Mood::Quiet),
        _ => ("Idle".into(), Mood::Quiet),
    }
}

/// The run's page, from what the fleet knows of its sessions.
fn board(run: &ProjectRun, sessions: &[FleetSession]) -> SpecBoard {
    let facts = run_sessions(run)
        .filter_map(|id| {
            let s = &sessions[position(sessions, id)?];
            let asks = matches!(s.activity, Activity::NeedsYou(u) if u != Urgency::Review);
            Some((
                id.to_string(),
                SessionFacts {
                    project_id: s.id.clone(),
                    name: s.name.clone(),
                    activity: Some(activity_of(&s.activity)),
                    status: s.doing.clone(),
                    question: s.doing.clone().filter(|_| asks),
                    ..Default::default()
                },
            ))
        })
        .collect();
    spec_board::build(&ProjectStudioInput {
        run: Some(run.clone()),
        sessions: facts,
        ..Default::default()
    })
}

/// Over: nothing is left to do or to look at.
fn over(run: &ProjectRun) -> bool {
    match run.status {
        RunStatus::Done => run.close.phase != ClosePhase::Failed,
        RunStatus::Stopped => true,
        _ => false,
    }
}

fn qa_role(run: &ProjectRun, session: Option<String>) -> Option<Role> {
    run.verify()?;
    let round = format!("round {} of {}", run.qa.rounds, run.spec.max_qa_rounds);
    let (detail, right, mood) = match run.qa.phase {
        QaPhase::Waiting => (
            "starts when every part is done".to_string(),
            "Waiting",
            Mood::Quiet,
        ),
        QaPhase::Testing => (round, "Testing", Mood::Running),
        QaPhase::Passed if run.qa.rounds == 0 => (String::new(), "Passed", Mood::Done),
        QaPhase::Passed => (round, "Passed", Mood::Done),
        QaPhase::Failed => (round, "Fixing", Mood::Running),
        QaPhase::Abandoned => (round, "No verdict", Mood::NeedsYou),
        QaPhase::GaveUp => (round, "Gave up", Mood::Failed),
        QaPhase::Unknown => return None,
    };
    Some(Role {
        kind: RoleKind::Qa,
        detail,
        right: right.into(),
        mood,
        session,
    })
}

fn revision_role(r: &Revision) -> Role {
    let (done, all) = r.progress();
    Role {
        kind: RoleKind::Revision,
        detail: format!("{}: {}", r.number, r.summary),
        right: if r.status == RevisionStatus::Proposed {
            "Proposed".into()
        } else {
            format!("{done} of {all}")
        },
        mood: if r.needs_you() {
            Mood::NeedsYou
        } else {
            Mood::Running
        },
        session: None,
    }
}

/// What a spec asks of you, the most urgent thing only.
struct Asks<'a> {
    run: Option<&'a ProjectRun>,
    /// Newest first, each with the machine that keeps it.
    revisions: &'a [(&'a str, &'a Revision)],
    /// Its sessions, the ones that speak for it first.
    sessions: &'a [&'a FleetSession],
    /// The run's workers: a review of theirs is their builder's and loop's.
    workers: &'a HashSet<&'a str>,
    stage: Stage,
    topic: Option<&'a MapTopic>,
}

fn revision_ref(&(machine, r): &(&str, &Revision)) -> RevisionRef {
    RevisionRef {
        machine: machine.to_string(),
        id: r.id.clone(),
    }
}

fn spec_need(a: &Asks) -> Option<Need> {
    let blocking = a
        .sessions
        .iter()
        .find(|s| matches!(s.activity, Activity::NeedsYou(u) if u != Urgency::Review));
    if let Some(s) = blocking {
        return Some(asks(s));
    }
    if let Some(on @ (_, r)) = a
        .revisions
        .iter()
        .find(|(_, r)| r.needs_you() && r.status == RevisionStatus::Agreed)
    {
        let stuck: Vec<&str> = r
            .parts
            .iter()
            .filter(|p| matches!(p.delivery, PartDelivery::NeedsYou | PartDelivery::Objected))
            .map(|p| p.ticket.as_str())
            .collect();
        return Some(Need {
            rank: NeedRank::Failing,
            word: format!("Revision {}", r.number),
            text: format!(
                "Revision {} waits on you for {}.",
                r.number,
                stuck.join(", ")
            ),
            button: "Review",
            action: NeedAction::Revision(revision_ref(on)),
        });
    }
    if let Some(run) = a.run.filter(|r| r.status != RunStatus::Stopped) {
        let attention = run.attention();
        if let Some(first) = attention.first() {
            let more = match attention.len() - 1 {
                0 => String::new(),
                n => format!(" And {n} more."),
            };
            return Some(Need {
                rank: NeedRank::Failing,
                word: "Needs a hand".into(),
                text: format!("{}.{more}", sentence(first).trim_end_matches('.')),
                button: "Look",
                action: NeedAction::Open,
            });
        }
        if run.waits_for_wireframe_review() {
            return Some(Need {
                rank: NeedRank::Failing,
                word: "Your review".into(),
                text: "The build waits for you to approve the wireframe.".into(),
                // It is reviewed from the spec's page.
                button: "Open spec",
                action: NeedAction::Open,
            });
        }
    }
    if let Some(on @ (_, r)) = a
        .revisions
        .iter()
        .find(|(_, r)| r.status == RevisionStatus::Proposed)
    {
        return Some(Need {
            rank: NeedRank::Revision,
            word: format!("Revision {}", r.number),
            text: format!("Revision {} is proposed: {}", r.number, r.summary),
            button: "Review",
            action: NeedAction::Revision(revision_ref(on)),
        });
    }
    let review = a.sessions.iter().find(|s| {
        s.activity == Activity::NeedsYou(Urgency::Review) && !a.workers.contains(s.id.as_str())
    });
    if let Some(s) = review {
        let sign_off = a.stage == Stage::Accept;
        return Some(Need {
            rank: NeedRank::Review,
            word: if sign_off {
                "Your sign-off"
            } else {
                "Your look"
            }
            .into(),
            text: match (&s.doing, sign_off) {
                (Some(d), _) => d.clone(),
                (None, true) => "QA passed. Accept it to archive the spec.".into(),
                (None, false) => format!("{} is ready for you to look at.", s.name),
            },
            button: if sign_off { "Review" } else { "Look" },
            action: NeedAction::Session(s.id.clone()),
        });
    }
    a.topic.and_then(curated_need)
}

fn asks(s: &FleetSession) -> Need {
    Need {
        rank: NeedRank::Blocking,
        word: "Asks you".into(),
        text: s
            .doing
            .clone()
            .unwrap_or_else(|| format!("{} asks you something.", s.name)),
        button: "Answer",
        action: NeedAction::Session(s.id.clone()),
    }
}

/// What the curator says waits on you, when no agent does.
fn curated_need(t: &MapTopic) -> Option<Need> {
    (t.state == TopicState::NeedsYou).then(|| Need {
        rank: NeedRank::Review,
        word: "Needs you".into(),
        text: t.next.clone().unwrap_or_else(|| t.summary.clone()),
        button: "Open",
        action: NeedAction::Open,
    })
}

/// What a piece of work is known by, before it is placed.
struct Known {
    facts: WorkFacts,
    /// The sessions on it, to find the line of who started it.
    sessions: Vec<usize>,
}

/// The session `i`, as [`crate::work_facts`] reads it.
fn source<'a>(
    input: &'a FloorInput,
    i: usize,
    owner: Option<usize>,
    runs: &[&ProjectRun],
) -> SessionSource<'a> {
    let s = &input.fleet.sessions[i];
    SessionSource {
        id: &s.id,
        name: &s.name,
        started_by: s.started_by.as_deref(),
        owner: owner == Some(i),
        on_run: runs
            .iter()
            .any(|r| run_sessions(r).any(|id| same_session(&s.id, id))),
        tickets: &s.tickets,
        link: input.links.get(&s.id),
        repo: s.repo.as_deref(),
    }
}

/// What is known of `work`, whose sessions are `on`.
fn known(input: &FloorInput, work: &WorkSource, on: &[usize]) -> Known {
    Known {
        facts: facts(work, input.labels),
        sessions: in_order(&work.sessions)
            .into_iter()
            .map(|i| on[i])
            .collect(),
    }
}

fn spec(input: &FloorInput, draft: &Draft) -> Option<(Spec, Known)> {
    let sessions = &input.fleet.sessions;
    let topics: Vec<&MapTopic> = draft
        .topics
        .iter()
        .filter_map(|&n| input.map?.topics.get(n))
        .collect();
    let live_topic = topics.iter().copied().find(|t| t.state != TopicState::Done);
    // The run that counts: the active one, else the one changed last.
    let run = draft
        .runs
        .iter()
        .map(|&r| &input.runs[r].1)
        .max_by_key(|r| (r.status.is_active(), r.updated_at));
    let change = draft.change.as_deref();
    let revisions: Vec<(&str, &Revision)> = input
        .factories
        .iter()
        .flat_map(|(machine, s)| {
            let of = change.map(|c| s.revisions_of(c)).into_iter().flatten();
            of.map(|r| (machine.as_str(), r))
        })
        .collect();
    let owner = draft.owner.as_deref().and_then(|id| position(sessions, id));
    // An owner that closed keeps nothing here: the daemon never forgets one,
    // also not when the spec was dropped or archived.
    let left = !draft.sessions.is_empty()
        || owner.is_some()
        || live_topic.is_some()
        || revisions.iter().any(|(_, r)| r.needs_you())
        || run.is_some_and(|run| !over(run));
    if !left {
        return None;
    }

    let link = |i: usize| input.links.get(&sessions[i].id);
    let builder = run
        .and_then(|r| r.lead.as_deref())
        .and_then(|id| position(sessions, id));
    let workers: HashSet<&str> = run
        .iter()
        .flat_map(|r| r.tickets.iter())
        .filter(|t| t.role != TicketRole::Verify)
        .filter_map(|t| position(sessions, t.session.as_deref()?))
        .map(|i| sessions[i].id.as_str())
        .collect();
    // With no owner yet, the agent on the change with no ticket of its own. A
    // helper it started is on the change too, but only through it.
    let helper = |i: usize| {
        sessions[i].started_by.as_deref().is_some_and(|by| {
            draft
                .sessions
                .iter()
                .any(|&o| o != i && same_session(&sessions[o].id, by))
        })
    };
    // Once it is being built nobody shapes it any more: it has an owner or
    // needs one.
    let shaper = (draft.owner.is_none() && run.is_none()).then(|| {
        draft.sessions.iter().copied().find(|&i| {
            Some(i) != builder
                && !helper(i)
                && sessions[i].change.is_some()
                && !workers.contains(sessions[i].id.as_str())
                && link(i).is_none_or(|l| l.group.is_none() && l.ticket.is_none())
        })
    });
    let shaper = shaper.flatten();

    let mut order: Vec<usize> = Vec::new();
    let mut rest = draft.sessions.clone();
    rest.sort_by_key(|&i| {
        (
            heat_of(&sessions[i].activity),
            Reverse(sessions[i].last_active_ms),
        )
    });
    for i in [owner, shaper, builder].into_iter().flatten().chain(rest) {
        if !order.contains(&i) {
            order.push(i);
        }
    }
    let mine: Vec<&FleetSession> = order.iter().map(|&i| &sessions[i]).collect();

    let board = run.map(|r| board(r, sessions));
    let links: Vec<&SpecLink> = order.iter().filter_map(|&i| link(i)).collect();
    let stage = stage_of(board.as_ref().map(|b| b.stage), &links);
    let need = spec_need(&Asks {
        run,
        revisions: &revisions,
        sessions: &mine,
        workers: &workers,
        stage,
        topic: live_topic,
    });
    let working = mine.iter().any(|s| s.activity == Activity::Working);
    let (word, mood) = match (&need, run.map(|r| r.status)) {
        (Some(n), _) => (n.word.clone(), Mood::NeedsYou),
        (None, Some(RunStatus::Paused)) => ("Paused".into(), Mood::Quiet),
        (None, Some(RunStatus::Stopped)) if !working => ("Stopped".into(), Mood::Quiet),
        _ if working => {
            let word = match stage {
                Stage::Shape => "Shaping",
                Stage::Build => "Building",
                Stage::Verify => "Verifying",
                Stage::Accept => "Closing",
            };
            (word.into(), Mood::Running)
        }
        _ if mine.iter().any(|s| s.activity == Activity::InReview) => {
            ("In review".into(), Mood::Quiet)
        }
        _ => ("Quiet".into(), Mood::Quiet),
    };

    let role = |kind, i: usize| {
        let s = &sessions[i];
        let (right, mood) = state_word(s);
        Role {
            kind,
            detail: s.doing.clone().unwrap_or_default(),
            right,
            mood,
            session: Some(s.id.clone()),
        }
    };
    let closed = |kind, detail: &str| Role {
        kind,
        detail: detail.into(),
        right: "Closed".into(),
        mood: Mood::Quiet,
        session: None,
    };
    let mut roles = Vec::new();
    match (owner, shaper) {
        (Some(i), _) => roles.push(role(RoleKind::Owner, i)),
        (None, _) if draft.owner.is_some() => {
            roles.push(closed(RoleKind::Owner, "starts again when you talk to it"));
        }
        (None, Some(i)) => roles.push(role(RoleKind::Shaper, i)),
        (None, None) => {}
    }
    if let Some(r) = run.filter(|r| r.lead.is_some()) {
        let on = workers.len();
        let busy = count(on, "worker open", "workers open");
        let busy = if on == 0 { "no workers open" } else { &busy };
        roles.push(match builder {
            Some(i) => {
                let mut b = role(RoleKind::Builder, i);
                if b.mood != Mood::NeedsYou || b.detail.is_empty() {
                    b.detail = busy.to_string();
                }
                b
            }
            None if over(r) => closed(RoleKind::Builder, "the run is over"),
            None => closed(RoleKind::Builder, busy),
        });
    }
    let progress = board.as_ref().map(SpecBoard::progress).filter(|p| p.1 > 0);
    if let (Some(b), Some((done, all))) = (&board, progress) {
        let some = |s: Standing, what: &str| {
            let n = b.count(s);
            (n > 0).then(|| format!("{n} {what}"))
        };
        let need_you = b.count(Standing::NeedsYou);
        let detail: Vec<String> = [
            some(
                Standing::NeedsYou,
                if need_you == 1 {
                    "needs you"
                } else {
                    "need you"
                },
            ),
            some(Standing::Building, "building"),
            some(Standing::Next, "next"),
            some(Standing::Held, "held"),
        ]
        .into_iter()
        .flatten()
        .collect();
        roles.push(Role {
            kind: RoleKind::Parts,
            detail: if done == all {
                "every one done".into()
            } else {
                detail.join(", ")
            },
            right: format!("{done} of {all}"),
            mood: match () {
                _ if need_you > 0 => Mood::NeedsYou,
                _ if done == all => Mood::Done,
                _ => Mood::Quiet,
            },
            session: None,
        });
    }
    roles.extend(run.and_then(|r| {
        let s =
            r.qa.session
                .as_deref()
                .and_then(|id| position(sessions, id));
        qa_role(r, s.map(|i| sessions[i].id.clone()))
    }));
    let revision = revisions
        .iter()
        .find(|(_, r)| r.status == RevisionStatus::Proposed || r.outstanding());
    roles.extend(revision.map(|(_, r)| revision_role(r)));

    let project = run
        .map(|r| SpecProject {
            provider: r.spec.provider.clone(),
            group: r.spec.group_id.clone(),
            name: r.spec.group_name.clone(),
        })
        .or_else(|| {
            topics
                .iter()
                .find_map(|t| topic_project(t))
                .map(|(p, g, n)| SpecProject {
                    provider: p.into(),
                    group: g.into(),
                    name: n.into(),
                })
        })
        .or_else(|| {
            let of = |s: &&FleetSession| s.tickets.iter().find_map(|t| t.project.clone());
            mine.iter().find_map(of).map(|p| SpecProject {
                provider: p.provider,
                group: p.group,
                name: p.name,
            })
        });
    let project_name = project.as_ref().map(|p| p.name.clone());
    let title = run
        .and(project_name.clone())
        .filter(|n| !n.is_empty())
        .or_else(|| topics.first().map(|t| t.title.clone()))
        .or_else(|| links.iter().find_map(|l| l.title.clone()))
        .filter(|n| !n.trim().is_empty())
        .or_else(|| change.map(words))
        .or(project_name)
        .unwrap_or_default();
    let detail = match (run, progress) {
        (Some(r), Some(_)) if stage == Stage::Verify && r.qa.rounds > 0 => {
            format!("QA round {} of {}", r.qa.rounds, r.spec.max_qa_rounds)
        }
        (_, Some((done, all))) => format!("{done} of {all} parts done"),
        _ => mine
            .iter()
            .find_map(|s| s.doing.clone())
            .or_else(|| live_topic.map(|t| t.next.clone().unwrap_or_else(|| t.summary.clone())))
            .or_else(|| change.map(str::to_string))
            .unwrap_or_default(),
    };

    let runs: Vec<&ProjectRun> = draft.runs.iter().map(|&r| &input.runs[r].1).collect();
    let work = WorkSource {
        key: None,
        change,
        runs: runs.iter().map(|r| RunSource::from(*r)).collect(),
        topics: topics.clone(),
        sessions: order
            .iter()
            .map(|&i| source(input, i, owner, &runs))
            .collect(),
    };
    let known = known(input, &work, &order);
    let spec = Spec {
        title,
        change: draft.change.clone(),
        project,
        stage,
        detail,
        roles,
        mood,
        word,
        need,
        revision: revision.map(revision_ref),
        last_active_ms: mine.iter().map(|s| s.last_active_ms).max().unwrap_or(0),
        sessions: mine.iter().map(|s| s.id.clone()).collect(),
        placed: Placement {
            work: known.facts.ids.first().cloned().unwrap_or_default(),
            ids: known.facts.ids.clone(),
            by: None,
        },
    };
    Some((spec, known))
}

// ─── Work without a spec ────────────────────────────────────────────────────

fn loose(input: &FloorInput, topic: Topic) -> (Loose, Known) {
    let sessions = &input.fleet.sessions;
    let mine: Vec<usize> = topic
        .rows
        .iter()
        .filter_map(|r| sessions.iter().position(|s| s.id == r.session_id))
        .collect();
    let map_topic = match &topic.key {
        TopicKey::Curated { id } => input
            .map
            .and_then(|m| m.topics.iter().find(|t| &t.id == id)),
        _ => None,
    };
    let work = WorkSource {
        key: Some(&topic.key),
        topics: map_topic.into_iter().collect(),
        sessions: mine.iter().map(|&i| source(input, i, None, &[])).collect(),
        ..Default::default()
    };
    let known = known(input, &work, &mine);

    // One agent in a repository is that job, not the repository.
    let alone = match (&topic.key, &topic.rows[..]) {
        (TopicKey::Repo { .. } | TopicKey::Loose, [row]) => Some(row),
        _ => None,
    };
    let key = match &topic.key {
        TopicKey::Ticket { key } => Some(key.clone()),
        TopicKey::Repo { name } => alone.map(|_| name.clone()),
        TopicKey::Curated { .. } => map_topic.and_then(|t| {
            t.links
                .iter()
                .find(|l| matches!(l, TopicLink::Ticket { .. }))
                .map(TopicLink::label)
        }),
        _ => None,
    };
    let title = match (&topic.key, alone) {
        (_, Some(row)) => row.name.clone(),
        // The ticket's key is in the detail.
        (TopicKey::Ticket { key }, _) => topic
            .title
            .strip_prefix(key.as_str())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(&topic.title)
            .to_string(),
        _ => topic.title.clone(),
    };
    let mut detail: Vec<String> = key.into_iter().collect();
    match topic.rows.len() {
        0 => detail.push("nobody on it".into()),
        1 => {}
        n => detail.push(format!("{n} agents")),
    }
    let mut first = mine.clone();
    first.sort_by_key(|&i| {
        (
            heat_of(&sessions[i].activity),
            Reverse(sessions[i].last_active_ms),
        )
    });
    let (word, mood) = match first.first() {
        Some(&i) => state_word(&sessions[i]),
        None => ("To finish".into(), Mood::Quiet),
    };
    let placed = Placement {
        work: topic.key.id(),
        ids: known.facts.ids.clone(),
        by: None,
    };
    (
        Loose {
            title,
            detail: sentence(&detail.join(", ")),
            topic,
            sessions: first.iter().map(|&i| sessions[i].id.clone()).collect(),
            word,
            mood,
            placed,
        },
        known,
    )
}

/// The topics left once the specs took their sessions.
fn loose_topics(input: &FloorInput, d: &Drafts) -> Vec<Topic> {
    let rest = FleetInput {
        sessions: input
            .fleet
            .sessions
            .iter()
            .enumerate()
            .filter(|(i, _)| !d.of.contains_key(i))
            .map(|(_, s)| s.clone())
            .collect(),
        runs: Vec::new(),
        changes: input.fleet.changes.clone(),
    };
    let Some(map) = input.map else {
        return assemble(&rest).topics;
    };
    let of_specs: HashSet<TopicKey> = d
        .all
        .iter()
        .flat_map(|s| &s.topics)
        .filter_map(|&n| map.topics.get(n))
        .map(|t| TopicKey::Curated { id: t.id.clone() })
        .collect();
    // Done ones too: an agent that is still open on work called done has to
    // be seen.
    with_map(&rest, map, true)
        .topics
        .into_iter()
        .filter(|t| !of_specs.contains(&t.key))
        .filter(|t| {
            let Some(c) = &t.curated else {
                return true;
            };
            if c.state == TopicState::Done {
                return !t.rows.is_empty();
            }
            // A topic about several changes whose agents all went to their
            // specs says nothing the specs do not.
            let shown = c.links.iter().any(|l| {
                matches!(l, TopicLink::Change { id }
                    if d.all.iter().any(|s| s.change.as_ref() == Some(id)))
            });
            !(t.rows.is_empty() && shown)
        })
        .collect()
}

/// The session `s` as a thread on `work`, which is on `line`.
fn thread(
    s: &FleetSession,
    starter: Option<&FleetSession>,
    line: Option<&Line>,
    work: &Loose,
) -> Thread {
    let (word, mood) = state_word(s);
    Thread {
        session: s.id.clone(),
        name: s.name.clone(),
        ticket: s.tickets.first().map(|t| t.key.clone()),
        repo: s.repo.clone(),
        doing: s.doing.clone(),
        activity: s.activity.clone(),
        word,
        mood,
        last_active_ms: s.last_active_ms,
        starter: starter.map(|s| s.id.clone()),
        line: line.map(|l| l.id.clone()),
        placed: work.placed.clone(),
    }
}

// ─── The floor ──────────────────────────────────────────────────────────────

/// The line of each piece of work, by its id. Work no pin or rule places
/// goes to the line of the session that started it, once that one is known.
fn place_all<'a>(input: &'a FloorInput, works: &mut [Known]) -> Vec<Option<(&'a Line, PlacedBy)>> {
    let sessions = &input.fleet.sessions;
    let mut home: HashMap<usize, usize> = HashMap::new();
    for (w, work) in works.iter().enumerate() {
        for &s in &work.sessions {
            home.insert(s, w);
        }
    }
    let starters = starters(sessions);
    let from: Vec<Vec<usize>> = works
        .iter()
        .enumerate()
        .map(|(w, work)| {
            work.sessions
                .iter()
                .filter_map(|&s| home.get(&starters[s]?).copied())
                .filter(|&other| other != w)
                .collect()
        })
        .collect();
    let mut at: Vec<_> = works.iter().map(|w| place(input.book, &w.facts)).collect();
    // Each round settles at least one more link of a chain of starters.
    for _ in 0..works.len() {
        let mut changed = false;
        for w in 0..works.len() {
            if at[w].is_some_and(|(_, by)| by < PlacedBy::Proposal) {
                continue;
            }
            let line = from[w].iter().find_map(|&o| {
                at[o]
                    .filter(|(_, by)| *by < PlacedBy::Proposal)
                    .map(|(l, _)| l.id.clone())
            });
            if line.is_some() {
                works[w].facts.starter = line;
                at[w] = place(input.book, &works[w].facts);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    at
}

/// The factory, from what the fleet view knows.
pub fn build(input: &FloorInput) -> Floor {
    let d = drafts(input);
    let mut known: Vec<Known> = Vec::new();
    let mut specs: Vec<Spec> = Vec::new();
    for draft in &d.all {
        if let Some((s, k)) = spec(input, draft) {
            specs.push(s);
            known.push(k);
        }
    }
    let mut jobs: Vec<Loose> = Vec::new();
    for topic in loose_topics(input, &d) {
        let (l, k) = loose(input, topic);
        jobs.push(l);
        known.push(k);
    }
    let at = place_all(input, &mut known);

    let mut lines: Vec<FloorLine> = input
        .book
        .lines
        .iter()
        .map(|l| FloorLine {
            line: Some(l.clone()),
            ..Default::default()
        })
        .collect();
    let mut unsorted = FloorLine::default();
    // Its line; and for a proposed one, the question that goes with it.
    let mut put = |w: usize, title: &str, detail: &str, placed: &mut Placement| {
        placed.by = at[w].map(|(_, by)| by);
        let i = at[w].and_then(|(l, _)| input.book.lines.iter().position(|x| x.id == l.id));
        let asked = placed.by == Some(PlacedBy::Proposal);
        if let (Some(i), true) = (i, asked)
            && let Some(p) = input
                .book
                .proposals
                .iter()
                .find(|p| placed.ids.contains(&p.work))
        {
            lines[i].suggests.push(Suggestion {
                work: p.work.clone(),
                title: title.to_string(),
                detail: detail.to_string(),
            });
        }
        i
    };
    let spec_at: Vec<Option<usize>> = specs
        .iter_mut()
        .enumerate()
        .map(|(w, s)| put(w, &s.title, &s.detail, &mut s.placed))
        .collect();
    let job_at: Vec<Option<usize>> = jobs
        .iter_mut()
        .enumerate()
        .map(|(j, l)| put(spec_at.len() + j, &l.title, &l.detail, &mut l.placed))
        .collect();
    for (s, i) in specs.into_iter().zip(spec_at) {
        let line = i.map_or(&mut unsorted, |i| &mut lines[i]);
        line.specs.push(s);
    }
    let sessions = &input.fleet.sessions;
    let started = starters(sessions);
    let mut threads = Vec::new();
    for (l, i) in jobs.into_iter().zip(job_at) {
        let on = i.map(|i| &input.book.lines[i]);
        for row in &l.topic.rows {
            if let Some(s) = sessions.iter().position(|s| s.id == row.session_id) {
                let starter = started[s].map(|by| &sessions[by]);
                threads.push(thread(&sessions[s], starter, on, &l));
            }
        }
        let line = i.map_or(&mut unsorted, |i| &mut lines[i]);
        line.loose.push(l);
    }
    for line in lines.iter_mut().chain([&mut unsorted]) {
        // By title, not by recency: cards must not swap under the pointer.
        line.specs.sort_by_cached_key(|s| {
            let rank = s.need.as_ref().map(|n| n.rank);
            (rank.is_none(), rank, s.mood, s.title.to_lowercase())
        });
        line.loose.sort_by_cached_key(|l| l.title.to_lowercase());
    }

    let mut floor = Floor {
        lines,
        unsorted,
        needs: Vec::new(),
        threads,
    };
    let mut needs: Vec<(u64, NeedCard)> = floor.all().flat_map(FloorLine::needs).collect();
    needs.sort_by(|(a_at, a), (b_at, b)| {
        a.need
            .rank
            .cmp(&b.need.rank)
            .then(b_at.cmp(a_at))
            .then(a.title.cmp(&b.title))
    });
    floor.needs = needs
        .into_iter()
        .map(|(_, n)| n)
        .take(NEEDS_SHOWN)
        .collect();
    floor
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::SpecOwner;
    use crate::fleet::{FleetTicket, ProjectRef};
    use crate::fleet_map::Area;
    use crate::lines::{LineProposal, LineRules};
    use crate::project_run::{ProjectRunSpec, RunTicket, TicketPhase};
    use crate::spec_work::SpecPhase;

    /// Everything the floor is built from, owned.
    #[derive(Default)]
    struct World {
        fleet: FleetInput,
        map: Option<FleetMap>,
        book: LineBook,
        runs: Vec<(String, ProjectRun)>,
        factories: Vec<(String, FactoryState)>,
        links: HashMap<String, SpecLink>,
        labels: HashMap<String, Vec<String>>,
    }

    impl World {
        fn floor(&self) -> Floor {
            build(&FloorInput {
                fleet: &self.fleet,
                map: self.map.as_ref(),
                book: &self.book,
                runs: &self.runs,
                factories: &self.factories,
                links: &self.links,
                labels: &self.labels,
            })
        }

        fn session(&mut self, id: &str, activity: Activity) -> &mut FleetSession {
            self.fleet.sessions.push(FleetSession {
                id: id.into(),
                name: format!("agent {id}"),
                machine: "local".into(),
                repo: Some("okena".into()),
                tickets: vec![],
                change: None,
                started_by: None,
                parent: None,
                activity,
                doing: None,
                idle: String::new(),
                last_active_ms: 0,
            });
            self.fleet.sessions.last_mut().unwrap()
        }

        /// A run of project `group` with a ticket per session.
        fn run(&mut self, group: &str, change: Option<&str>, workers: &[&str]) -> &mut ProjectRun {
            let mut spec = ProjectRunSpec::new("linear", group);
            spec.group_name = format!("Project {group}");
            spec.change = change.map(str::to_string);
            let mut run = ProjectRun::new(format!("run-{group}"), spec, 0);
            run.lead = Some(format!("lead-{group}"));
            for w in workers {
                let mut t = RunTicket::new(format!("id-{w}"), format!("T-{w}"));
                t.phase = TicketPhase::Building;
                t.session = Some(w.to_string());
                run.tickets.push(t);
            }
            self.runs.push(("local".into(), run));
            &mut self.runs.last_mut().unwrap().1
        }

        fn owner(&mut self, change: &str, session: &str) {
            let mut state = FactoryState::default();
            state.owners.push(SpecOwner {
                root: "spec:store:plans".into(),
                change: change.into(),
                session: session.into(),
            });
            self.factories.push(("local".into(), state));
        }

        fn topic(&mut self, id: &str, state: TopicState, sessions: &[&str], links: Vec<TopicLink>) {
            let map = self.map.get_or_insert_with(|| FleetMap {
                areas: vec![Area {
                    id: "a".into(),
                    title: "A".into(),
                    summary: None,
                }],
                ..Default::default()
            });
            map.topics.push(MapTopic {
                id: id.into(),
                area: "a".into(),
                title: format!("Topic {id}"),
                summary: "What it is".into(),
                state,
                next: None,
                sessions: sessions.iter().map(|s| s.to_string()).collect(),
                links,
            });
        }

        fn line(&mut self, id: &str, rules: LineRules) {
            self.book.lines.push(Line {
                id: id.into(),
                title: id.to_uppercase(),
                summary: String::new(),
                rules,
            });
        }
    }

    const ASKS: Activity = Activity::NeedsYou(Urgency::Blocking);
    const LOOK: Activity = Activity::NeedsYou(Urgency::Review);
    const IDLE: Activity = Activity::Idle { idle_ms: 0 };

    fn change(id: &str) -> TopicLink {
        TopicLink::Change { id: id.into() }
    }

    fn titles(line: &FloorLine) -> Vec<&str> {
        line.specs.iter().map(|s| s.title.as_str()).collect()
    }

    fn jobs(line: &FloorLine) -> Vec<&str> {
        line.loose.iter().map(|l| l.title.as_str()).collect()
    }

    fn revision(change: &str, status: RevisionStatus) -> Revision {
        Revision {
            id: format!("{change}/2"),
            root: "spec:store:plans".into(),
            change: change.into(),
            number: 2,
            summary: "Rows, not cards".into(),
            diff: vec![],
            commit: None,
            status,
            parts: vec![],
            proposed_at: 0,
            decided_at: None,
        }
    }

    #[test]
    fn a_change_is_one_spec_however_many_agents_are_on_it() {
        let mut w = World::default();
        w.session("shape", IDLE).change = Some("add-erp-lab".into());
        w.session("w1", Activity::Working).change = Some("add-erp-lab".into());
        w.session("helper", IDLE).started_by = Some("w1".into());
        w.owner("add-erp-lab", "own");
        w.session("own", IDLE);
        let floor = w.floor();
        assert_eq!(titles(&floor.unsorted), ["Add erp lab"]);
        assert!(floor.unsorted.loose.is_empty());
        let spec = &floor.unsorted.specs[0];
        assert_eq!(spec.sessions.len(), 4);
        assert_eq!(spec.sessions[0], "own", "the owner speaks for it");
        assert_eq!(spec.placed.work, "change:add-erp-lab");
        assert_eq!((spec.mood, spec.word.as_str()), (Mood::Running, "Shaping"));
    }

    #[test]
    fn a_helper_is_not_taken_for_the_agent_that_shapes_the_spec() {
        let mut w = World::default();
        let helper = w.session("helper", Activity::Working);
        helper.started_by = Some("shape".into());
        helper.change = Some("c".into());
        w.session("shape", IDLE).change = Some("c".into());
        let floor = w.floor();
        let role = &floor.unsorted.specs[0].roles[0];
        assert_eq!(role.kind, RoleKind::Shaper);
        assert_eq!(role.session.as_deref(), Some("shape"));
    }

    #[test]
    fn a_run_and_its_change_are_one_spec() {
        // The run names its change, or a worker or the curator does.
        for how in 0..3 {
            let mut w = World::default();
            let own = w.session("own", IDLE);
            own.change = Some("add-search".into());
            w.owner("add-search", "own");
            w.session("lead-p1", IDLE);
            let worker = w.session("remote:dev:w1", Activity::Working);
            if how == 1 {
                worker.change = Some("add-search".into());
            }
            w.run("p1", (how == 0).then_some("add-search"), &["w1"]);
            if how == 2 {
                let project = TopicLink::Project {
                    provider: "linear".into(),
                    id: "p1".into(),
                    name: String::new(),
                };
                let links = vec![change("add-search"), project];
                w.topic("search", TopicState::InProgress, &[], links);
            }
            let floor = w.floor();
            assert_eq!(titles(&floor.unsorted), ["Project p1"], "case {how}");
            let spec = &floor.unsorted.specs[0];
            assert_eq!(spec.change.as_deref(), Some("add-search"));
            assert_eq!(spec.project.as_ref().unwrap().group, "p1");
            assert_eq!(spec.stage, Stage::Build);
            assert_eq!(spec.detail, "0 of 1 parts done");
            let kinds: Vec<RoleKind> = spec.roles.iter().map(|r| r.kind).collect();
            assert_eq!(kinds, [RoleKind::Owner, RoleKind::Builder, RoleKind::Parts]);
            assert_eq!(spec.roles[1].detail, "1 worker open");
            for id in ["change:add-search", "project:linear:p1", "ticket:T-w1"] {
                assert!(
                    spec.placed.ids.contains(&id.to_string()),
                    "case {how}: {id}"
                );
            }
        }
    }

    #[test]
    fn a_spec_follows_its_run_through_qa_and_leaves_when_it_is_over() {
        let mut w = World::default();
        w.run("p1", Some("c"), &["w1"]);
        let run = &mut w.runs[0].1;
        let mut verify = RunTicket::new("v", "T-v");
        verify.role = TicketRole::Verify;
        run.tickets.push(verify);
        run.tickets[0].phase = TicketPhase::Done;
        run.qa.rounds = 1;
        run.qa.phase = QaPhase::Testing;
        let floor = w.floor();
        let spec = &floor.unsorted.specs[0];
        assert_eq!(spec.stage, Stage::Verify);
        let qa = spec.roles.iter().find(|r| r.kind == RoleKind::Qa).unwrap();
        assert_eq!((qa.right.as_str(), qa.mood), ("Testing", Mood::Running));

        // QA passed and the agent closing it wants a look: your sign-off.
        w.session("closer", LOOK);
        let run = &mut w.runs[0].1;
        run.qa.phase = QaPhase::Passed;
        run.status = RunStatus::Done;
        run.close.phase = ClosePhase::Started;
        run.close.session = Some("closer".into());
        let floor = w.floor();
        let spec = &floor.unsorted.specs[0];
        assert_eq!(spec.stage, Stage::Accept);
        let need = spec.need.as_ref().unwrap();
        assert_eq!(need.word, "Your sign-off");
        assert_eq!(need.action, NeedAction::Session("closer".into()));

        // Signed off: its session closed, nothing is left.
        w.fleet.sessions.clear();
        assert!(w.floor().unsorted.is_empty());
    }

    #[test]
    fn without_a_run_the_stage_is_what_its_agents_say() {
        let mut w = World::default();
        w.session("s", IDLE).change = Some("c".into());
        let stage = |w: &World| w.floor().unsorted.specs[0].stage;
        assert_eq!(stage(&w), Stage::Shape);
        let mut link = SpecLink::to_change("c");
        link.ticket = Some("T-1".into());
        w.links.insert("s".into(), link.clone());
        assert_eq!(stage(&w), Stage::Build);
        link.phase = Some(SpecPhase::Testing);
        w.links.insert("s".into(), link);
        assert_eq!(stage(&w), Stage::Verify);
    }

    #[test]
    fn a_closed_owner_keeps_a_spec_only_while_a_revision_needs_you() {
        let mut w = World::default();
        w.owner("c", "own");
        assert!(w.floor().unsorted.is_empty(), "never run, then dropped");
        w.factories[0]
            .1
            .revisions
            .push(revision("c", RevisionStatus::Proposed));
        let floor = w.floor();
        let spec = &floor.unsorted.specs[0];
        assert_eq!(spec.roles[0].right, "Closed");
        assert_eq!(spec.need.as_ref().unwrap().word, "Revision 2");
        w.factories[0].1.revisions[0].status = RevisionStatus::Rejected;
        assert!(w.floor().unsorted.is_empty());
        // Open, it counts; accepted and its run forgotten, it does not.
        w.session("own", IDLE);
        assert_eq!(w.floor().unsorted.specs.len(), 1);
    }

    #[test]
    fn an_owner_is_the_open_one_and_never_one_without_a_session() {
        let mut w = World::default();
        w.session("shape", IDLE).change = Some("c".into());
        w.owner("c", "");
        let kind = |w: &World| w.floor().unsorted.specs[0].roles[0].kind;
        assert_eq!(kind(&w), RoleKind::Shaper);
        w.owner("c", "shape");
        w.owner("c", "closed-elsewhere");
        let role = w.floor().unsorted.specs[0].roles[0].clone();
        assert_eq!(role.kind, RoleKind::Owner);
        assert_eq!(role.session.as_deref(), Some("shape"));
    }

    #[test]
    fn an_agent_on_a_runs_ticket_or_under_its_closed_worker_is_on_the_spec() {
        let mut w = World::default();
        w.run("p1", None, &["w1"]);
        w.session("second", IDLE).tickets = vec![FleetTicket {
            key: "T-w1".into(),
            title: String::new(),
            project: None,
        }];
        w.session("helper", IDLE).started_by = Some("w1".into());
        let floor = w.floor();
        assert!(floor.unsorted.loose.is_empty());
        assert_eq!(floor.unsorted.specs[0].sessions.len(), 2);
    }

    #[test]
    fn a_run_waits_on_you_exactly_when_its_spec_does() {
        let mut w = World::default();
        w.run("p1", None, &["w1"]);
        let word = |w: &World| {
            let floor = w.floor();
            let spec = floor.unsorted.specs.first()?;
            spec.need.as_ref().map(|n| n.word.clone())
        };
        let agrees = |w: &World, want: Option<&str>| {
            assert_eq!(w.runs[0].1.waits_on_you(), want);
            assert_eq!(word(w).as_deref(), want);
        };
        agrees(&w, None);
        w.runs[0].1.wireframe_gate = Some("waiting on wireframe review: Login".into());
        agrees(&w, Some("Your review"));
        w.runs[0].1.tickets[0].phase = TicketPhase::Failed;
        agrees(&w, Some("Needs a hand"));
        w.runs[0].1.status = RunStatus::Stopped;
        agrees(&w, None);
    }

    #[test]
    fn every_other_topic_is_one_piece_of_loose_work() {
        let mut w = World::default();
        w.session("s1", IDLE).tickets = vec![FleetTicket {
            key: "NAN-1".into(),
            title: "Fix the widget".into(),
            project: None,
        }];
        w.session("s2", ASKS).started_by = Some("s1".into());
        w.session("s3", IDLE).change = Some("c".into());
        w.session("s4", IDLE).repo = Some("infra".into());
        let floor = w.floor();
        assert_eq!(jobs(&floor.unsorted), ["agent s4", "Fix the widget"]);
        assert_eq!(floor.unsorted.loose[0].detail, "Infra");
        assert_eq!(floor.unsorted.loose[1].detail, "NAN-1, 2 agents");
    }

    #[test]
    fn the_curators_topics_are_specs_when_about_one_change_else_loose_work() {
        let mut w = World::default();
        w.session("s1", IDLE);
        w.session("s2", IDLE);
        w.session("s3", IDLE).change = Some("b".into());
        w.topic("one", TopicState::InProgress, &["s1"], vec![change("a")]);
        w.topic("job", TopicState::NeedsYou, &["s2"], vec![]);
        // Nobody on it, but not done either.
        w.topic("left", TopicState::ToFinish, &[], vec![]);
        w.topic("gone", TopicState::Done, &[], vec![change("z")]);
        // About several changes, and all its agents are on their specs.
        let both = vec![change("a"), change("b")];
        w.topic("both", TopicState::InProgress, &["s3"], both);
        let floor = w.floor();
        assert_eq!(titles(&floor.unsorted), ["B", "Topic one"]);
        assert_eq!(jobs(&floor.unsorted), ["Topic job", "Topic left"]);
        assert_eq!(floor.unsorted.loose[1].detail, "Nobody on it");
    }

    /// The threads of `of` as they are listed, a dash for each step down.
    fn threads(floor: &Floor, of: ThreadsOf) -> Vec<String> {
        let listed = floor.threads_of(&of).into_iter();
        listed
            .map(|(depth, t)| format!("{}{}", "-".repeat(depth), t.session))
            .collect()
    }

    #[test]
    fn a_thread_is_an_open_session_that_is_on_no_spec() {
        let mut w = World::default();
        w.session("shape", IDLE).change = Some("c".into());
        w.session("helper", IDLE).started_by = Some("shape".into());
        w.owner("c", "own");
        w.session("own", IDLE);
        w.session("w1", IDLE);
        w.run("p1", None, &["w1"]);
        let alone = w.session("alone", ASKS);
        alone.doing = Some("Which one?".into());
        alone.tickets = vec![FleetTicket {
            key: "NAN-1".into(),
            title: "Fix the widget".into(),
            project: None,
        }];
        w.session("curated", IDLE);
        w.topic("job", TopicState::Done, &["curated"], vec![]);
        // Nobody is on it: work, but no thread.
        w.topic("left", TopicState::ToFinish, &[], vec![]);
        let mut floor = w.floor();
        assert_eq!(threads(&floor, ThreadsOf::All), ["alone", "curated"]);
        let t = floor.threads_of(&ThreadsOf::All)[0].1;
        assert_eq!((t.word.as_str(), t.mood), ("Asks you", Mood::NeedsYou));
        assert_eq!(t.ticket.as_deref(), Some("NAN-1"));
        assert_eq!(t.doing.as_deref(), Some("Which one?"));
        assert_eq!(floor.threads_waiting(&ThreadsOf::All), (1, 2));
        // The view leaves out okena's own agents.
        floor.threads.retain(|t| t.session != "alone");
        assert_eq!(threads(&floor, ThreadsOf::All), ["curated"]);
    }

    #[test]
    fn threads_that_wait_come_first_then_those_at_work_then_the_latest() {
        let mut w = World::default();
        let mut on = |id: &str, activity: Activity, at: u64, by: Option<&str>| {
            let s = w.session(id, activity);
            s.last_active_ms = at;
            s.started_by = by.map(str::to_string);
        };
        on("old", IDLE, 1, None);
        on("new", IDLE, 9, None);
        // At work: by name, however recent.
        on("works-a", Activity::Working, 5, None);
        on("works-b", Activity::Working, 50, None);
        on("look", LOOK, 90, None);
        on("ask", ASKS, 2, None);
        // As urgent as the sub-agent under it that asks, and more recent.
        on("lead", IDLE, 1, None);
        on("quiet", IDLE, 1, Some("lead"));
        on("asking", ASKS, 7, Some("lead"));
        on("deep", IDLE, 1, Some("asking"));
        // They started each other.
        on("x", IDLE, 0, Some("y"));
        on("y", IDLE, 0, Some("x"));
        assert_eq!(
            threads(&w.floor(), ThreadsOf::All),
            [
                "lead", "-asking", "--deep", "-quiet", "ask", "look", "works-a", "works-b", "new",
                "old", "x", "-y",
            ]
        );
    }

    #[test]
    fn a_thread_is_on_the_line_of_its_work_with_who_it_started() {
        let mut w = World::default();
        w.line(
            "tools",
            LineRules {
                repos: vec!["okena".into()],
                ..Default::default()
            },
        );
        w.session("a", IDLE).last_active_ms = 2;
        w.session("b", IDLE).started_by = Some("a".into());
        w.session("c", IDLE).repo = Some("infra".into());
        let floor = w.floor();
        let tools = ThreadsOf::Line(Some("tools".into()));
        assert_eq!(threads(&floor, tools.clone()), ["a", "-b"]);
        assert_eq!(threads(&floor, ThreadsOf::Line(None)), ["c"]);
        assert_eq!(threads(&floor, ThreadsOf::All), ["a", "-b", "c"]);
        assert_eq!(floor.threads_waiting(&tools), (0, 2));
        assert_eq!(floor.threads[0].placed.by, Some(PlacedBy::Rule));
    }

    #[test]
    fn a_new_agent_starts_beside_the_builder_else_the_owner_else_anyone() {
        let mut w = World::default();
        w.session("helper", ASKS).change = Some("c".into());
        let beside = |w: &World| {
            let floor = w.floor();
            floor.unsorted.specs[0].beside().map(str::to_string)
        };
        assert_eq!(beside(&w).as_deref(), Some("helper"));
        w.owner("c", "own");
        w.session("own", IDLE);
        assert_eq!(beside(&w).as_deref(), Some("own"));
        w.run("p1", Some("c"), &[]);
        assert_eq!(beside(&w).as_deref(), Some("own"), "its builder is closed");
        w.session("lead-p1", IDLE);
        assert_eq!(beside(&w).as_deref(), Some("lead-p1"));
        w.fleet.sessions.clear();
        assert_eq!(beside(&w), None);
    }

    #[test]
    fn work_goes_to_its_line_and_the_rest_is_unsorted() {
        let mut w = World::default();
        w.line(
            "tools",
            LineRules {
                labels: vec!["Infra".into()],
                ..Default::default()
            },
        );
        w.line(
            "erp",
            LineRules {
                changes: vec!["erp".into()],
                projects: vec!["Receivables".into()],
                ..Default::default()
            },
        );
        w.line("empty", LineRules::default());
        let ticket = |key: &str, project: Option<&str>| FleetTicket {
            key: key.into(),
            title: format!("Do {key}"),
            project: project.map(|p| ProjectRef {
                provider: "linear".into(),
                group: format!("id-{p}"),
                name: p.into(),
            }),
        };
        w.session("s1", IDLE).change = Some("add-erp-lab".into());
        w.session("s2", IDLE).tickets = vec![ticket("T-2", Some("Receivables"))];
        w.session("s3", IDLE).tickets = vec![ticket("T-3", None)];
        w.labels.insert("T-3".into(), vec!["infra".into()]);
        w.session("s4", IDLE).tickets = vec![ticket("T-4", None)];
        // Started by an agent on ERP, with a change of its own.
        let s5 = w.session("s5", IDLE);
        s5.change = Some("follow-up".into());
        s5.started_by = Some("s1".into());

        let floor = w.floor();
        let ids: Vec<&str> = floor
            .lines
            .iter()
            .map(|l| l.line.as_ref().unwrap().id.as_str())
            .collect();
        assert_eq!(ids, ["tools", "erp", "empty"], "the person's order");
        assert_eq!(jobs(&floor.lines[0]), ["Do T-3"]);
        assert_eq!(titles(&floor.lines[1]), ["Add erp lab", "Follow up"]);
        assert_eq!(jobs(&floor.lines[1]), ["Receivables"]);
        assert!(floor.lines[2].is_empty());
        assert_eq!(jobs(&floor.unsorted), ["Do T-4"]);

        // A pin made while it was a ticket still counts under its change.
        w.book.pins.insert("ticket:T-4".into(), "empty".into());
        w.fleet.sessions[3].change = Some("grown".into());
        let floor = w.floor();
        assert_eq!(titles(&floor.lines[2]), ["Grown"]);
        assert_eq!(floor.lines[2].specs[0].placed.by, Some(PlacedBy::Pin));
    }

    #[test]
    fn a_proposal_is_asked_about_until_something_stronger_places_the_work() {
        let mut w = World::default();
        w.line("erp", LineRules::default());
        w.session("s1", IDLE);
        w.topic("quick", TopicState::InProgress, &["s1"], vec![]);
        let proposal = |work: &str| LineProposal {
            work: work.into(),
            title: String::new(),
            line: "erp".into(),
        };
        w.book.proposals = vec![proposal("topic:quick"), proposal("topic:unknown")];
        let floor = w.floor();
        let erp = &floor.lines[0];
        assert_eq!(erp.suggests.len(), 1, "only work that is there");
        assert_eq!(erp.suggests[0].title, "Topic quick");
        assert_eq!(jobs(erp), ["Topic quick"]);
        w.book.pins.insert("topic:quick".into(), "erp".into());
        assert!(w.floor().lines[0].suggests.is_empty());
    }

    #[test]
    fn what_needs_you_is_one_card_each_most_urgent_first_and_a_handful() {
        let mut w = World::default();
        w.line(
            "erp",
            LineRules {
                changes: vec!["revised".into()],
                ..Default::default()
            },
        );
        let mut on = |id: &str, change: &str, activity: Activity, at: u64| {
            let s = w.session(id, activity);
            s.change = Some(change.into());
            s.doing = Some(format!("{id} says"));
            s.last_active_ms = at;
        };
        on("look", "looked-at", LOOK, 9);
        on("ask1", "asked", ASKS, 1);
        // Twice on one spec: still one card.
        on("ask2", "asked", ASKS, 2);
        on("own", "revised", IDLE, 9);
        w.session("job", ASKS).last_active_ms = 9;
        w.run("p1", Some("failing"), &["w1"]);
        w.runs[0].1.tickets[0].phase = TicketPhase::Failed;
        w.owner("revised", "own");
        w.factories[0]
            .1
            .revisions
            .push(revision("revised", RevisionStatus::Proposed));

        let floor = w.floor();
        let cards: Vec<(&str, &str)> = floor
            .needs
            .iter()
            .map(|n| (n.title.as_str(), n.need.button))
            .collect();
        assert_eq!(
            cards,
            [
                ("Asked", "Answer"),
                ("Project p1", "Look"),
                ("Revised", "Review"),
                ("Looked at", "Look"),
            ],
            "the thread that asks is not among the specs"
        );
        // The agent that shapes it speaks before the others on it.
        assert_eq!(floor.needs[0].need.text, "ask1 says");
        assert_eq!(floor.needs[1].need.text, "T-w1 failed.");
        assert_eq!(floor.needs[2].line.as_deref(), Some("ERP"));
        assert_eq!(
            floor.needs[2].need.text,
            "Revision 2 is proposed: Rows, not cards"
        );
        assert_eq!(
            floor.needs[2].need.action,
            NeedAction::Revision(RevisionRef {
                machine: "local".into(),
                id: "revised/2".into(),
            })
        );
        assert_eq!(floor.waiting(), (4, 4));
        assert_eq!(floor.threads_waiting(&ThreadsOf::All), (1, 1));
    }

    #[test]
    fn a_revision_is_on_its_spec_whatever_else_the_spec_asks() {
        let mut w = World::default();
        w.session("own", ASKS).change = Some("revised".into());
        w.owner("revised", "own");
        w.factories[0]
            .1
            .revisions
            .push(revision("revised", RevisionStatus::Proposed));
        let floor = w.floor();
        let spec = floor.all().find_map(|l| l.specs.first()).unwrap();
        assert_eq!(
            spec.need.as_ref().unwrap().action,
            NeedAction::Session("own".into()),
            "the question comes first"
        );
        assert_eq!(spec.revision.as_ref().unwrap().id, "revised/2");
        assert!(spec.roles.iter().any(|r| r.kind == RoleKind::Revision));
    }

    #[test]
    fn a_wireframe_to_approve_says_it_opens_the_spec() {
        let mut w = World::default();
        w.run("p1", Some("drawn"), &["w1"]).wireframe_gate =
            Some("waiting on wireframe review: Login".into());
        let floor = w.floor();
        let need = &floor.needs[0].need;
        assert_eq!(
            (need.button, &need.action),
            ("Open spec", &NeedAction::Open)
        );
    }

    #[test]
    fn a_workers_pr_to_review_is_its_builders_a_question_is_yours() {
        let mut w = World::default();
        w.session("w1", LOOK);
        w.run("p1", None, &["w1"]);
        assert_eq!(w.floor().needs, []);
        w.fleet.sessions[0].activity = ASKS;
        assert_eq!(w.floor().needs.len(), 1);
    }

    #[test]
    fn a_new_line_gets_an_id_of_its_own() {
        let mut w = World::default();
        assert_eq!(line_id("CI & infra", &w.book), "ci-infra");
        w.line("ci-infra", LineRules::default());
        assert_eq!(line_id("CI and infra", &w.book), "ci-and-infra");
        assert_eq!(line_id("CI, infra", &w.book), "ci-infra-2");
        assert_eq!(line_id("税", &w.book), "line");
        assert_eq!(rule_entries(" erp, , ERP,lab\nqa "), ["erp", "lab", "qa"]);
    }
}
