//! Drawing the components of `ui-v2`: text, badges, tables, trees, detail
//! panes, charts, stats, action buttons, and the layout nodes around them.
//! Boards, forms and the side panel have modules of their own.

use std::collections::{HashMap, HashSet};

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use lyon::tessellation::StrokeOptions;
use okena_core::extension::{
    ColumnKind, ExtActionDef, ExtBadge, ExtCell, ExtChart, ExtDetail, ExtInput, ExtNode,
    ExtProgress, ExtStat, ExtTab, ExtTable, ExtTree, ExtView, InputKind, TextStyle, Tone,
};
use okena_ui::expand::expand_toggle;
use okena_ui::icon_button::icon_button_sized;
use okena_ui::identity_color::identity_color;
use okena_ui::input::input_container;
use okena_ui::metrics::{SparklineStyle, metric_bar, sparkline};
use okena_ui::simple_input::SimpleInput;
use okena_ui::theme::{ThemeColors, theme, with_alpha};
use okena_ui::toggle::{Segment, segmented_control, toggle_switch};
use okena_ui::tokens::{ui_text, ui_text_md, ui_text_ms, ui_text_sm};
use okena_workspace::extensions_state::ClientExtension;

use crate::AgentBadge;
use crate::board::render_board;
use crate::detail::{linked_text, render_image, render_markdown, render_value};
use crate::form::{At, render_form};
use crate::layout::{BAR_CHARS, ROW_BUTTONS, Width, column_widths, offered, scaled, shown_columns};
use crate::pane::{ExtensionPane, Field};
use crate::table::{TableState, arrange, default_sort};

/// Rows beyond this are not drawn; the filter narrows them down.
const MAX_DRAWN_ROWS: usize = 500;

pub fn tone_color(tone: Tone, t: &ThemeColors) -> u32 {
    match tone {
        Tone::Success => t.success,
        Tone::Warning => t.warning,
        Tone::Danger => t.error,
        Tone::Info => t.term_blue,
        Tone::Neutral | Tone::Unknown => t.text_secondary,
    }
}

fn series_color(index: usize, t: &ThemeColors) -> u32 {
    [t.term_blue, t.term_green, t.term_magenta, t.term_yellow, t.term_cyan, t.term_red][index % 6]
}

pub fn badge(b: &ExtBadge, t: &ThemeColors, cx: &App) -> Div {
    let color = tone_color(b.tone, t);
    div()
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(8.0))
        .bg(with_alpha(color, 0.15))
        .border_1()
        .border_color(with_alpha(color, 0.4))
        .text_size(ui_text_sm(cx))
        .text_color(rgb(color))
        .child(b.label.clone())
}

pub fn code_line(text: String, t: &ThemeColors, cx: &App) -> Div {
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(3.0))
        .bg(rgb(t.bg_primary))
        .font_family("monospace")
        .text_size(ui_text_ms(cx))
        .text_color(rgb(t.text_primary))
        .child(text)
}

pub fn loading(text: &str, t: &ThemeColors, cx: &App) -> AnyElement {
    div()
        .py(px(24.0))
        .text_size(ui_text_md(cx))
        .text_color(rgb(t.text_muted))
        .child(text.to_string())
        .into_any_element()
}

pub fn danger_button(id: &'static str, label: String, t: &ThemeColors) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(4.0))
        .bg(rgb(t.error))
        .hover(|s| s.opacity(0.85))
        .text_size(px(12.0))
        .text_color(rgb(0xffffff))
        .child(label)
}

/// The icons an action can name, and their files.
const ACTION_ICONS: [(&str, &str); 24] = [
    ("agent", "icons/bot.svg"),
    ("bell", "icons/bell.svg"),
    ("bookmark", "icons/bookmark.svg"),
    ("check", "icons/check.svg"),
    ("clock", "icons/clock.svg"),
    ("close", "icons/close.svg"),
    ("copy", "icons/copy.svg"),
    ("edit", "icons/edit.svg"),
    ("eye", "icons/eye.svg"),
    ("file", "icons/file-text.svg"),
    ("git-branch", "icons/git-branch.svg"),
    ("history", "icons/history.svg"),
    ("info", "icons/info.svg"),
    ("link", "icons/external-link.svg"),
    ("lightbulb", "icons/lightbulb.svg"),
    ("pin", "icons/pin.svg"),
    ("play", "icons/play.svg"),
    ("plus", "icons/plus.svg"),
    ("refresh", "icons/refresh.svg"),
    ("search", "icons/search.svg"),
    ("send", "icons/send.svg"),
    ("sparkles", "icons/sparkles.svg"),
    ("terminal", "icons/terminal.svg"),
    ("trash", "icons/trash.svg"),
];

/// The file of the icon an action names, or one for what kind of action it is.
pub(crate) fn action_icon(action: &ExtActionDef) -> Option<&'static str> {
    let named = |name: &str| ACTION_ICONS.iter().find(|(n, _)| *n == name).map(|(_, path)| *path);
    match &action.icon {
        Some(name) => named(name),
        None if action.agent.is_some() => named("agent"),
        None => None,
    }
}

/// A button for an action where there is room for its whole label.
pub(crate) fn action_button(
    id: String,
    action: &ExtActionDef,
    busy: bool,
    t: &ThemeColors,
    cx: &App,
) -> Stateful<Div> {
    let (text, bg, border) = if action.primary {
        (t.button_primary_fg, t.button_primary_bg, t.button_primary_bg)
    } else if action.destructive {
        (t.error, t.bg_primary, t.border)
    } else {
        (t.text_primary, t.bg_primary, t.border)
    };
    div()
        .id(SharedString::from(id))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(bg))
        .text_size(ui_text_md(cx))
        .text_color(rgb(text))
        .when(busy, |b| b.opacity(0.5))
        .when(!busy, |b| b.cursor_pointer().hover(|s| s.opacity(0.85)))
        .children(action_icon(action).map(|path| svg().path(path).size(px(13.0)).text_color(rgb(text))))
        .child(action.label.clone())
}

fn small_button(id: SharedString, label: String, t: &ThemeColors, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .cursor_pointer()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(rgb(t.border))
        .hover(|s| s.bg(rgb(t.bg_hover)))
        .text_size(ui_text_sm(cx))
        .text_color(rgb(t.text_secondary))
        .child(label)
}

/// One field of an action's form.
pub(crate) fn form_field(
    at: &At,
    input: &ExtInput,
    field: &Field,
    t: &ThemeColors,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let label = if input.required {
        format!("{} *", input.label)
    } else {
        input.label.clone()
    };
    let control: AnyElement = match field {
        Field::Text(state) => input_container(t, None)
            .px(px(8.0))
            .py(px(4.0))
            .when(input.kind == InputKind::Multiline, |d| d.min_h(px(72.0)))
            .child(SimpleInput::new(state).text_size(ui_text_md(cx)))
            .into_any_element(),
        Field::Toggle(on) => {
            let on = *on;
            let at = at.clone();
            toggle_switch(at.id("toggle"), on, t)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some((_, Field::Toggle(value))) = this.field_mut(&at) {
                        *value = !on;
                        cx.notify();
                    }
                }))
                .into_any_element()
        }
        Field::File(selection) => render_file_input(at, input, selection.as_ref(), t, cx),
        Field::Select(chosen) => h_flex()
            .flex_wrap()
            .gap(px(4.0))
            .children(input.options.iter().enumerate().map(|(i, option)| {
                let active = i == *chosen;
                let at = at.clone();
                div()
                    .id(at.id(&format!("select-{i}")))
                    .cursor_pointer()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(rgb(if active { t.border_active } else { t.border }))
                    .when(active, |d| d.bg(rgb(t.bg_selection)))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_primary))
                    .child(option.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some((_, Field::Select(value))) = this.field_mut(&at) {
                            *value = i;
                            cx.notify();
                        }
                    }))
            }))
            .into_any_element(),
    };
    v_flex()
        .gap(px(4.0))
        .child(
            div()
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_muted))
                .child(label),
        )
        .child(control)
        .into_any_element()
}

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn render_file_input(
    at: &At,
    input: &ExtInput,
    selection: Option<&crate::pane::FileSelection>,
    t: &ThemeColors,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let is_image = input.kind == InputKind::Image;
    let (dropped, cleared, pasted, picked) = (at.clone(), at.clone(), at.clone(), at.clone());
    let hint = input.placeholder.clone().unwrap_or_else(|| {
        if is_image {
            "Drop a screenshot here, paste from clipboard, or choose an image".to_string()
        } else {
            "Drop a file here, paste from clipboard, or choose a file".to_string()
        }
    });

    let mut zone = v_flex()
        .id(at.id("file-zone"))
        .gap(px(8.0))
        .p(px(10.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(rgb(t.border))
        .bg(rgb(t.bg_primary))
        .on_drop(cx.listener(move |this, paths: &ExternalPaths, _window, cx| {
            if let Some(first) = paths.paths().first() {
                this.set_file_from_path(dropped.clone(), first.clone(), cx);
            }
        }));

    if let Some(sel) = selection {
        if let Some(preview) = &sel.preview {
            zone = zone.child(
                div()
                    .w_full()
                    .h(px(140.0))
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .bg(rgb(t.bg_secondary))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        img(preview.clone())
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        }
        zone = zone.child(
            h_flex()
                .gap(px(8.0))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_primary))
                        .child(format!("{} ({})", sel.filename, format_bytes(sel.size_bytes))),
                )
                .child(
                    small_button(
                        at.id("file-clear"),
                        "Clear".into(),
                        t,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.clear_file(&cleared, cx))),
                ),
        );
    } else {
        zone = zone.child(
            div()
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_muted))
                .child(hint),
        );
    }

    zone = zone.child(
        h_flex()
            .gap(px(6.0))
            .child(
                small_button(
                    at.id("file-paste"),
                    "Paste clipboard".into(),
                    t,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.paste_file_from_clipboard(&pasted, cx);
                })),
            )
            .child(
                small_button(
                    at.id("file-pick"),
                    if is_image {
                        "Choose image…".into()
                    } else {
                        "Choose file…".into()
                    },
                    t,
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_file(&picked, window, cx);
                })),
            ),
    );

    zone.into_any_element()
}

/// Draws node `index` and what it contains. `visited` guards against a view
/// that refers back to a node it is inside.
pub fn node(
    pane: &mut ExtensionPane,
    ext: &ClientExtension,
    view: &ExtView,
    index: u32,
    badges: &HashMap<String, AgentBadge>,
    visited: &mut HashSet<u32>,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let t = theme(cx);
    if !visited.insert(index) {
        return div().into_any_element();
    }
    let Some(current) = view.node(index) else {
        return div().into_any_element();
    };
    let children = |pane: &mut ExtensionPane,
                        ids: &[u32],
                        visited: &mut HashSet<u32>,
                        cx: &mut Context<ExtensionPane>| {
        ids.iter()
            .map(|&child| node(pane, ext, view, child, badges, visited, cx))
            .collect::<Vec<_>>()
    };
    let element = match current {
        ExtNode::Text { text, style, tone } => {
            let color = tone.map(|tone| tone_color(tone, &t)).unwrap_or(match style {
                TextStyle::Muted => t.text_muted,
                TextStyle::Heading => t.text_primary,
                _ => t.text_secondary,
            });
            let id = SharedString::from(format!("ext-text-{index}"));
            let d = div().text_color(rgb(color)).child(linked_text(id, text, &t));
            match style {
                TextStyle::Heading => d
                    .text_size(ui_text(15.0, cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .pt(px(4.0)),
                TextStyle::Code => code_line(text.clone(), &t, cx),
                TextStyle::Muted => d.text_size(ui_text_ms(cx)),
                _ => d.text_size(ui_text_md(cx)),
            }
            .into_any_element()
        }
        ExtNode::Badge { badge: b } => h_flex().child(badge(b, &t, cx)).into_any_element(),
        ExtNode::Badges { badges: bs } => h_flex()
            .flex_wrap()
            .gap(px(4.0))
            .children(bs.iter().map(|b| badge(b, &t, cx)))
            .into_any_element(),
        ExtNode::Table { table } => render_table(pane, ext, table, badges, cx),
        ExtNode::Detail { detail } => {
            render_detail(pane, &format!("ext-detail-{index}"), detail, cx).into_any_element()
        }
        ExtNode::Tree { tree } => render_tree(pane, tree, &t, cx),
        ExtNode::Board { board } => render_board(pane, ext, board, badges, cx),
        ExtNode::Form { form } => div()
            .p(px(12.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(rgb(t.border))
            .bg(rgb(t.bg_secondary))
            .child(render_form(pane, ext, form.id.clone(), form, Vec::new(), cx))
            .into_any_element(),
        ExtNode::Markdown { text } => render_markdown(pane, text, cx),
        ExtNode::Image { image } => {
            render_image(pane, &image.path, image.rev.as_deref(), image.caption.as_deref(), cx)
        }
        ExtNode::Progress { progress } => render_progress(progress, &t, cx),
        ExtNode::Tabs { id, tabs } => {
            let Some(shown) = pane
                .tabs
                .get(id)
                .and_then(|chosen| tabs.iter().find(|tab| tab.id == *chosen))
                .or(tabs.first())
            else {
                visited.remove(&index);
                return div().into_any_element();
            };
            v_flex()
                .gap(px(12.0))
                .child(render_tab_bar(id, tabs, &shown.id, &t, cx))
                .children(children(pane, &[shown.child], visited, cx))
                .into_any_element()
        }
        ExtNode::BarChart { chart } => render_bar_chart(chart, &t, cx),
        ExtNode::LineChart { chart } => render_line_chart(chart, &t, cx),
        ExtNode::Stats { stats } => render_stats(stats, &t, cx),
        ExtNode::Actions { actions } => {
            let busy = pane.running.is_some();
            h_flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(actions.iter().filter_map(|id| ext.ext.action(id)).map(|action| {
                    let id = action.id.clone();
                    action_button(format!("ext-view-action-{id}"), action, busy, &t, cx).when(!busy, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.start_action(&id, Vec::new(), cx)
                        }))
                    })
                }))
                .into_any_element()
        }
        ExtNode::Loading { text } => loading(text, &t, cx),
        ExtNode::Empty { text } => okena_ui::empty_state::empty_state(text.clone(), &t, cx).into_any_element(),
        ExtNode::Error { text } => div()
            .p(px(10.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(rgb(t.error))
            .text_size(ui_text_md(cx))
            .text_color(rgb(t.error))
            .child(text.clone())
            .into_any_element(),
        ExtNode::Stack { children: ids } => v_flex()
            .gap(px(12.0))
            .children(children(pane, ids, visited, cx))
            .into_any_element(),
        ExtNode::Columns { children: ids } => h_flex()
            .items_start()
            .gap(px(16.0))
            .children(
                children(pane, ids, visited, cx)
                    .into_iter()
                    .map(|child| div().flex_1().min_w_0().child(child)),
            )
            .into_any_element(),
        ExtNode::Section {
            title,
            children: ids,
            collapsible,
            collapsed,
        } => {
            // By title rather than place, so a section keeps its state when
            // the view around it changes; counts in it come and go.
            let key: String = title.chars().filter(|c| !c.is_ascii_digit()).collect();
            let open = !*collapsible || !pane.sections.get(&key).copied().unwrap_or(*collapsed);
            let collapsible = *collapsible;
            let default_collapsed = *collapsed;
            let header = h_flex()
                .id(SharedString::from(format!("ext-section-{index}")))
                .gap(px(4.0))
                .when(collapsible, |h| {
                    h.cursor_pointer()
                        .child(expand_toggle(
                            SharedString::from(format!("ext-section-toggle-{index}")),
                            open,
                            true,
                            &t,
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let collapsed = this.sections.entry(key.clone()).or_insert(default_collapsed);
                            *collapsed = !*collapsed;
                            cx.notify();
                        }))
                })
                .child(
                    div()
                        .text_size(ui_text_md(cx))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.text_primary))
                        .child(title.clone()),
                );
            v_flex()
                .gap(px(8.0))
                .child(header)
                .when(open, |d| d.children(children(pane, ids, visited, cx)))
                .into_any_element()
        }
        ExtNode::Unknown => div()
            .text_size(ui_text_ms(cx))
            .text_color(rgb(t.text_muted))
            .child("This part of the view needs a newer okena.")
            .into_any_element(),
    };
    visited.remove(&index);
    element
}

/// A detail pane in the view itself, labels beside their values.
fn render_detail(
    pane: &mut ExtensionPane,
    id: &str,
    detail: &ExtDetail,
    cx: &mut Context<ExtensionPane>,
) -> Div {
    let t = theme(cx);
    let fields: Vec<_> = detail
        .fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let value = render_value(pane, format!("{id}-{i}"), f, cx);
            h_flex()
                .items_start()
                .gap(px(12.0))
                .child(
                    div()
                        .w(px(140.0))
                        .flex_shrink_0()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_muted))
                        .child(f.label.clone()),
                )
                .child(div().flex_1().min_w_0().child(value))
        })
        .collect();
    v_flex()
        .gap(px(6.0))
        .p(px(12.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(rgb(t.border))
        .bg(rgb(t.bg_secondary))
        .when_some(detail.title.clone(), |d, title| {
            d.child(
                div()
                    .text_size(ui_text_md(cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.text_primary))
                    .child(title),
            )
        })
        .children(fields)
}

fn render_tab_bar(
    id: &str,
    tabs: &[ExtTab],
    shown: &str,
    t: &ThemeColors,
    cx: &mut Context<ExtensionPane>,
) -> Div {
    let labels: Vec<String> = tabs
        .iter()
        .map(|tab| match &tab.count {
            Some(count) => format!("{}  {count}", tab.label),
            None => tab.label.clone(),
        })
        .collect();
    let segments: Vec<Segment> = tabs
        .iter()
        .zip(&labels)
        .map(|(tab, label)| Segment {
            id: SharedString::from(tab.id.clone()),
            label,
            selected: tab.id == shown,
            disabled: false,
            tooltip: None,
        })
        .collect();
    let ids: Vec<String> = tabs.iter().map(|tab| tab.id.clone()).collect();
    let (pane, tabs_id) = (cx.entity(), id.to_string());
    let bar = segmented_control(&format!("ext-tabs-{id}"), &segments, t, cx, move |i, _, cx| {
        let Some(tab) = ids.get(i).cloned() else { return };
        pane.update(cx, |this, cx| {
            this.tabs.insert(tabs_id.clone(), tab);
            this.opened = None;
            cx.notify();
        });
    });
    // On its own row, no wider than its tabs.
    h_flex().child(bar)
}

fn render_progress(bars: &[ExtProgress], t: &ThemeColors, cx: &App) -> AnyElement {
    v_flex()
        .gap(px(8.0))
        .children(bars.iter().map(|bar| {
            let color = tone_color(bar.tone.unwrap_or(Tone::Info), t);
            h_flex()
                .gap(px(10.0))
                .child(
                    div()
                        .w(px(140.0))
                        .flex_shrink_0()
                        .truncate()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_secondary))
                        .child(bar.label.clone()),
                )
                .child(div().flex_1().child(metric_bar(bar.value as f32, color, t).h(px(6.0))))
                .child(
                    div()
                        .min_w(px(44.0))
                        .flex()
                        .justify_end()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_primary))
                        .child(
                            bar.hint
                                .clone()
                                .unwrap_or_else(|| format!("{:.0}%", bar.value * 100.0)),
                        ),
                )
        }))
        .into_any_element()
}

/// What a cell of `kind` shows.
fn cell_content(kind: ColumnKind, cell: &ExtCell, char_width: f32, t: &ThemeColors, cx: &App) -> AnyElement {
    let text = div()
        .truncate()
        .text_color(rgb(cell.tone.map_or(t.text_primary, |tone| tone_color(tone, t))))
        .child(cell.text.clone());
    match kind {
        _ if cell.text.is_empty() && cell.number.is_none() => div().into_any_element(),
        ColumnKind::Badge => h_flex()
            .child(
                badge(
                    &ExtBadge {
                        label: cell.text.clone(),
                        tone: cell.tone.unwrap_or_default(),
                    },
                    t,
                    cx,
                )
                .flex_shrink(1.0)
                .min_w_0()
                .truncate(),
            )
            .into_any_element(),
        ColumnKind::Progress => {
            let share = cell.number.unwrap_or(0.0) as f32;
            let color = tone_color(cell.tone.unwrap_or(Tone::Info), t);
            h_flex()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px((BAR_CHARS - 1.0) * char_width))
                        .flex_shrink_0()
                        .child(metric_bar(share, color, t).h(px(5.0))),
                )
                .child(text)
                .into_any_element()
        }
        ColumnKind::Avatar => h_flex()
            .gap(px(6.0))
            .child(avatar(&cell.text, cx))
            .child(text.min_w_0())
            .into_any_element(),
        _ => text.into_any_element(),
    }
}

/// A coloured initial, the same one for the same name everywhere.
fn avatar(name: &str, cx: &App) -> Div {
    let initial = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default();
    div()
        .size(px(18.0))
        .flex_shrink_0()
        .rounded_full()
        .bg(identity_color(name, 0.25))
        .flex()
        .items_center()
        .justify_center()
        .text_size(ui_text_sm(cx))
        .text_color(identity_color(name, 1.0))
        .child(initial)
}

/// Gives a cell, or its header, its column's width.
fn sized<E: Styled>(el: E, width: Width, char_width: f32) -> E {
    match width {
        Width::Fixed(chars) => el.w(px(chars * char_width)).flex_shrink(1.0).min_w_0(),
        Width::Flex(share) => el.flex_1().flex_grow(share).min_w(px(110.0)),
    }
}

fn checkbox(id: SharedString, checked: bool, t: &ThemeColors) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .cursor_pointer()
        .size(px(14.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(rgb(if checked { t.border_active } else { t.border }))
        .when(checked, |d| d.bg(rgb(t.border_active)))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.0))
        .text_color(rgb(0xffffff))
        .when(checked, |d| d.child("✓"))
}

fn render_table(
    pane: &mut ExtensionPane,
    ext: &ClientExtension,
    table: &ExtTable,
    badges: &HashMap<String, AgentBadge>,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let t = theme(cx);
    let tid = table.id.clone();
    let filter = pane.filter_input(
        &tid,
        table.filter_placeholder.as_deref().unwrap_or("Filter rows"),
        cx,
    );
    let state: TableState = pane.tables.get(&tid).cloned().unwrap_or_default();
    let groups = arrange(table, &state);
    let visible: Vec<String> = groups
        .iter()
        .flat_map(|g| g.rows.iter().map(|&i| table.rows[i].id.clone()))
        .collect();
    let group_column = state.group_column(table).map(str::to_string);
    let sort = state.sort_column(table).map(|(c, d)| (c.to_string(), d));
    let busy = pane.running.is_some();
    let shown = shown_columns(table, group_column.as_deref());
    let widths = column_widths(table, &shown);
    // About the average width of a character in the interface font.
    let char_width = f32::from(ui_text_md(cx)) * 0.56;
    pane.shown_tables.push((tid.clone(), visible.clone()));
    let selectable = !table.bulk_actions.is_empty();

    // ── Toolbar: filter, grouping, bulk actions ──
    let groupable: Vec<_> = table.columns.iter().filter(|c| c.groupable).collect();
    let mut toolbar = h_flex()
        .gap(px(8.0))
        .flex_wrap()
        .child(
            input_container(&t, None)
                .w(px(240.0))
                .px(px(8.0))
                .py(px(3.0))
                .child(SimpleInput::new(&filter).text_size(ui_text_md(cx))),
        );
    if !groupable.is_empty() {
        let mut group_row = h_flex().gap(px(4.0)).child(
            div()
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_muted))
                .child("Group by"),
        );
        let options = std::iter::once((None, "None".to_string()))
            .chain(groupable.iter().map(|c| (Some(c.key.clone()), c.label.clone())));
        for (key, label) in options {
            let active = group_column == key;
            let table_id = tid.clone();
            group_row = group_row.child(
                small_button(
                    SharedString::from(format!("ext-{tid}-group-{}", key.as_deref().unwrap_or("none"))),
                    label,
                    &t,
                    cx,
                )
                .when(active, |b| b.bg(rgb(t.bg_selection)).text_color(rgb(t.text_primary)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let state = this.tables.entry(table_id.clone()).or_default();
                    state.group_by = Some(key.clone());
                    state.collapsed_groups.clear();
                    cx.notify();
                })),
            );
        }
        toolbar = toolbar.child(group_row);
    }
    if selectable && !state.selected.is_empty() {
        let selected: Vec<String> = state.selected.iter().cloned().collect();
        let count = selected.len();
        let mut bulk = h_flex().gap(px(6.0)).child(
            div()
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_muted))
                .child(format!("{count} selected")),
        );
        for action in table.bulk_actions.iter().filter_map(|id| ext.ext.action(id)) {
            let id = action.id.clone();
            let items = selected.clone();
            let enabled = !busy;
            bulk = bulk.child(
                small_button(
                    SharedString::from(format!("ext-{tid}-bulk-{id}")),
                    action.label.clone(),
                    &t,
                    cx,
                )
                .when(action.destructive, |b| b.text_color(rgb(t.error)))
                .when(!enabled, |b| b.opacity(0.4))
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.start_action(&id, items.clone(), cx)
                    }))
                }),
            );
        }
        toolbar = toolbar.child(div().flex_1()).child(bulk);
    }

    // ── Header row ──
    let all_selected = !visible.is_empty() && visible.iter().all(|id| state.selected.contains(id));
    let mut header = h_flex()
        .px(px(8.0))
        .py(px(6.0))
        .gap(px(8.0))
        .border_b_1()
        .border_color(rgb(t.border))
        .text_size(ui_text_ms(cx))
        .text_color(rgb(t.text_muted));
    if selectable {
        let table_id = tid.clone();
        let visible = visible.clone();
        header = header.child(
            checkbox(SharedString::from(format!("ext-{tid}-select-all")), all_selected, &t)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let state = this.tables.entry(table_id.clone()).or_default();
                    if all_selected {
                        for id in &visible {
                            state.selected.remove(id);
                        }
                    } else {
                        state.selected.extend(visible.iter().cloned());
                    }
                    cx.notify();
                })),
        );
    }
    let table_default = default_sort(table);
    for (&ci, &width) in shown.iter().zip(&widths) {
        let column = &table.columns[ci];
        let arrow = match &sort {
            Some((c, false)) if c == &column.key => " ▲",
            Some((c, true)) if c == &column.key => " ▼",
            _ => "",
        };
        let cell = div()
            .id(SharedString::from(format!("ext-{tid}-col-{}", column.key)))
            .truncate()
            .when(column.kind == ColumnKind::Number, |d| d.flex().justify_end())
            .child(format!("{}{arrow}", column.label));
        let cell = sized(cell, width, char_width);
        let cell = if column.sortable {
            let key = column.key.clone();
            let table_id = tid.clone();
            let table_default = table_default.clone();
            cell.cursor_pointer()
                .hover(|s| s.text_color(rgb(t.text_primary)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tables
                        .entry(table_id.clone())
                        .or_default()
                        .cycle_sort(table_default.clone(), &key);
                    cx.notify();
                }))
        } else {
            cell
        };
        header = header.child(cell);
    }
    if !badges.is_empty() {
        header = header.child(div().w(px(90.0)));
    }

    // ── Rows, grouped ──
    let mut body = v_flex();
    let mut drawn = 0usize;
    let total: usize = groups.iter().map(|g| g.rows.len()).sum();
    for group in &groups {
        if let Some(label) = &group.label {
            let collapsed = state.collapsed_groups.contains(label);
            let table_id = tid.clone();
            let label_key = label.clone();
            body = body.child(
                h_flex()
                    .id(SharedString::from(format!("ext-{tid}-group-row-{label}")))
                    .cursor_pointer()
                    .px(px(8.0))
                    .py(px(5.0))
                    .gap(px(6.0))
                    .bg(rgb(t.bg_secondary))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .child(expand_toggle(
                        SharedString::from(format!("ext-{tid}-group-toggle-{label}")),
                        !collapsed,
                        true,
                        &t,
                    ))
                    .child(
                        div()
                            .text_size(ui_text_md(cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child(if label.is_empty() { "(none)".to_string() } else { label.clone() }),
                    )
                    .child(
                        div()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(group.rows.len().to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let state = this.tables.entry(table_id.clone()).or_default();
                        if !state.collapsed_groups.remove(&label_key) {
                            state.collapsed_groups.insert(label_key.clone());
                        }
                        cx.notify();
                    })),
            );
            if collapsed {
                continue;
            }
        }
        for &i in &group.rows {
            if drawn >= MAX_DRAWN_ROWS {
                break;
            }
            drawn += 1;
            let row = &table.rows[i];
            let row_id = row.id.clone();
            let selected = state.selected.contains(&row.id);
            let focused = state.focused.as_deref() == Some(row.id.as_str());
            let opened = pane.opened.as_ref().is_some_and(|o| o.owner == tid && o.item == row.id);
            let actions = offered(&table.row_actions, row.actions.as_deref(), |id| ext.ext.action(id));
            let group_name = SharedString::from(format!("ext-{tid}-row-group-{}", row.id));
            let (click_table, click_row) = (tid.clone(), row_id.clone());
            let mut line = h_flex()
                .id(SharedString::from(format!("ext-{tid}-row-{}", row.id)))
                .group(group_name.clone())
                .relative()
                .px(px(8.0))
                .py(px(5.0))
                .gap(px(8.0))
                .border_b_1()
                .border_color(with_alpha(t.border, 0.5))
                .when(focused || opened, |d| d.bg(rgb(t.bg_selection)))
                .when(!focused && !opened, |d| d.hover(|s| s.bg(rgb(t.bg_hover))))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.active_table = Some(click_table.clone());
                    this.tables.entry(click_table.clone()).or_default().focused = Some(click_row.clone());
                    this.toggle_opened(&click_table, &click_row, cx);
                }));
            if !actions.is_empty() {
                let (table_id, row_id) = (tid.clone(), row_id.clone());
                line = line.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.open_menu(&table_id, &row_id, event.position, cx);
                    }),
                );
            }
            if focused && pane.reveal_cursor {
                line = line.child(reveal(pane, cx));
            }
            if selectable {
                let table_id = tid.clone();
                let row_id = row_id.clone();
                line = line.child(
                    checkbox(SharedString::from(format!("ext-{tid}-check-{}", row.id)), selected, &t)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.tables.entry(table_id.clone()).or_default().toggle_selected(&row_id);
                            cx.notify();
                        })),
                );
            }
            let blank = ExtCell::default();
            for (&ci, &width) in shown.iter().zip(&widths) {
                let column = &table.columns[ci];
                let cell = row.cells.get(ci).unwrap_or(&blank);
                line = line.child(sized(
                    div()
                        .text_size(ui_text_md(cx))
                        .overflow_hidden()
                        .when(column.kind == ColumnKind::Number, |d| d.flex().justify_end())
                        .child(cell_content(column.kind, cell, char_width, &t, cx)),
                    width,
                    char_width,
                ));
            }
            if !badges.is_empty() {
                let cell = match badges.get(&row.id) {
                    Some(agent) => {
                        let project_id = agent.project_id.clone();
                        agent_badge(agent, SharedString::from(format!("ext-{tid}-agent-{}", row.id)), cx)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_session(project_id.clone(), cx)
                            }))
                            .into_any_element()
                    }
                    None => div().into_any_element(),
                };
                line = line.child(div().w(px(90.0)).flex().justify_end().child(cell));
            }
            if !actions.is_empty() {
                let bg = if focused || opened { t.bg_selection } else { t.bg_hover };
                line = line.child(
                    row_buttons(&tid, &row_id, &actions, busy, &t, cx)
                        .absolute()
                        .top_0()
                        .bottom_0()
                        // Beside an agent's badge, which stays clickable.
                        .right(px(if badges.contains_key(&row.id) { 102.0 } else { 4.0 }))
                        .bg(rgb(bg))
                        .invisible()
                        .group_hover(group_name, |s| s.visible()),
                );
            }
            body = body.child(line);
        }
    }
    if total == 0 {
        let text = if state.filter.trim().is_empty() {
            table.empty_text.clone().unwrap_or_else(|| "No rows".into())
        } else {
            "No rows match the filter".into()
        };
        body = body.child(okena_ui::empty_state::empty_state(text, &t, cx));
    } else if drawn < total && groups.iter().all(|g| g.label.is_none() || !state.collapsed_groups.contains(g.label.as_deref().unwrap_or(""))) {
        body = body.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_muted))
                .child(format!("Showing {drawn} of {total} rows; filter to narrow them down.")),
        );
    }

    v_flex()
        .gap(px(8.0))
        .child(toolbar)
        .child(
            v_flex()
                .rounded(px(6.0))
                .border_1()
                .border_color(rgb(t.border))
                .child(header)
                .child(body),
        )
        .into_any_element()
}

/// The buttons over the end of a row while the pointer is on it: its first
/// actions, and a menu when there are more.
fn row_buttons(
    table: &str,
    row: &str,
    actions: &[&ExtActionDef],
    busy: bool,
    t: &ThemeColors,
    cx: &mut Context<ExtensionPane>,
) -> Div {
    // A menu for a single action would only be a click more.
    let shown = if actions.len() == ROW_BUTTONS + 1 { ROW_BUTTONS + 1 } else { ROW_BUTTONS };
    let mut buttons = h_flex().items_center().gap(px(4.0)).pl(px(8.0)).pr(px(4.0));
    for action in actions.iter().take(shown) {
        let (id, row_id) = (action.id.clone(), row.to_string());
        let color = if action.destructive {
            t.error
        } else if action.primary {
            t.text_primary
        } else {
            t.text_secondary
        };
        buttons = buttons.child(
            small_button(
                SharedString::from(format!("ext-{table}-row-{row}-{id}")),
                action.label.clone(),
                t,
                cx,
            )
            .bg(rgb(t.bg_primary))
            .text_color(rgb(color))
            .when(action.primary, |b| b.border_color(rgb(t.border_active)))
            .when(busy, |b| b.opacity(0.4))
            .when(!busy, |b| {
                b.on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.start_action(&id, vec![row_id.clone()], cx)
                }))
            }),
        );
    }
    if actions.len() > shown {
        let (table_id, row_id) = (table.to_string(), row.to_string());
        buttons = buttons.child(
            icon_button_sized(
                SharedString::from(format!("ext-{table}-row-{row}-more")),
                "icons/more-horizontal.svg",
                22.0,
                14.0,
                t,
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.open_menu(&table_id, &row_id, event.position(), cx);
            })),
        );
    }
    buttons
}

/// Scrolls the pane to the row it is drawn in, once.
fn reveal(pane: &ExtensionPane, cx: &mut Context<ExtensionPane>) -> AnyElement {
    let (scroll, entity) = (pane.scroll.clone(), cx.entity().downgrade());
    canvas(
        move |row, window, _| {
            let shown = scroll.bounds();
            let above = shown.top() - row.top();
            let below = row.bottom() - shown.bottom();
            let shift = if above > px(0.0) {
                above + px(8.0)
            } else if below > px(0.0) {
                -(below + px(8.0))
            } else {
                px(0.0)
            };
            if shift != px(0.0) {
                scroll.set_offset(scroll.offset() + point(px(0.0), shift));
            }
            window.on_next_frame(move |_, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.reveal_cursor = false;
                    cx.notify();
                });
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

pub(crate) fn agent_badge(agent: &AgentBadge, id: SharedString, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(8.0))
        .bg(with_alpha(agent.color, 0.18))
        .border_1()
        .border_color(with_alpha(agent.color, 0.5))
        .hover(|s| s.bg(with_alpha(agent.color, 0.3)))
        .text_size(ui_text_sm(cx))
        .text_color(rgb(agent.color))
        .child(format!("● {}", agent.label))
}

fn render_tree(
    pane: &mut ExtensionPane,
    tree: &ExtTree,
    t: &ThemeColors,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let id = tree.id.clone();
    if tree.roots.is_empty() {
        return okena_ui::empty_state::empty_state(
            tree.empty_text.clone().unwrap_or_else(|| "Nothing here".into()),
            t,
            cx,
        )
        .into_any_element();
    }
    let selected = pane.trees.get(&id).and_then(|s| s.selected.clone());
    let mut rows = Vec::new();
    let mut stack: Vec<(u32, usize)> = tree.roots.iter().rev().map(|&r| (r, 0)).collect();
    let mut seen = HashSet::new();
    while let Some((index, depth)) = stack.pop() {
        if rows.len() >= MAX_DRAWN_ROWS || !seen.insert(index) {
            continue;
        }
        let Some(item) = tree.items.get(index as usize) else {
            continue;
        };
        let open = pane
            .trees
            .get(&id)
            .and_then(|s| s.toggled.get(&item.id).copied())
            .unwrap_or(item.expanded);
        let has_children = !item.children.is_empty();
        let is_selected = selected.as_deref() == Some(item.id.as_str());
        let tree_id = id.clone();
        let item_id = item.id.clone();
        let default_open = item.expanded;
        rows.push(
            h_flex()
                .id(SharedString::from(format!("ext-tree-{id}-{index}")))
                .cursor_pointer()
                .pl(px(8.0 + depth as f32 * 16.0))
                .pr(px(8.0))
                .py(px(3.0))
                .gap(px(6.0))
                .when(is_selected, |d| d.bg(rgb(t.bg_selection)))
                .when(!is_selected, |d| d.hover(|s| s.bg(rgb(t.bg_hover))))
                .child(expand_toggle(
                    SharedString::from(format!("ext-tree-{id}-toggle-{index}")),
                    open,
                    has_children,
                    t,
                ))
                .child(
                    div()
                        .text_size(ui_text_md(cx))
                        .text_color(rgb(t.text_primary))
                        .child(item.label.clone()),
                )
                .when_some(item.hint.clone(), |d, hint| {
                    d.child(
                        div()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(hint),
                    )
                })
                .when_some(item.badge.as_ref(), |d, b| d.child(badge(b, t, cx)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let state = this.trees.entry(tree_id.clone()).or_default();
                    if has_children {
                        let now = state.toggled.get(&item_id).copied().unwrap_or(default_open);
                        state.toggled.insert(item_id.clone(), !now);
                    }
                    state.selected = Some(item_id.clone());
                    cx.notify();
                }))
                .into_any_element(),
        );
        if open {
            for &child in item.children.iter().rev() {
                stack.push((child, depth + 1));
            }
        }
    }
    let list = v_flex()
        .py(px(4.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(rgb(t.border))
        .children(rows);
    if !tree.show_detail {
        return list.into_any_element();
    }
    let detail = selected
        .and_then(|sel| tree.items.iter().find(|i| i.id == sel))
        .map(|item| {
            render_detail(
                pane,
                &format!("ext-tree-{id}-detail-{}", item.id),
                &ExtDetail {
                    title: Some(item.label.clone()),
                    fields: item.detail.clone(),
                },
                cx,
            )
            .into_any_element()
        })
        .unwrap_or_else(|| {
            div()
                .p(px(12.0))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_muted))
                .child("Select an item to see its details.")
                .into_any_element()
        });
    h_flex()
        .items_start()
        .gap(px(12.0))
        .child(div().flex_1().min_w_0().child(list))
        .child(div().w(px(340.0)).flex_shrink_0().child(detail))
        .into_any_element()
}

fn chart_frame(title: Option<&str>, body: AnyElement, t: &ThemeColors, cx: &App) -> AnyElement {
    v_flex()
        .gap(px(8.0))
        .p(px(12.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(rgb(t.border))
        .when_some(title.map(str::to_string), |d, title| {
            d.child(
                div()
                    .text_size(ui_text_md(cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.text_primary))
                    .child(title),
            )
        })
        .child(body)
        .into_any_element()
}

fn format_value(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e12 {
        format!("{}", value as i64)
    } else {
        format!("{value:.2}")
    }
}

/// Horizontal bars, one row per point, one group per series.
fn render_bar_chart(chart: &ExtChart, t: &ThemeColors, cx: &App) -> AnyElement {
    let max = chart
        .series
        .iter()
        .flat_map(|s| s.points.iter().map(|p| p.value))
        .fold(0.0_f64, f64::max);
    let mut body = v_flex().gap(px(4.0));
    for (si, series) in chart.series.iter().enumerate() {
        let color = series_color(si, t);
        if chart.series.len() > 1 {
            body = body.child(
                div()
                    .pt(px(4.0))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(color))
                    .child(series.label.clone()),
            );
        }
        for point in &series.points {
            let fraction = if max > 0.0 { (point.value / max).clamp(0.0, 1.0) } else { 0.0 };
            body = body.child(
                h_flex()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(140.0))
                            .flex_shrink_0()
                            .truncate()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_secondary))
                            .child(point.label.clone()),
                    )
                    .child(
                        div().flex_1().h(px(12.0)).child(
                            div()
                                .h_full()
                                .w(relative(fraction.max(0.005) as f32))
                                .rounded(px(2.0))
                                .bg(rgb(color)),
                        ),
                    )
                    .child(
                        div()
                            .w(px(64.0))
                            .flex()
                            .justify_end()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_primary))
                            .child(format_value(point.value)),
                    ),
            );
        }
    }
    chart_frame(chart.title.as_deref(), body.into_any_element(), t, cx)
}

/// Lines over a shared x axis of point positions, painted on a canvas.
fn render_line_chart(chart: &ExtChart, t: &ThemeColors, cx: &App) -> AnyElement {
    let series: Vec<(u32, Vec<f64>)> = chart
        .series
        .iter()
        .enumerate()
        .map(|(i, s)| (series_color(i, t), s.points.iter().map(|p| p.value).collect()))
        .collect();
    let (min, max) = series
        .iter()
        .flat_map(|(_, values)| values.iter().copied())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let (min, max) = if min.is_finite() { (min, max) } else { (0.0, 0.0) };
    let span = if max > min { max - min } else { 1.0 };
    let grid = t.border;
    let plot = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            for line in 0..=2 {
                let y = oy + h * line as f32 / 2.0;
                stroke(window, grid, 1.0, |b| {
                    b.move_to(point(px(ox), px(y)));
                    b.line_to(point(px(ox + w), px(y)));
                });
            }
            for (color, values) in &series {
                if values.len() < 2 {
                    continue;
                }
                let step = w / (values.len() - 1) as f32;
                stroke(window, *color, 2.0, |b| {
                    for (i, v) in values.iter().enumerate() {
                        let x = ox + step * i as f32;
                        let y = oy + h - (((v - min) / span) as f32) * h;
                        if i == 0 {
                            b.move_to(point(px(x), px(y)));
                        } else {
                            b.line_to(point(px(x), px(y)));
                        }
                    }
                });
            }
        },
    )
    .w_full()
    .h(px(140.0));
    let first = chart.series.first().and_then(|s| s.points.first()).map(|p| p.label.clone());
    let last = chart.series.first().and_then(|s| s.points.last()).map(|p| p.label.clone());
    let legend = h_flex().gap(px(12.0)).children(chart.series.iter().enumerate().map(|(i, s)| {
        h_flex()
            .gap(px(4.0))
            .child(div().size(px(8.0)).rounded_full().bg(rgb(series_color(i, t))))
            .child(
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_secondary))
                    .child(s.label.clone()),
            )
    }));
    let body = v_flex()
        .gap(px(4.0))
        .child(
            h_flex()
                .justify_between()
                .text_size(ui_text_sm(cx))
                .text_color(rgb(t.text_muted))
                .child(format!("max {}", format_value(max)))
                .child(format!("min {}", format_value(min))),
        )
        .child(plot)
        .child(
            h_flex()
                .justify_between()
                .text_size(ui_text_sm(cx))
                .text_color(rgb(t.text_muted))
                .child(first.unwrap_or_default())
                .child(last.unwrap_or_default()),
        )
        .child(legend);
    chart_frame(chart.title.as_deref(), body.into_any_element(), t, cx)
}

fn stroke(window: &mut Window, color: u32, width: f32, build: impl FnOnce(&mut PathBuilder)) {
    let options = StrokeOptions::default()
        .with_line_width(width)
        .with_line_join(lyon::path::LineJoin::Round)
        .with_line_cap(lyon::path::LineCap::Round);
    let mut builder = PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(options));
    build(&mut builder);
    if let Ok(path) = builder.build() {
        window.paint_path(path, rgb(color));
    }
}

fn render_stats(stats: &[ExtStat], t: &ThemeColors, cx: &App) -> AnyElement {
    h_flex()
        .flex_wrap()
        .gap(px(10.0))
        .children(stats.iter().map(|s| {
            v_flex()
                .min_w(px(120.0))
                .p(px(12.0))
                .gap(px(2.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(rgb(t.border))
                .bg(rgb(t.bg_secondary))
                .child(
                    div()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_muted))
                        .child(s.label.clone()),
                )
                .child(
                    h_flex()
                        .items_end()
                        .justify_between()
                        .gap(px(14.0))
                        .child(
                            div()
                                .text_size(ui_text(22.0, cx))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(s.tone.map_or(t.text_primary, |tone| tone_color(tone, t))))
                                .child(s.value.clone()),
                        )
                        .when(!s.trend.is_empty(), |d| {
                            let style = SparklineStyle {
                                slots: s.trend.len().clamp(2, 24),
                                height: px(20.0),
                                bar_width: px(3.0),
                                gap: px(2.0),
                            };
                            let color = s.tone.map_or(t.term_blue, |tone| tone_color(tone, t));
                            d.child(sparkline(&scaled(&s.trend), style, color, t).mb(px(5.0)))
                        }),
                )
                .when_some(s.hint.clone(), |d, hint| {
                    d.child(
                        div()
                            .text_size(ui_text_sm(cx))
                            .text_color(rgb(t.text_muted))
                            .child(hint),
                    )
                })
        }))
        .into_any_element()
}
