//! The components okena draws, and builders for them.
//!
//! A view is a flat list of nodes: [`View::add`] returns a [`NodeId`] that
//! containers ([`View::stack`], [`View::columns`], [`View::section`]) take as
//! children. okena handles grouping, sorting, filtering and selection of
//! tables itself; the extension only supplies the rows.

use crate::wit::okena::extension::ui_v2 as w;

pub use crate::wit::okena::extension::types::Tone;
pub use w::{ColumnKind, FieldFormat, Status, TextStyle};

use crate::Input;

/// A node's place in its [`View`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeId(u32);

/// A view under construction.
#[derive(Default)]
pub struct View {
    nodes: Vec<w::Node>,
}

/// A view ready to return from `refresh`.
pub struct FinishedView(pub(crate) w::View);

impl View {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, node: Node) -> NodeId {
        self.nodes.push(node.0);
        NodeId(self.nodes.len() as u32 - 1)
    }

    /// Children one under another.
    pub fn stack(&mut self, children: impl IntoIterator<Item = NodeId>) -> NodeId {
        let children = ids(children);
        self.add(Node(w::Node::Stack(children)))
    }

    /// Children side by side.
    pub fn columns(&mut self, children: impl IntoIterator<Item = NodeId>) -> NodeId {
        let children = ids(children);
        self.add(Node(w::Node::Columns(children)))
    }

    /// A titled group of children, optionally collapsible.
    pub fn section(
        &mut self,
        title: impl Into<String>,
        children: impl IntoIterator<Item = NodeId>,
        collapsible: bool,
    ) -> NodeId {
        let section = w::Section {
            title: title.into(),
            children: ids(children),
            collapsible,
            collapsed: false,
        };
        self.add(Node(w::Node::Section(section)))
    }

    /// A collapsible section that starts closed.
    pub fn collapsed_section(
        &mut self,
        title: impl Into<String>,
        children: impl IntoIterator<Item = NodeId>,
    ) -> NodeId {
        let section = w::Section {
            title: title.into(),
            children: ids(children),
            collapsible: true,
            collapsed: true,
        };
        self.add(Node(w::Node::Section(section)))
    }

    /// One child at a time, switched by okena without a refresh. `id` must
    /// stay the same across refreshes.
    pub fn tabs(&mut self, id: impl Into<String>, tabs: impl IntoIterator<Item = Tab>) -> NodeId {
        let tabs = w::Tabs {
            id: id.into(),
            items: tabs.into_iter().map(|t| t.0).collect(),
        };
        self.add(Node(w::Node::Tabs(tabs)))
    }

    pub fn finish(self, root: NodeId) -> FinishedView {
        FinishedView(w::View {
            nodes: self.nodes,
            root: root.0,
        })
    }
}

/// A tab of [`View::tabs`].
pub struct Tab(w::Tab);

impl Tab {
    pub fn new(id: impl Into<String>, label: impl Into<String>, child: NodeId) -> Self {
        Self(w::Tab {
            id: id.into(),
            label: label.into(),
            count: None,
            child: child.0,
        })
    }

    /// Shown after the label.
    pub fn count(mut self, count: impl ToString) -> Self {
        self.0.count = Some(count.to_string());
        self
    }
}

fn ids(children: impl IntoIterator<Item = NodeId>) -> Vec<u32> {
    children.into_iter().map(|id| id.0).collect()
}

/// One component, before it is added to a [`View`].
pub struct Node(w::Node);

fn styled(text: impl Into<String>, style: TextStyle, tone: Option<Tone>) -> Node {
    Node(w::Node::Text(w::Text {
        text: text.into(),
        style,
        tone,
    }))
}

pub fn text(text: impl Into<String>) -> Node {
    styled(text, TextStyle::Body, None)
}

pub fn heading(text: impl Into<String>) -> Node {
    styled(text, TextStyle::Heading, None)
}

pub fn muted(text: impl Into<String>) -> Node {
    styled(text, TextStyle::Muted, None)
}

pub fn code(text: impl Into<String>) -> Node {
    styled(text, TextStyle::Code, None)
}

pub fn toned(text: impl Into<String>, tone: Tone) -> Node {
    styled(text, TextStyle::Body, Some(tone))
}

pub fn badge(label: impl Into<String>, tone: Tone) -> Node {
    Node(w::Node::Badge(w::Badge {
        label: label.into(),
        tone,
    }))
}

pub fn badges<S: Into<String>>(badges: impl IntoIterator<Item = (S, Tone)>) -> Node {
    Node(w::Node::Badges(
        badges
            .into_iter()
            .map(|(label, tone)| w::Badge {
                label: label.into(),
                tone,
            })
            .collect(),
    ))
}

pub fn loading(text: impl Into<String>) -> Node {
    Node(w::Node::Loading(text.into()))
}

pub fn empty(text: impl Into<String>) -> Node {
    Node(w::Node::Empty(text.into()))
}

pub fn error(text: impl Into<String>) -> Node {
    Node(w::Node::Error(text.into()))
}

/// Markdown, with links the user can open.
pub fn markdown(text: impl Into<String>) -> Node {
    Node(w::Node::Markdown(text.into()))
}

/// An image file under a path the user approved.
pub fn image(path: impl Into<String>, caption: Option<&str>) -> Node {
    Node(w::Node::Image(w::Image {
        path: path.into(),
        caption: caption.map(Into::into),
    }))
}

/// Labelled bars.
pub fn progress(bars: impl IntoIterator<Item = Progress>) -> Node {
    Node(w::Node::Progress(bars.into_iter().map(|p| p.0).collect()))
}

/// Buttons for view-level actions, by action id.
pub fn actions<S: Into<String>>(ids: impl IntoIterator<Item = S>) -> Node {
    Node(w::Node::Actions(ids.into_iter().map(Into::into).collect()))
}

/// A key-value pane.
pub fn detail(title: Option<&str>, fields: Vec<Field>) -> Node {
    Node(w::Node::Detail(w::Detail {
        title: title.map(Into::into),
        fields: fields.into_iter().map(|f| f.0).collect(),
    }))
}

/// Stat tiles: a big value under a small label.
pub fn stats(stats: impl IntoIterator<Item = Stat>) -> Node {
    Node(w::Node::Stats(stats.into_iter().map(|s| s.0).collect()))
}

/// A label and a value, for detail panes.
pub struct Field(w::Field);

impl Field {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self(w::Field {
            label: label.into(),
            value: value.into(),
            tone: None,
            format: FieldFormat::Auto,
        })
    }

    /// Drawn as Markdown.
    pub fn markdown(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self::new(label, value).format(FieldFormat::Markdown)
    }

    /// The image at `path`, which must be under a path the user approved.
    pub fn image(label: impl Into<String>, path: impl Into<String>) -> Self {
        Self::new(label, path).format(FieldFormat::Image)
    }

    /// okena decides between plain text and Markdown unless this says.
    pub fn format(mut self, format: FieldFormat) -> Self {
        self.0.format = format;
        self
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.0.tone = Some(tone);
        self
    }
}

/// Inputs that stay open in the view, with buttons for the actions that take
/// them. An action gets the form's values in [`crate::ActionRequest::inputs`].
pub struct Form(w::Form);

impl Form {
    /// `id` must stay the same across refreshes: what the user typed is kept
    /// by it.
    pub fn new(id: impl Into<String>) -> Self {
        Self(w::Form {
            id: id.into(),
            inputs: Vec::new(),
            submit: Vec::new(),
        })
    }

    /// Prefill it with [`Input::default_value`]. `file` and `image` inputs
    /// belong on the action instead.
    pub fn input(mut self, input: Input) -> Self {
        self.0.inputs.push(input.into_wit());
        self
    }

    /// The actions offered under the inputs, by id.
    pub fn submit<S: Into<String>>(mut self, ids: impl IntoIterator<Item = S>) -> Self {
        self.0.submit = ids.into_iter().map(Into::into).collect();
        self
    }

    pub fn build(self) -> Node {
        Node(w::Node::Form(self.0))
    }
}

pub struct Progress(w::Progress);

impl Progress {
    /// `value` from 0 to 1.
    pub fn new(label: impl Into<String>, value: f64) -> Self {
        Self(w::Progress {
            label: label.into(),
            value,
            hint: None,
            tone: None,
        })
    }

    /// Shown after the bar.
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.0.hint = Some(hint.into());
        self
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.0.tone = Some(tone);
        self
    }
}

pub struct Stat(w::Stat);

impl Stat {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self(w::Stat {
            label: label.into(),
            value: value.into(),
            hint: None,
            tone: None,
            trend: Vec::new(),
        })
    }

    /// Recent values, oldest first, as a small graph beside the value.
    pub fn trend(mut self, values: impl IntoIterator<Item = f64>) -> Self {
        self.0.trend = values.into_iter().collect();
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.0.hint = Some(hint.into());
        self
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.0.tone = Some(tone);
        self
    }
}

// ─── Tables ─────────────────────────────────────────────────────────────────

pub struct Column(w::Column);

impl Column {
    pub fn new(key: impl Into<String>, label: impl Into<String>, kind: ColumnKind) -> Self {
        Self(w::Column {
            key: key.into(),
            label: label.into(),
            kind,
            groupable: false,
            sortable: true,
        })
    }

    pub fn text(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, ColumnKind::Text)
    }

    pub fn number(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, ColumnKind::Number)
    }

    pub fn badge(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, ColumnKind::Badge)
    }

    pub fn date(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, ColumnKind::Date)
    }

    /// Bars: give the cells a [`Cell::number`] from 0 to 1.
    pub fn progress(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, ColumnKind::Progress)
    }

    /// People or companies, with a coloured initial.
    pub fn avatar(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, ColumnKind::Avatar)
    }

    /// Offered in the table's group-by menu.
    pub fn groupable(mut self) -> Self {
        self.0.groupable = true;
        self
    }

    pub fn unsortable(mut self) -> Self {
        self.0.sortable = false;
        self
    }
}

pub struct Cell(w::Cell);

impl Cell {
    pub fn text(text: impl Into<String>) -> Self {
        Self(w::Cell {
            text: text.into(),
            number: None,
            tone: None,
        })
    }

    /// Shown as `text`, sorted by `value`.
    pub fn number(value: f64, text: impl Into<String>) -> Self {
        Self(w::Cell {
            text: text.into(),
            number: Some(value),
            tone: None,
        })
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.0.tone = Some(tone);
        self
    }
}

impl<S: Into<String>> From<S> for Cell {
    fn from(text: S) -> Self {
        Cell::text(text)
    }
}

pub struct Row(w::Row);

impl Row {
    /// `id` must stay the same across refreshes: actions and agent sessions
    /// are keyed by it.
    pub fn new(id: impl Into<String>) -> Self {
        Self(w::Row {
            id: id.into(),
            cells: Vec::new(),
            detail: Vec::new(),
            form: None,
            actions: None,
        })
    }

    pub fn cell(mut self, cell: impl Into<Cell>) -> Self {
        self.0.cells.push(cell.into().0);
        self
    }

    /// Shown in the side panel while the row is selected.
    pub fn detail(mut self, field: Field) -> Self {
        self.0.detail.push(field.0);
        self
    }

    /// Shown in the side panel, above the detail.
    pub fn form(mut self, form: Form) -> Self {
        self.0.form = Some(form.0);
        self
    }

    /// Which of the table's row actions this row offers, instead of all.
    pub fn actions<S: Into<String>>(mut self, ids: impl IntoIterator<Item = S>) -> Self {
        self.0.actions = Some(ids.into_iter().map(Into::into).collect());
        self
    }
}

pub struct Table(w::Table);

impl Table {
    pub fn new(id: impl Into<String>) -> Self {
        Self(w::Table {
            id: id.into(),
            columns: Vec::new(),
            rows: Vec::new(),
            group_by: None,
            sort: None,
            row_actions: Vec::new(),
            bulk_actions: Vec::new(),
            filter_placeholder: None,
            empty_text: None,
        })
    }

    pub fn column(mut self, column: Column) -> Self {
        self.0.columns.push(column.0);
        self
    }

    pub fn row(mut self, row: Row) -> Self {
        self.0.rows.push(row.0);
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = Row>) -> Self {
        self.0.rows.extend(rows.into_iter().map(|r| r.0));
        self
    }

    /// Grouped by this column at first; the user can change it.
    pub fn group_by(mut self, column: impl Into<String>) -> Self {
        self.0.group_by = Some(column.into());
        self
    }

    pub fn sort_by(mut self, column: impl Into<String>, descending: bool) -> Self {
        self.0.sort = Some(w::Sort {
            column: column.into(),
            descending,
        });
        self
    }

    pub fn row_actions<S: Into<String>>(mut self, ids: impl IntoIterator<Item = S>) -> Self {
        self.0.row_actions = ids.into_iter().map(Into::into).collect();
        self
    }

    pub fn bulk_actions<S: Into<String>>(mut self, ids: impl IntoIterator<Item = S>) -> Self {
        self.0.bulk_actions = ids.into_iter().map(Into::into).collect();
        self
    }

    pub fn filter_placeholder(mut self, text: impl Into<String>) -> Self {
        self.0.filter_placeholder = Some(text.into());
        self
    }

    pub fn empty_text(mut self, text: impl Into<String>) -> Self {
        self.0.empty_text = Some(text.into());
        self
    }

    pub fn build(self) -> Node {
        Node(w::Node::Table(self.0))
    }
}

// ─── Boards ─────────────────────────────────────────────────────────────────

/// A card on a [`Board`].
pub struct Card(w::Card);

impl Card {
    /// `id` must stay the same across refreshes; `column` is a column's id.
    pub fn new(id: impl Into<String>, column: impl Into<String>, title: impl Into<String>) -> Self {
        Self(w::Card {
            id: id.into(),
            column: column.into(),
            title: title.into(),
            subtitle: None,
            badges: Vec::new(),
            detail: Vec::new(),
            form: None,
            actions: None,
        })
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.0.subtitle = Some(subtitle.into());
        self
    }

    pub fn badge(mut self, label: impl Into<String>, tone: Tone) -> Self {
        self.0.badges.push(w::Badge {
            label: label.into(),
            tone,
        });
        self
    }

    /// Shown in the side panel while the card is selected.
    pub fn detail(mut self, field: Field) -> Self {
        self.0.detail.push(field.0);
        self
    }

    /// Shown in the side panel, above the detail.
    pub fn form(mut self, form: Form) -> Self {
        self.0.form = Some(form.0);
        self
    }

    /// Which of the board's card actions this card offers, instead of all.
    pub fn actions<S: Into<String>>(mut self, ids: impl IntoIterator<Item = S>) -> Self {
        self.0.actions = Some(ids.into_iter().map(Into::into).collect());
        self
    }
}

/// Cards in columns.
pub struct Board(w::Board);

impl Board {
    pub fn new(id: impl Into<String>) -> Self {
        Self(w::Board {
            id: id.into(),
            columns: Vec::new(),
            cards: Vec::new(),
            card_actions: Vec::new(),
            move_action: None,
            empty_text: None,
        })
    }

    pub fn column(mut self, id: impl Into<String>, label: impl Into<String>, tone: Option<Tone>) -> Self {
        self.0.columns.push(w::BoardColumn {
            id: id.into(),
            label: label.into(),
            tone,
        });
        self
    }

    pub fn card(mut self, card: Card) -> Self {
        self.0.cards.push(card.0);
        self
    }

    pub fn cards(mut self, cards: impl IntoIterator<Item = Card>) -> Self {
        self.0.cards.extend(cards.into_iter().map(|c| c.0));
        self
    }

    pub fn card_actions<S: Into<String>>(mut self, ids: impl IntoIterator<Item = S>) -> Self {
        self.0.card_actions = ids.into_iter().map(Into::into).collect();
        self
    }

    /// Lets the user drag cards between columns: this action runs on the
    /// card, with the new column's id as its `column` input.
    pub fn move_action(mut self, id: impl Into<String>) -> Self {
        self.0.move_action = Some(id.into());
        self
    }

    pub fn empty_text(mut self, text: impl Into<String>) -> Self {
        self.0.empty_text = Some(text.into());
        self
    }

    pub fn build(self) -> Node {
        Node(w::Node::Board(self.0))
    }
}

// ─── Trees ──────────────────────────────────────────────────────────────────

/// An item's place in its [`Tree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemId(u32);

pub struct TreeItem(w::TreeItem);

impl TreeItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self(w::TreeItem {
            id: id.into(),
            label: label.into(),
            hint: None,
            badge: None,
            children: Vec::new(),
            expanded: false,
            detail: Vec::new(),
        })
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.0.hint = Some(hint.into());
        self
    }

    pub fn badge(mut self, label: impl Into<String>, tone: Tone) -> Self {
        self.0.badge = Some(w::Badge {
            label: label.into(),
            tone,
        });
        self
    }

    pub fn expanded(mut self) -> Self {
        self.0.expanded = true;
        self
    }

    pub fn detail(mut self, field: Field) -> Self {
        self.0.detail.push(field.0);
        self
    }
}

pub struct Tree(w::Tree);

impl Tree {
    pub fn new(id: impl Into<String>) -> Self {
        Self(w::Tree {
            id: id.into(),
            items: Vec::new(),
            roots: Vec::new(),
            show_detail: false,
            empty_text: None,
        })
    }

    /// Adds `item` under `parent`, or at the top when `parent` is `None`.
    pub fn add(&mut self, parent: Option<ItemId>, item: TreeItem) -> ItemId {
        let index = self.0.items.len() as u32;
        self.0.items.push(item.0);
        match parent {
            Some(parent) => {
                if let Some(parent) = self.0.items.get_mut(parent.0 as usize) {
                    parent.children.push(index);
                }
            }
            None => self.0.roots.push(index),
        }
        ItemId(index)
    }

    /// Draws a detail pane for the selected item beside the tree.
    pub fn with_detail_pane(mut self) -> Self {
        self.0.show_detail = true;
        self
    }

    pub fn empty_text(mut self, text: impl Into<String>) -> Self {
        self.0.empty_text = Some(text.into());
        self
    }

    pub fn build(self) -> Node {
        Node(w::Node::Tree(self.0))
    }
}

// ─── Charts ─────────────────────────────────────────────────────────────────

pub struct Chart(w::Chart);

impl Chart {
    pub fn new() -> Self {
        Self(w::Chart {
            title: None,
            series: Vec::new(),
        })
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.0.title = Some(title.into());
        self
    }

    pub fn series<S: Into<String>>(
        mut self,
        label: impl Into<String>,
        points: impl IntoIterator<Item = (S, f64)>,
    ) -> Self {
        self.0.series.push(w::Series {
            label: label.into(),
            points: points
                .into_iter()
                .map(|(label, value)| w::Point {
                    label: label.into(),
                    value,
                })
                .collect(),
        });
        self
    }

    pub fn bar(self) -> Node {
        Node(w::Node::BarChart(self.0))
    }

    pub fn line(self) -> Node {
        Node(w::Node::LineChart(self.0))
    }
}

impl Default for Chart {
    fn default() -> Self {
        Self::new()
    }
}
