//! What a row or card says about itself: text with its links, Markdown,
//! images, and the side panel they are shown in with its actions.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::api::ActionRequest;
use okena_core::extension::{
    ExtBadge, ExtField, ExtForm, ExtNode, ExtView, FieldFormat, decode_file_input,
    looks_like_markdown, sanitize_open_url,
};
use okena_markdown::{MarkdownDocument, RenderedNode};
use okena_ui::icon_button::icon_button_sized;
use okena_ui::theme::{ThemeColors, theme};
use okena_ui::tokens::{ui_text, ui_text_md, ui_text_ms, ui_text_sm};
use okena_workspace::extensions_state::ClientExtension;

use crate::form::{form_key, render_form};
use crate::layout::{keep_line_breaks, offered, url_ranges};
use crate::pane::{ExtensionPane, image_format_from_name};
use crate::render::{action_button, badge, tone_color};

/// The row or card the side panel shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Opened {
    /// The table's or board's id.
    pub owner: String,
    pub item: String,
}

pub(crate) enum Shot {
    Loading,
    Ready(Arc<Image>),
    Failed(String),
}

/// Images and parsed Markdown kept beyond this are dropped and made again.
const MAX_SHOTS: usize = 40;
const MAX_DOCS: usize = 200;

/// What the panel shows of a row or a card.
pub(crate) struct Item<'a> {
    title: String,
    badges: Vec<ExtBadge>,
    fields: Vec<ExtField>,
    form: Option<&'a ExtForm>,
    pub all_actions: &'a [String],
    pub own_actions: Option<&'a [String]>,
}

/// The title of the row or card `id`, whichever table or board it is in.
pub(crate) fn title_of(view: &ExtView, id: &str) -> Option<String> {
    view.nodes.iter().find_map(|node| {
        let owner = match node {
            ExtNode::Table { table } => &table.id,
            ExtNode::Board { board } => &board.id,
            _ => return None,
        };
        let opened = Opened { owner: owner.clone(), item: id.to_string() };
        find_item(view, &opened).map(|item| item.title)
    })
}

pub(crate) fn find_item<'a>(view: &'a ExtView, opened: &Opened) -> Option<Item<'a>> {
    view.nodes.iter().find_map(|node| match node {
        ExtNode::Table { table } if table.id == opened.owner => {
            let row = table.rows.iter().find(|r| r.id == opened.item)?;
            let widths = crate::layout::column_widths(table, &(0..table.columns.len()).collect::<Vec<_>>());
            // The long column is what the row is about.
            let title = widths
                .iter()
                .position(|w| matches!(w, crate::layout::Width::Flex(_)))
                .unwrap_or(0);
            let cells = table.columns.iter().zip(&row.cells).enumerate();
            let shown = |text: &str| !text.trim().is_empty();
            let fields = if row.detail.is_empty() {
                cells
                    .filter(|(i, (_, cell))| *i != title && shown(&cell.text))
                    .map(|(_, (column, cell))| ExtField {
                        label: column.label.clone(),
                        value: cell.text.clone(),
                        tone: cell.tone,
                        ..Default::default()
                    })
                    .collect()
            } else {
                row.detail.clone()
            };
            Some(Item {
                title: row
                    .cells
                    .get(title)
                    .map(|c| c.text.clone())
                    .filter(|text| shown(text))
                    .unwrap_or_else(|| row.id.clone()),
                badges: vec![],
                fields,
                form: row.form.as_ref(),
                all_actions: &table.row_actions,
                own_actions: row.actions.as_deref(),
            })
        }
        ExtNode::Board { board } if board.id == opened.owner => {
            let card = board.cards.iter().find(|c| c.id == opened.item)?;
            let subtitle = card.subtitle.clone().map(|value| ExtField {
                value,
                ..Default::default()
            });
            Some(Item {
                title: card.title.clone(),
                badges: card.badges.clone(),
                fields: subtitle.into_iter().chain(card.detail.iter().cloned()).collect(),
                form: card.form.as_ref(),
                all_actions: &board.card_actions,
                own_actions: card.actions.as_deref(),
            })
        }
        _ => None,
    })
}

impl ExtensionPane {
    pub(crate) fn toggle_opened(&mut self, owner: &str, item: &str, cx: &mut Context<Self>) {
        let wanted = Opened {
            owner: owner.into(),
            item: item.into(),
        };
        self.opened = if self.opened.as_ref() == Some(&wanted) { None } else { Some(wanted) };
        cx.notify();
    }

    fn markdown(&mut self, text: &str, dark: bool) -> Rc<MarkdownDocument> {
        let mut hasher = DefaultHasher::new();
        (text, dark).hash(&mut hasher);
        if self.docs.len() > MAX_DOCS {
            self.docs.clear();
        }
        self.docs
            .entry(hasher.finish())
            .or_insert_with(|| {
                let mut doc = MarkdownDocument::parse(text).compact();
                doc.highlight_code_blocks(dark);
                Rc::new(doc)
            })
            .clone()
    }

    /// Asks the daemon for an image the first time it is drawn, and again
    /// when its revision changes.
    fn load_shot(&mut self, path: &str, rev: &str, cx: &mut Context<Self>) {
        let key = (path.to_string(), rev.to_string());
        if self.shots.contains_key(&key) {
            return;
        }
        let Some(ext) = self.extension(cx) else { return };
        if self.shots.len() >= MAX_SHOTS {
            self.shots.clear();
        }
        self.shots.retain(|(p, _), _| p != path);
        self.shots.insert(key.clone(), Shot::Loading);
        let request = ActionRequest::ExtensionImage {
            id: ext.ext.id.clone(),
            path: path.to_string(),
        };
        self.post(request, cx, move |this, result, _| {
            let shot = result.and_then(|reply| {
                let data = reply
                    .as_ref()
                    .and_then(|r| r.get("image")?.as_str())
                    .ok_or("the daemon sent no image")?;
                let file = decode_file_input(data)?.ok_or("the daemon sent no image")?;
                let format = image_format_from_name(&file.filename, &file.mime)
                    .ok_or("not an image okena can draw")?;
                Ok(Arc::new(Image::from_bytes(format, file.bytes)))
            });
            this.shots.insert(key, match shot {
                Ok(image) => Shot::Ready(image),
                Err(e) => Shot::Failed(e),
            });
        });
    }
}

/// Text whose URLs open in the browser.
pub(crate) fn linked_text(id: SharedString, text: &str, t: &ThemeColors) -> AnyElement {
    let ranges = url_ranges(text);
    if ranges.is_empty() {
        return div().child(text.to_string()).into_any_element();
    }
    let style = HighlightStyle {
        color: Some(rgb(t.border_active).into()),
        underline: Some(UnderlineStyle {
            thickness: px(1.0),
            ..Default::default()
        }),
        ..Default::default()
    };
    let urls: Vec<String> = ranges.iter().map(|r| text[r.clone()].to_string()).collect();
    let styled =
        StyledText::new(text.to_string()).with_highlights(ranges.iter().cloned().map(|r| (r, style)));
    InteractiveText::new(id, styled)
        .on_click(ranges, move |i, _, cx| {
            cx.stop_propagation();
            open(urls.get(i).map_or("", String::as_str));
        })
        .into_any_element()
}

fn open(url: &str) {
    if let Some(url) = sanitize_open_url(url) {
        okena_core::process::open_url(&url);
    }
}

pub(crate) fn render_markdown(pane: &mut ExtensionPane, text: &str, cx: &mut Context<ExtensionPane>) -> AnyElement {
    let t = theme(cx);
    let doc = pane.markdown(text, t.is_dark());
    let blocks = (0..doc.node_count()).filter_map(|i| {
        let (above, below) = doc.node_spacing(i);
        let mut runs = Vec::new();
        let block = match doc.render_node(i, &t, cx, None)? {
            RenderedNode::Simple { div, text_runs, .. } => {
                runs = text_runs;
                div.into_any_element()
            }
            RenderedNode::CodeBlock { lines, .. } => v_flex()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(4.0))
                .bg(rgb(t.bg_primary))
                .font_family("monospace")
                .children(lines.into_iter().map(|line| line.div))
                .into_any_element(),
            RenderedNode::Table { header, rows } => v_flex()
                .w_full()
                .children(header.into_iter().chain(rows).map(|row| {
                    runs.extend(row.text_runs);
                    row.div
                }))
                .into_any_element(),
        };
        runs.retain(|run| run.link().is_some());
        let last = i + 1 == doc.node_count();
        Some(
            div()
                .w_full()
                .pt(above)
                .when(!last, |d| d.pb(below))
                .when(!runs.is_empty(), |d| {
                    d.on_mouse_up(MouseButton::Left, move |event: &MouseUpEvent, _, cx| {
                        if let Some(run) = runs.iter().find(|r| r.bounds().contains(&event.position)) {
                            cx.stop_propagation();
                            open(run.link().unwrap_or_default());
                        }
                    })
                })
                .child(block),
        )
    });
    v_flex().w_full().children(blocks.collect::<Vec<_>>()).into_any_element()
}

pub(crate) fn render_image(
    pane: &mut ExtensionPane,
    path: &str,
    rev: Option<&str>,
    caption: Option<&str>,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let t = theme(cx);
    let note_size = ui_text_ms(cx);
    let note = |text: String| {
        div()
            .p(px(12.0))
            .text_size(note_size)
            .text_color(rgb(t.text_muted))
            .child(text)
            .into_any_element()
    };
    let missing = || format!("{path} is not available: it is missing, too large, or outside the approved paths.");
    let frame = div()
        .id(SharedString::from(format!("ext-image-{path}")))
        .w_full()
        .rounded(px(6.0))
        .border_1()
        .border_color(rgb(t.border))
        .bg(rgb(t.bg_primary))
        .overflow_hidden();
    let Some(rev) = rev else {
        return frame.child(note(missing())).into_any_element();
    };
    pane.load_shot(path, rev, cx);
    let frame = match pane.shots.get(&(path.to_string(), rev.to_string())) {
        Some(Shot::Ready(image)) => {
            let full = image.clone();
            frame
                .h(px(240.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.enlarged = Some(full.clone());
                    cx.notify();
                }))
                .child(img(image.clone()).size_full().object_fit(ObjectFit::Contain))
        }
        Some(Shot::Failed(e)) => frame.child(note(e.clone())),
        _ => frame.child(note("Loading the image…".into())),
    };
    v_flex()
        .w_full()
        .gap(px(4.0))
        .child(frame)
        .when_some(caption.map(str::to_string), |d, caption| {
            d.child(
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(caption),
            )
        })
        .into_any_element()
}

/// A field's value, the way its format says.
pub(crate) fn render_value(
    pane: &mut ExtensionPane,
    id: String,
    f: &ExtField,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let t = theme(cx);
    match f.format {
        FieldFormat::Markdown => render_markdown(pane, &f.value, cx),
        FieldFormat::Auto if f.tone.is_none() && looks_like_markdown(&f.value) => {
            render_markdown(pane, &keep_line_breaks(&f.value), cx)
        }
        FieldFormat::Image => render_image(pane, &f.value, f.image_rev.as_deref(), None, cx),
        FieldFormat::Code => div()
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(4.0))
            .bg(rgb(t.bg_primary))
            .font_family("monospace")
            .text_size(ui_text_ms(cx))
            .text_color(rgb(t.text_primary))
            .child(f.value.clone())
            .into_any_element(),
        _ => div()
            .w_full()
            .text_size(ui_text_md(cx))
            .text_color(rgb(f.tone.map_or(t.text_primary, |tone| tone_color(tone, &t))))
            .child(linked_text(id.into(), &f.value, &t))
            .into_any_element(),
    }
}

/// A field under its label, with a button that copies it.
fn stacked_field(
    pane: &mut ExtensionPane,
    id: String,
    f: &ExtField,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let t = theme(cx);
    let value = render_value(pane, format!("{id}-value"), f, cx);
    if f.label.is_empty() {
        return value;
    }
    let group = SharedString::from(id.clone());
    let copied = f.value.clone();
    v_flex()
        .group(group.clone())
        .gap(px(3.0))
        .child(
            h_flex()
                .justify_between()
                .child(
                    div()
                        .text_size(ui_text_sm(cx))
                        .text_color(rgb(t.text_muted))
                        .child(f.label.clone()),
                )
                .child(
                    div()
                        .invisible()
                        .group_hover(group, |s| s.visible())
                        .child(
                            icon_button_sized(
                                SharedString::from(format!("{id}-copy")),
                                "icons/copy.svg",
                                18.0,
                                12.0,
                                &t,
                            )
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            }),
                        ),
                ),
        )
        .child(value)
        .into_any_element()
}

/// The panel for the opened row or card, beside the view.
pub(crate) fn render_panel(
    pane: &mut ExtensionPane,
    ext: &ClientExtension,
    view: &ExtView,
    cx: &mut Context<ExtensionPane>,
) -> Option<AnyElement> {
    let opened = pane.opened.clone()?;
    let item = find_item(view, &opened)?;
    let t = theme(cx);
    let busy = pane.running.is_some();
    let id = format!("ext-panel-{}-{}", opened.owner, opened.item);

    let actions = offered(item.all_actions, item.own_actions, |id| ext.ext.action(id));
    let in_form = |id: &String| item.form.is_some_and(|f| f.submit.contains(id));
    let buttons: Vec<_> = actions
        .into_iter()
        // The form has its own buttons, which take what is typed in it.
        .filter(|a| !in_form(&a.id))
        .map(|action| {
            let (action_id, row) = (action.id.clone(), opened.item.clone());
            action_button(format!("{id}-{action_id}"), action, busy, &t, cx).when(!busy, |b| {
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.start_action(&action_id, vec![row.clone()], cx)
                }))
            })
        })
        .collect();
    let form = item.form.map(|form| {
        let key = form_key(&opened.owner, &opened.item, form);
        render_form(pane, ext, key, form, vec![opened.item.clone()], cx)
    });
    let fields: Vec<_> = item
        .fields
        .iter()
        .enumerate()
        .map(|(i, f)| stacked_field(pane, format!("{id}-field-{i}"), f, cx))
        .collect();

    let header = h_flex()
        .items_start()
        .gap(px(8.0))
        .px(px(16.0))
        .pt(px(12.0))
        .pb(px(10.0))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(ui_text(15.0, cx))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.text_primary))
                        .child(item.title.clone()),
                )
                .when(!item.badges.is_empty(), |d| {
                    d.child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .children(item.badges.iter().map(|b| badge(b, &t, cx))),
                    )
                }),
        )
        .child(
            icon_button_sized("ext-panel-close", "icons/close.svg", 22.0, 13.0, &t).on_click(cx.listener(
                |this, _, _, cx| {
                    this.opened = None;
                    cx.notify();
                },
            )),
        );
    Some(
        v_flex()
            .size_full()
            .bg(rgb(t.bg_secondary))
            .child(header)
            .child(
                div()
                    // Keyed by the item, so another one starts at the top.
                    .id(SharedString::from(format!("{id}-scroll")))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .px(px(16.0))
                            .pb(px(20.0))
                            .gap(px(14.0))
                            .when(!buttons.is_empty(), |d| {
                                d.child(h_flex().flex_wrap().gap(px(6.0)).children(buttons))
                            })
                            .children(form)
                            .children(fields),
                    ),
            )
            .into_any_element(),
    )
}
