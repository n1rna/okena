//! Settings → Agent List: the view the sidebar's Agents list starts in and
//! what its cards show. With a project picked, what that project does
//! differently.

use crate::settings::{settings, settings_entity};
use crate::theme::theme;
use crate::workspace::settings::{AgentCardPart, AgentListDefaultView, AgentListSettings};
use crate::workspace::state::{AgentSortMode, WindowId};
use gpui::prelude::*;
use gpui::*;

use super::SettingsPanel;
use super::components::*;

/// A project's answer for one option: as in general, or its own.
const OWN: [(Option<bool>, &str); 3] =
    [(None, "Default"), (Some(true), "On"), (Some(false), "Off")];
const SORTS: [(Option<AgentSortMode>, &str); 4] = [
    (None, "Default"),
    (Some(AgentSortMode::Name), "By name"),
    (Some(AgentSortMode::Activity), "By activity"),
    (Some(AgentSortMode::Custom), "Custom"),
];

fn segments<'a, T: PartialEq>(options: &'a [(T, &'static str)], current: &T) -> Vec<Segment<'a>> {
    options
        .iter()
        .map(|(value, label)| Segment {
            disabled: false,
            tooltip: None,
            id: (*label).into(),
            label,
            selected: value == current,
        })
        .collect()
}

impl SettingsPanel {
    pub(super) fn render_agent_list(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let current = settings(cx).sidebar.agent_list;
        let project = self.selected_project_id.clone();
        let order = match &project {
            Some(id) => self.render_project_sort_row(id, &current, cx),
            None => self.render_default_view_row(current.default_view, cx),
        };
        let note = if project.is_some() {
            "For agents listed under this project. Default follows the user settings."
        } else {
            "Pick a project above to change any of this for its agents only."
        };
        div()
            .child(section_header("Order", &t, cx))
            .child(section_note(note, &t, cx))
            .child(section_container(&t).child(order))
            .child(section_header("Shown on a Card", &t, cx))
            .child(self.render_card_parts(&AgentCardPart::FIELDS, &current, cx))
            .child(section_header("Quick Actions on a Card", &t, cx))
            .child(self.render_card_parts(&AgentCardPart::ACTIONS, &current, cx))
    }

    fn render_default_view_row(
        &self,
        current: AgentListDefaultView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let options = AgentListDefaultView::ALL.map(|view| (view, view.label()));
        let segments = segments(&options, &current);
        let workspace = self.workspace.clone();
        settings_row_with_desc(
            "agent-list-default-view".to_string(),
            "Default View",
            "For new windows. Choosing one switches the open windows to it too",
            &t,
            cx,
            false,
        )
        .child(segmented_control(
            "agent-list-default-view",
            &segments,
            &t,
            cx,
            move |i, _, cx| {
                let view = AgentListDefaultView::ALL[i];
                settings_entity(cx).update(cx, |state, cx| {
                    state.update_agent_list(|list| list.default_view = view, cx);
                });
                let (layout, sort) = view.parts();
                workspace.update(cx, |ws, cx| {
                    let extras = ws.data().extra_windows.iter().map(|w| WindowId::Extra(w.id));
                    let windows: Vec<WindowId> =
                        std::iter::once(WindowId::Main).chain(extras).collect();
                    for window in windows {
                        ws.set_agent_list_view(window, layout, cx);
                        ws.set_agent_sort_mode(window, sort, cx);
                    }
                });
            },
        ))
        .into_any_element()
    }

    fn render_project_sort_row(
        &self,
        project: &str,
        current: &AgentListSettings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let own = current.projects.get(project).and_then(|o| o.sort);
        let segments = segments(&SORTS, &own);
        let project = project.to_string();
        settings_row_with_desc(
            "agent-list-project-sort".to_string(),
            "Sort",
            "Its agents under it, in the By project view. Custom: drag them there",
            &t,
            cx,
            false,
        )
        .child(segmented_control(
            "agent-list-project-sort",
            &segments,
            &t,
            cx,
            move |i, _, cx| {
                settings_entity(cx).update(cx, |state, cx| {
                    state.update_agent_list(
                        |list| list.override_project(&project, |own| own.sort = SORTS[i].0),
                        cx,
                    );
                });
            },
        ))
        .into_any_element()
    }

    /// A switch per part, or for a project its own answer to each.
    fn render_card_parts(
        &self,
        parts: &[AgentCardPart],
        current: &AgentListSettings,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme(cx);
        let mut section = section_container(&t);
        for (i, part) in parts.iter().copied().enumerate() {
            let border = i + 1 < parts.len();
            let id = format!("agent-card-{}", part.id());
            let Some(project) = self.selected_project_id.clone() else {
                section = section.child(Self::render_toggle_with_desc(
                    &id,
                    part.label(),
                    part.describe(),
                    current.shows(part, None),
                    border,
                    move |state, on, cx| {
                        state.update_agent_list(|list| list.card.set(part, Some(on)), cx)
                    },
                    cx,
                ));
                continue;
            };
            let own = current.projects.get(&project).and_then(|o| o.card.get(part));
            let segments = segments(&OWN, &own);
            section = section.child(
                settings_row_with_desc(id.clone(), part.label(), part.describe(), &t, cx, border)
                    .child(segmented_control(&id, &segments, &t, cx, move |i, _, cx| {
                        settings_entity(cx).update(cx, |state, cx| {
                            state.update_agent_list(
                                |list| {
                                    list.override_project(&project, |own| {
                                        own.card.set(part, OWN[i].0)
                                    })
                                },
                                cx,
                            );
                        });
                    })),
            );
        }
        section
    }
}
