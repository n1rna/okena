//! What to show where, worked out without drawing anything: how wide a
//! table's columns are, which actions a row shows, where a text's links are.

use std::ops::Range;

use okena_core::extension::{ColumnKind, ExtActionDef, ExtTable};

/// A column's width, in characters of the table's text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    /// Room for its longest value, and no more.
    Fixed(f32),
    /// A share of what the fixed columns leave.
    Flex(f32),
}

/// The longest text that still gets a column of its own width.
const FIXED_MAX: usize = 24;
/// Characters a progress bar takes beside its text.
pub const BAR_CHARS: f32 = 10.0;
/// Rows looked at for the widths; more would not change them much.
const MEASURED_ROWS: usize = 500;

/// How many average characters `text` is wide: capitals and digits, as in a
/// ticket's key, take more than one.
fn measure(text: &str) -> usize {
    let extra = text.chars().map(|c| match c {
        c if c.is_uppercase() => 0.35,
        '0'..='9' => 0.15,
        _ => 0.0,
    });
    (text.chars().count() as f32 + extra.sum::<f32>()).round() as usize
}

/// Short columns get the room they need and long text shares the rest, so a
/// title is not cut off beside an empty "Days" column. One width for each of
/// the columns `shown`, by index.
pub fn column_widths(table: &ExtTable, shown: &[usize]) -> Vec<Width> {
    let columns: Vec<_> = shown.iter().filter_map(|&i| table.columns.get(i)).collect();
    let lengths: Vec<(usize, f32)> = shown
        .iter()
        .map(|&i| {
            let mut longest = 0;
            let mut total = 0;
            let rows = table.rows.iter().take(MEASURED_ROWS);
            let count = rows.len().max(1);
            for row in rows {
                let len = row.cells.get(i).map_or(0, |c| measure(&c.text));
                longest = longest.max(len);
                total += len;
            }
            (longest, total as f32 / count as f32)
        })
        .collect();
    let mut widths: Vec<Width> = columns
        .iter()
        .zip(&lengths)
        .map(|(column, &(longest, average))| {
            // The sort arrow needs room beside the label.
            let header = column.label.chars().count() + 2;
            let fixed = |extra: f32| Width::Fixed(longest.min(FIXED_MAX).max(header) as f32 + extra);
            match column.kind {
                ColumnKind::Number | ColumnKind::Date => fixed(0.0),
                ColumnKind::Badge => fixed(3.0),
                ColumnKind::Progress => fixed(BAR_CHARS),
                ColumnKind::Avatar if longest <= FIXED_MAX => fixed(4.0),
                _ if longest <= FIXED_MAX => fixed(0.0),
                _ => Width::Flex((average / 40.0).clamp(1.0, 3.0)),
            }
        })
        .collect();
    if !widths.iter().any(|w| matches!(w, Width::Flex(_))) {
        // Something has to take up the slack: the longest text, else the first.
        let widest = columns
            .iter()
            .zip(&lengths)
            .enumerate()
            .filter(|(_, (c, _))| matches!(c.kind, ColumnKind::Text | ColumnKind::Avatar))
            .max_by_key(|(i, (_, (longest, _)))| (*longest, std::cmp::Reverse(*i)))
            .map_or(0, |(i, _)| i);
        if let Some(width) = widths.get_mut(widest) {
            *width = Width::Flex(1.0);
        }
    }
    widths
}

/// The columns to draw: all but the one the rows are grouped by, which the
/// group headers already show.
pub fn shown_columns(table: &ExtTable, grouped_by: Option<&str>) -> Vec<usize> {
    let shown: Vec<usize> = (0..table.columns.len())
        .filter(|&i| Some(table.columns[i].key.as_str()) != grouped_by)
        .collect();
    if shown.is_empty() { (0..table.columns.len()).collect() } else { shown }
}

/// The actions a row or card offers: those of its table or board, less the
/// ones its own list leaves out. The main one comes first.
pub fn offered<'a>(
    all: &[String],
    own: Option<&[String]>,
    find: impl Fn(&str) -> Option<&'a ExtActionDef>,
) -> Vec<&'a ExtActionDef> {
    let mut actions: Vec<_> = all
        .iter()
        .filter(|id| own.is_none_or(|own| own.contains(id)))
        .filter_map(|id| find(id))
        .collect();
    actions.sort_by_key(|a| !a.primary);
    actions
}

/// How many buttons a row shows; the rest go in its menu.
pub const ROW_BUTTONS: usize = 2;

/// The `http(s)` URLs in `text`, without the punctuation around them.
pub fn url_ranges(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..]
        .find("http")
        .map(|i| i + from)
    {
        let rest = &text[at..];
        let scheme = ["https://", "http://"]
            .iter()
            .find(|s| rest.starts_with(**s))
            .map_or(0, |s| s.len());
        if scheme == 0 {
            from = at + 4;
            continue;
        }
        let end = rest
            .find(|c: char| c.is_whitespace() || c.is_control() || "<>\"'`|".contains(c))
            .unwrap_or(rest.len());
        let mut url = &rest[..end];
        while let Some(last) = url.chars().last() {
            // A closing bracket belongs to the URL when it also opens there.
            let stray = match last {
                ')' => url.matches(')').count() > url.matches('(').count(),
                ']' => url.matches(']').count() > url.matches('[').count(),
                _ => ".,;:!?*_".contains(last),
            };
            if !stray {
                break;
            }
            url = &url[..url.len() - last.len_utf8()];
        }
        if url.len() > scheme {
            found.push(at..at + url.len());
        }
        from = at + url.len().max(scheme);
    }
    found
}

/// Markdown joins the lines of a paragraph; text that was not written as
/// Markdown means its line breaks, so each such line becomes a paragraph.
pub fn keep_line_breaks(text: &str) -> String {
    fn is_prose(line: &str) -> bool {
        let trimmed = line.trim_start();
        let numbered = trimmed
            .split_once(['.', ')'])
            .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        !trimmed.is_empty() && trimmed.len() == line.len() && !numbered && !trimmed.starts_with(['#', '-', '*', '+', '>', '|', '`'])
            || trimmed.starts_with("**")
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut fenced = false;
    let mut after_prose = false;
    for line in text.lines() {
        let fence = line.trim_start().starts_with("```");
        let prose = !fenced && !fence && is_prose(line);
        if prose && after_prose {
            out.push('\n');
        }
        out.push_str(line);
        out.push('\n');
        fenced ^= fence;
        after_prose = prose;
    }
    out
}

/// What a form field holds after a refresh: the extension's new value, unless
/// the user changed the old one.
pub fn merged<'a>(current: &'a str, old_default: &str, new_default: &'a str) -> &'a str {
    if current.trim() == old_default.trim() { new_default } else { current }
}

/// `values` scaled to 0..=1 for a sparkline.
pub fn scaled(values: &[f64]) -> Vec<f32> {
    let max = values.iter().copied().fold(0.0_f64, f64::max);
    values
        .iter()
        .map(|v| if max > 0.0 { (v / max) as f32 } else { 0.0 })
        .collect()
}

/// The id `step` places from `current` in `ids`, stopping at the ends. With
/// nothing current, the first or, going up, the last.
pub fn neighbour<'a>(ids: &'a [String], current: Option<&str>, step: isize) -> Option<&'a String> {
    let at = current.and_then(|c| ids.iter().position(|id| id == c));
    let next = match at {
        Some(at) => at.saturating_add_signed(step).min(ids.len().checked_sub(1)?),
        None if step < 0 => ids.len().checked_sub(1)?,
        None => 0,
    };
    ids.get(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use okena_core::extension::{ExtCell, ExtColumn, ExtRow};

    fn table(columns: &[(&str, ColumnKind)], rows: &[&[&str]]) -> ExtTable {
        ExtTable {
            id: "t".into(),
            columns: columns
                .iter()
                .map(|(label, kind)| ExtColumn {
                    key: label.to_lowercase(),
                    label: (*label).into(),
                    kind: *kind,
                    groupable: false,
                    sortable: true,
                })
                .collect(),
            rows: rows
                .iter()
                .enumerate()
                .map(|(i, cells)| ExtRow {
                    id: i.to_string(),
                    cells: cells
                        .iter()
                        .map(|c| ExtCell { text: (*c).into(), ..Default::default() })
                        .collect(),
                    detail: vec![],
                    form: None,
                    actions: None,
                })
                .collect(),
            group_by: None,
            sort: None,
            row_actions: vec![],
            bulk_actions: vec![],
            filter_placeholder: None,
            empty_text: None,
        }
    }

    #[test]
    fn long_text_gets_the_room_short_columns_do_not_need() {
        let title = "Reply to the question about the demo of last Thursday afternoon";
        let t = table(
            &[("Action", ColumnKind::Badge), ("Title", ColumnKind::Text), ("Days", ColumnKind::Number)],
            &[&["send", title, "3"], &["call", title, "12"]],
        );
        let widths = column_widths(&t, &[0, 1, 2]);
        assert_eq!(widths[0], Width::Fixed(11.0), "the header is the longest, plus the badge's edges");
        assert!(matches!(widths[1], Width::Flex(_)));
        assert_eq!(widths[2], Width::Fixed(6.0));
    }

    #[test]
    fn a_ticket_key_fits_its_column() {
        let t = table(&[("Key", ColumnKind::Text), ("Name", ColumnKind::Text)], &[&["ABC-5012", "A long name"]]);
        let Width::Fixed(width) = column_widths(&t, &[0, 1])[0] else { panic!("a key is short") };
        assert!(width >= 10.0, "{width}");
    }

    #[test]
    fn some_column_always_takes_up_the_slack() {
        let t = table(
            &[("Id", ColumnKind::Number), ("Name", ColumnKind::Text), ("State", ColumnKind::Text)],
            &[&["1", "nightly build", "ok"]],
        );
        assert!(matches!(column_widths(&t, &[0, 1, 2])[1], Width::Flex(_)));
        let numbers = table(&[("A", ColumnKind::Number), ("B", ColumnKind::Number)], &[]);
        assert!(matches!(column_widths(&numbers, &[0, 1])[0], Width::Flex(_)));
        assert!(column_widths(&table(&[], &[]), &[]).is_empty());
    }

    #[test]
    fn the_column_rows_are_grouped_by_is_left_to_the_group_headers() {
        let t = table(&[("State", ColumnKind::Badge), ("Name", ColumnKind::Text)], &[&["ok", "a"]]);
        let (state, name) = (&t.columns[0].key, &t.columns[1].key);
        assert_eq!(shown_columns(&t, None), [0, 1]);
        assert_eq!(shown_columns(&t, Some(state)), [1]);
        assert_eq!(shown_columns(&t, Some(name)), [0]);
        assert_eq!(column_widths(&t, &[1]), [Width::Flex(1.0)]);
        let only = table(&[("State", ColumnKind::Badge)], &[]);
        assert_eq!(shown_columns(&only, Some(&only.columns[0].key)), [0], "a row shows something");
    }

    fn action(id: &str, primary: bool) -> ExtActionDef {
        ExtActionDef {
            id: id.into(),
            label: id.into(),
            description: String::new(),
            destructive: false,
            inputs: vec![],
            agent: None,
            agent_callable: false,
            primary,
            icon: None,
        }
    }

    #[test]
    fn a_row_offers_its_own_choice_of_the_tables_actions_main_one_first() {
        let defs = [action("open", false), action("drop", false), action("send", true)];
        let find = |id: &str| defs.iter().find(|a| a.id == id);
        let all: Vec<String> = ["open", "drop", "send", "gone"].map(String::from).to_vec();
        let ids = |own: Option<&[String]>| {
            offered(&all, own, find).iter().map(|a| a.id.as_str()).collect::<Vec<_>>()
        };
        assert_eq!(ids(None), ["send", "open", "drop"]);
        assert_eq!(ids(Some(&["drop".into(), "elsewhere".into()])), ["drop"]);
        assert!(ids(Some(&[])).is_empty());
    }

    fn urls(text: &str) -> Vec<&str> {
        url_ranges(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn urls_are_found_without_the_punctuation_around_them() {
        assert_eq!(
            urls("See https://linear.app/x/ABC-1, or (http://a.nl/b?c=d#e)."),
            ["https://linear.app/x/ABC-1", "http://a.nl/b?c=d#e"]
        );
        assert_eq!(urls("https://en.wikipedia.org/wiki/A_(b)"), ["https://en.wikipedia.org/wiki/A_(b)"]);
        assert_eq!(urls("é https://a.nl/é \"https://b.nl\""), ["https://a.nl/é", "https://b.nl"]);
        assert!(urls("httpd and https:// alone, ftp://x").is_empty());
    }

    #[test]
    fn lines_of_plain_text_stay_apart_and_blocks_stay_whole() {
        assert_eq!(keep_line_breaks("Hi Tom,\n**Now**\nBye"), "Hi Tom,\n\n**Now**\n\nBye\n");
        let list = "- one\n- two\n1. three\n2. four\n";
        assert_eq!(keep_line_breaks(list), list);
        let code = "```\na\nb\n```\n";
        assert_eq!(keep_line_breaks(code), code);
    }

    #[test]
    fn a_refresh_does_not_take_away_what_the_user_typed() {
        assert_eq!(merged("draft", "draft", "new draft"), "new draft");
        assert_eq!(merged("draft\n", "draft", "new draft"), "new draft");
        assert_eq!(merged("my edit", "draft", "new draft"), "my edit");
    }

    #[test]
    fn a_trend_fills_its_height_and_survives_all_zeroes() {
        assert_eq!(scaled(&[1.0, 2.0, 4.0]), [0.25, 0.5, 1.0]);
        assert_eq!(scaled(&[0.0, 0.0]), [0.0, 0.0]);
        assert!(scaled(&[]).is_empty());
    }

    #[test]
    fn the_cursor_stops_at_the_ends() {
        let ids: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        let at = |current, step| neighbour(&ids, current, step).map(String::as_str);
        assert_eq!(at(None, 1), Some("a"));
        assert_eq!(at(None, -1), Some("c"));
        assert_eq!(at(Some("b"), 1), Some("c"));
        assert_eq!(at(Some("c"), 1), Some("c"));
        assert_eq!(at(Some("a"), -1), Some("a"));
        assert_eq!(at(Some("gone"), 1), Some("a"));
        assert_eq!(neighbour(&[], None, 1), None);
        assert_eq!(neighbour(&[], None, -1), None);
    }
}
