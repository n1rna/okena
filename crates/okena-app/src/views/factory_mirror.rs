//! The app's copy of every machine's factory state (`GlobalFactory`): what a
//! read brings, and what the person's own edits change ahead of it.
//!
//! An edit is shown as soon as the machine answers it. A read of that machine
//! that began before then may still carry the state from before the edit, so
//! it is dropped; the next one brings the rest.

use gpui::{App, AsyncApp, Global};
use okena_core::factory::FactoryState;
use okena_transport::RemoteConnectionConfig;
use okena_views_sidebar::GlobalFactory;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;

/// How often each machine's state was changed here, by connection id.
#[derive(Default)]
struct Changes(HashMap<String, u64>);

impl Global for Changes {}

/// The count of changes made here to `machine`'s state: take it before a
/// read and hand it to [`show_read`] with the answer.
pub(crate) fn changes(machine: &str, cx: &App) -> u64 {
    cx.try_global::<Changes>()
        .and_then(|c| c.0.get(machine).copied())
        .unwrap_or_default()
}

/// Change the copy of `machine`'s state to what it just answered, ahead of
/// the next read.
pub(crate) fn change(machine: &str, cx: &mut App, change: impl FnOnce(&mut FactoryState)) {
    *cx.default_global::<Changes>()
        .0
        .entry(machine.to_string())
        .or_default() += 1;
    let mut all = states(cx);
    change(Arc::make_mut(all.entry(machine.to_string()).or_default()));
    cx.set_global(GlobalFactory(all));
    cx.refresh_windows();
}

/// Show what a read of `machine` brought: nothing, when the factory is off
/// there. `before` is [`changes`] from when it began: a read older than the
/// last change here is dropped.
pub(crate) fn show_read(machine: &str, state: Option<FactoryState>, before: u64, cx: &mut App) {
    if changes(machine, cx) != before {
        return;
    }
    let mut all = states(cx);
    if all.get(machine).map(|had| &**had) == state.as_ref() {
        return;
    }
    match state {
        Some(state) => all.insert(machine.to_string(), Arc::new(state)),
        None => all.remove(machine),
    };
    cx.set_global(GlobalFactory(all));
    cx.refresh_windows();
}

/// Forget every machine that is not in `known`.
pub(crate) fn keep_only(known: &HashSet<String>, cx: &mut App) {
    let mut all = states(cx);
    let had = all.len();
    all.retain(|machine, _| known.contains(machine));
    if all.len() != had {
        cx.set_global(GlobalFactory(all));
        cx.refresh_windows();
    }
}

fn states(cx: &App) -> HashMap<String, Arc<FactoryState>> {
    cx.try_global::<GlobalFactory>()
        .map(|g| g.0.clone())
        .unwrap_or_default()
}

/// The machines a poller is waiting for, by connection id.
pub(crate) type Reading = Rc<RefCell<HashSet<String>>>;

/// Ask each of `machines` on its own and `show` every answer as it arrives,
/// so a slow machine holds up no other. One that has not answered the last
/// time (it is in `reading`) is not asked again. `began` runs before a
/// machine is asked, and what it returns goes to `show`.
pub(crate) fn read_each<B: 'static, T: 'static, F>(
    machines: Vec<RemoteConnectionConfig>,
    reading: &Reading,
    began: impl Fn(&str, &App) -> B,
    read: impl Fn(RemoteConnectionConfig) -> F,
    show: impl Fn(&str, B, T, &mut App) + 'static,
    cx: &AsyncApp,
) where
    F: Future<Output = Option<T>> + 'static,
{
    let show = Rc::new(show);
    for machine in machines {
        let id = machine.id.clone();
        if !reading.borrow_mut().insert(id.clone()) {
            continue;
        }
        let before = cx.update(|cx| began(&id, cx));
        let answer = read(machine);
        let (reading, show) = (reading.clone(), show.clone());
        cx.spawn(async move |cx| {
            let answer = answer.await;
            reading.borrow_mut().remove(&id);
            if let Some(answer) = answer {
                cx.update(|cx| show(&id, before, answer, cx));
            }
        })
        .detach();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{Reading, change, changes, keep_only, read_each, show_read};
    use gpui::{App, TestAppContext};
    use okena_core::factory::FactoryState;
    use okena_core::lines::Line;
    use okena_views_sidebar::GlobalFactory;

    fn state(line: &str) -> FactoryState {
        let mut state = FactoryState::default();
        state.book.lines.push(Line {
            id: line.into(),
            ..Default::default()
        });
        state
    }

    /// The line `machine` is shown with.
    fn shown(machine: &str, cx: &App) -> Option<String> {
        let state = cx.try_global::<GlobalFactory>()?.0.get(machine)?;
        Some(state.book.lines[0].id.clone())
    }

    fn machine(id: &str) -> okena_transport::RemoteConnectionConfig {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "host": "127.0.0.1", "port": 1,
        }))
        .unwrap()
    }

    #[gpui::test]
    fn a_read_from_before_an_edit_does_not_undo_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let before = changes("a", cx);
            let elsewhere = changes("b", cx);
            change("a", cx, |s| *s = state("edited"));
            show_read("a", Some(state("old")), before, cx);
            assert_eq!(shown("a", cx).as_deref(), Some("edited"));

            // Another machine's read is as good as it was.
            show_read("b", Some(state("b")), elsewhere, cx);
            assert_eq!(shown("b", cx).as_deref(), Some("b"));

            // The next read of the edited machine counts again.
            show_read("a", Some(state("new")), changes("a", cx), cx);
            assert_eq!(shown("a", cx).as_deref(), Some("new"));

            // Turned off there: nothing of it stays.
            show_read("a", None, changes("a", cx), cx);
            assert_eq!(shown("a", cx), None);
            show_read("a", Some(state("on")), changes("a", cx), cx);

            keep_only(&["b".to_string()].into(), cx);
            assert_eq!(shown("a", cx), None);
            assert_eq!(shown("b", cx).as_deref(), Some("b"));
        });
    }

    #[gpui::test]
    fn a_machine_that_hangs_holds_up_no_other(cx: &mut TestAppContext) {
        let reading = Reading::default();
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let (answer, waiting) = async_channel::bounded::<FactoryState>(1);
        let poll = |cx: &mut TestAppContext| {
            let (asked, waiting) = (asked.clone(), waiting.clone());
            read_each(
                vec![machine("slow"), machine("quick")],
                &reading,
                changes,
                move |m| {
                    asked.borrow_mut().push(m.id.clone());
                    let waiting = waiting.clone();
                    async move {
                        match m.id.as_str() {
                            "slow" => waiting.recv().await.ok(),
                            _ => Some(state("quick")),
                        }
                    }
                },
                |id, before, state, cx| show_read(id, Some(state), before, cx),
                &cx.to_async(),
            );
            cx.run_until_parked();
        };
        poll(cx);
        assert_eq!(cx.update(|cx| shown("quick", cx)).unwrap(), "quick");
        assert_eq!(cx.update(|cx| shown("slow", cx)), None);

        // It is not asked again while it has not answered.
        poll(cx);
        assert_eq!(*asked.borrow(), ["slow", "quick", "quick"]);

        // The person edits it meanwhile: its late answer is from before that.
        cx.update(|cx| change("slow", cx, |s| *s = state("edited")));
        answer.try_send(state("late")).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| shown("slow", cx)).unwrap(), "edited");
        poll(cx);
        assert_eq!(asked.borrow().len(), 5, "asked again after it answered");
    }
}
