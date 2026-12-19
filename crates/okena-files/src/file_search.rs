//! File search dialog for quick file lookup.
//!
//! Provides a searchable list of files in the active project,
//! similar to VS Code's Cmd+P file picker.

use crate::file_scan::scan_files;
use crate::list_overlay::ListOverlayConfig;
use crate::theme::theme;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::h_flex;
use okena_ui::badge::keyboard_hint;
use okena_ui::empty_state::empty_state;
use okena_ui::file_icon::file_icon;
use okena_ui::modal::{modal_backdrop, modal_content, modal_header};
use okena_ui::selectable_list::selectable_list_item;
use okena_ui::simple_input::{InputChangedEvent, SimpleInputState};
use okena_ui::tokens::{ui_text, ui_text_ms, ui_text_sm};
use std::path::Path;

/// The flat file entry produced by the gpui-free scanner. Re-exported so the
/// dialog and existing `okena_files::file_search::FileEntry` imports keep
/// working after the scan logic moved to [`crate::file_scan`].
pub use crate::file_scan::FileEntry;

// Define Cancel action locally so we don't depend on the main app's keybindings
gpui::actions!(okena_files, [Cancel]);

/// Binary/non-openable file extensions that get pushed to the bottom of results.
const BINARY_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "bmp", "ico", "svg", "webp", "mp3", "mp4", "wav", "avi", "mov",
    "zip", "tar", "gz", "rar", "7z", "pdf", "woff", "woff2", "ttf", "eot", "exe", "bin",
];

/// Remembered state from the last file search session.
///
/// The `show_ignored` filter toggle is NOT stored here — it lives in
/// `AppSettings.file_finder` so it persists across app restarts and acts as
/// a global default. The caller seeds the dialog with that value and listens
/// for `FiltersChanged` events to write it back.
#[derive(Default)]
struct FileSearchMemory {
    query: String,
    selected_index: usize,
}

impl Global for FileSearchMemory {}

/// How a [`JumpTarget`]'s tag is coloured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JumpTone {
    #[default]
    Normal,
    /// It is waiting on the user.
    Attention,
    /// History: closed, or nothing running.
    Muted,
}

/// Somewhere the dialog can take you that is not a file of this project: an
/// agent session, or a project. The host supplies them and acts on the one
/// picked; the dialog only filters and lists them, above the files.
#[derive(Clone, Debug, Default)]
pub struct JumpTarget {
    /// Handed back in [`FileSearchDialogEvent::JumpSelected`].
    pub id: String,
    pub title: String,
    /// The second line: what it is about and where it works.
    pub detail: String,
    /// A short word at the right edge, such as the agent's state.
    pub tag: String,
    pub tone: JumpTone,
    /// Everything a query is matched against, beyond the title and detail.
    pub keywords: String,
    /// What it is, in a word, before the tag: "agent", "project".
    pub kind: &'static str,
    /// The row's icon. Empty for an agent's.
    pub icon: &'static str,
    /// The heading the switcher lists it under while nothing is typed, as
    /// the sidebar heads it ("Needs you", a project's name). Consecutive
    /// targets with the same section share one heading; empty for none.
    pub section: String,
    /// How far it is indented under the target above it: a sub-agent under
    /// the agent that started it.
    pub depth: usize,
}

impl JumpTarget {
    /// How well `words` (lowercase) match, or `None` when one of them is
    /// nowhere in the target. Plain substrings, not fuzzy: a target sits
    /// above every file, so it must not turn up for a query that merely
    /// shares its letters. A title match ranks above one in the rest.
    fn score(&self, words: &[&str]) -> Option<u32> {
        let title = self.title.to_lowercase();
        let rest = format!("{} {} {}", self.detail, self.keywords, self.tag).to_lowercase();
        let mut score = 0;
        for word in words {
            if title.contains(word) {
                score += 2;
            } else if rest.contains(word) {
                score += 1;
            } else {
                return None;
            }
        }
        Some(score)
    }
}

/// The targets matching `query`, best first, as indices into `targets`.
/// An empty query lists nothing beside files — the dialog opens as a file
/// list — and with `all_when_empty`, the switcher's case, every target in
/// the host's order.
fn filter_jumps(targets: &[JumpTarget], query: &str, all_when_empty: bool) -> Vec<usize> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return if all_when_empty {
            (0..targets.len()).collect()
        } else {
            Vec::new()
        };
    }
    let mut scored: Vec<(usize, u32)> = targets
        .iter()
        .enumerate()
        .filter_map(|(i, target)| target.score(&words).map(|score| (i, score)))
        .collect();
    // Stable: equal scores keep the host's order.
    scored.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    scored.into_iter().map(|(i, _)| i).collect()
}

/// Whether the recent switcher's shortcut is still held: Ctrl (Ctrl+Tab), or
/// Alt for someone who rebound it there.
fn held_switch_modifier(modifiers: &Modifiers) -> bool {
    modifiers.control || modifiers.alt
}

/// How many headings the switcher draws above the row `row` of `filtered`
/// (indices into `targets`): one per run of rows with the same non-empty
/// section, counting the row's own.
fn section_breaks(targets: &[JumpTarget], filtered: &[usize], row: usize) -> usize {
    let mut breaks = 0;
    let mut section: Option<&str> = None;
    for &i in filtered.iter().take(row + 1) {
        let this = targets[i].section.as_str();
        if section != Some(this) {
            section = Some(this);
            breaks += usize::from(!this.is_empty());
        }
    }
    breaks
}

/// File search dialog for finding files in a project
pub struct FileSearchDialog {
    focus_handle: FocusHandle,
    scroll_handle: UniformListScrollHandle,
    search_input: Entity<SimpleInputState>,
    /// The project whose files are listed. `None` for the switcher, which
    /// lists only jump targets and never touches a file.
    fs: Option<std::sync::Arc<dyn crate::project_fs::ProjectFs>>,
    files: Vec<FileEntry>,
    filtered_files: Vec<(usize, Vec<usize>)>,
    /// Non-file destinations and the ones matching the query. Listed above
    /// the files, so `selected_index` counts them first.
    jump_targets: Vec<JumpTarget>,
    filtered_jumps: Vec<usize>,
    selected_index: usize,
    /// The switcher's list, which is not uniform (it has headings).
    switcher_scroll: ScrollHandle,
    /// Where the switcher's selection starts with nothing typed.
    initial_index: usize,
    /// Whether the switcher shows headings: only while nothing is typed, when
    /// the list is in the sidebar's order. A query ranks the matches instead.
    headed: bool,
    /// The recent-session switcher: opened by a held shortcut, it switches
    /// when the modifier is let go, like switching windows.
    commit_on_release: bool,
    /// Whether the first frame has looked at the modifiers yet: a shortcut
    /// tapped and let go before the dialog had focus switches at once.
    release_checked: bool,
    project_name: String,
    config: ListOverlayConfig,
    show_ignored: bool,
    filter_popover_open: bool,
    filter_button_bounds: Option<Bounds<Pixels>>,
    loading: bool,
    error_message: Option<String>,
}

impl FileSearchDialog {
    /// Create a new file search dialog, restoring the last query if available.
    ///
    /// `show_ignored` comes from `AppSettings.file_finder` — the caller
    /// (overlay manager) reads it from the global settings and passes it in.
    /// When the user toggles the filter, the dialog emits
    /// [`FileSearchDialogEvent::FiltersChanged`] so the caller can persist
    /// the new value back to settings.
    pub fn new(
        fs: std::sync::Arc<dyn crate::project_fs::ProjectFs>,
        show_ignored: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let scroll_handle = UniformListScrollHandle::new();

        let project_name = fs.project_name();

        let config = ListOverlayConfig::new("Go to File")
            .searchable("Type to search files...")
            .size(650.0, 550.0)
            .key_context("FileSearchDialog");

        // Restore in-session memory (query + selected_index only — the
        // show_ignored filter lives in AppSettings and was passed in as a param).
        let memory = cx.try_global::<FileSearchMemory>();
        let (query, restored_index) = memory
            .map(|m| (m.query.clone(), m.selected_index))
            .unwrap_or_default();

        // Create search input entity
        let search_input = cx.new(|cx| {
            let mut input = SimpleInputState::new(cx).placeholder("Type to search files...");
            if !query.is_empty() {
                input.set_value(&query, cx);
                input.select_all(cx);
            }
            input
        });

        // Subscribe to input changes for filtering
        cx.subscribe(
            &search_input,
            |this: &mut Self, _, _: &InputChangedEvent, cx| {
                this.filter_files(cx);
                cx.notify();
            },
        )
        .detach();

        // Load files asynchronously to avoid blocking the UI thread (important for remote projects)
        let fs_for_scan = fs.clone();
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { fs_for_scan.list_files(show_ignored) })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(files) => {
                        this.files = files;
                        this.filter_files(cx);
                        if restored_index < this.row_count() {
                            this.selected_index = restored_index;
                        }
                    }
                    Err(error) => this.error_message = Some(error),
                }
                cx.notify();
            });
        })
        .detach();

        Self {
            focus_handle,
            scroll_handle,
            search_input,
            fs: Some(fs),
            files: Vec::new(),
            filtered_files: vec![],
            jump_targets: Vec::new(),
            filtered_jumps: Vec::new(),
            selected_index: 0,
            switcher_scroll: ScrollHandle::new(),
            initial_index: 0,
            headed: false,
            commit_on_release: false,
            release_checked: false,
            project_name,
            config,
            show_ignored,
            filter_popover_open: false,
            filter_button_bounds: None,
            loading: true,
            error_message: None,
        }
    }

    /// The switcher: the dialog with no files in it, listing `targets` alone —
    /// all of them, under their sections' headings, until a query narrows
    /// them. Starts on an empty box each time, with `selected` picked: where
    /// you were going last is not where you are going now.
    pub fn switcher(targets: Vec<JumpTarget>, selected: usize, cx: &mut Context<Self>) -> Self {
        let placeholder = "Switch to an agent or project...";
        let config = ListOverlayConfig::new("Switch To")
            .searchable(placeholder)
            .size(650.0, 550.0)
            .key_context("FileSearchDialog");
        let search_input = cx.new(|cx| SimpleInputState::new(cx).placeholder(placeholder));
        cx.subscribe(
            &search_input,
            |this: &mut Self, _, _: &InputChangedEvent, cx| {
                this.filter_files(cx);
                cx.notify();
            },
        )
        .detach();
        let filtered_jumps = (0..targets.len()).collect();
        let initial_index = selected.min(targets.len().saturating_sub(1));
        let switcher_scroll = ScrollHandle::new();
        switcher_scroll.scroll_to_item(initial_index + section_breaks(&targets, &(0..targets.len()).collect::<Vec<_>>(), initial_index));
        Self {
            focus_handle: cx.focus_handle(),
            scroll_handle: UniformListScrollHandle::new(),
            search_input,
            fs: None,
            files: Vec::new(),
            filtered_files: vec![],
            jump_targets: targets,
            filtered_jumps,
            selected_index: initial_index,
            switcher_scroll,
            initial_index,
            headed: true,
            commit_on_release: false,
            release_checked: false,
            project_name: String::new(),
            config,
            show_ignored: false,
            filter_popover_open: false,
            filter_button_bounds: None,
            loading: false,
            error_message: None,
        }
    }

    /// The recent-session switcher: `targets` in the order you were last in
    /// them, the one on screen first, starting on the one before it. Let go
    /// of the shortcut's modifier to switch; press it again to go further.
    pub fn recent_switcher(targets: Vec<JumpTarget>, cx: &mut Context<Self>) -> Self {
        let selected = usize::from(targets.len() > 1);
        let mut this = Self::switcher(targets, selected, cx);
        this.config.title = "Recent".to_string();
        this.headed = false;
        this.commit_on_release = true;
        this
    }

    /// Move the selection `delta` rows, wrapping: what pressing the recent
    /// switcher's shortcut again does.
    pub fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let rows = self.row_count();
        if rows == 0 {
            return;
        }
        self.selected_index = (self.selected_index as isize + delta).rem_euclid(rows as isize) as usize;
        self.scroll_switcher_to_selected();
        cx.notify();
    }

    /// Whether this is the switcher: targets only, no files.
    fn is_switcher(&self) -> bool {
        self.fs.is_none()
    }

    /// Offer `targets` beside the files: a query that matches one lists it
    /// above the files, and picking it emits
    /// [`FileSearchDialogEvent::JumpSelected`].
    pub fn with_jump_targets(mut self, targets: Vec<JumpTarget>, cx: &mut Context<Self>) -> Self {
        if !targets.is_empty() {
            self.search_input.update(cx, |input, _| {
                input.set_placeholder("Type to search files and agents...");
            });
        }
        self.jump_targets = targets;
        self.filter_files(cx);
        self
    }

    /// Rows in the list: matching targets, then matching files.
    fn row_count(&self) -> usize {
        self.filtered_jumps.len() + self.filtered_files.len()
    }

    /// Scan files in the project directory using the `ignore` crate.
    ///
    /// Thin delegate to the gpui-free [`crate::file_scan::scan_files`] so the
    /// dialog's behavior is unchanged while the scanning logic stays usable
    /// from headless (gpui-free) builds.
    pub fn scan_files(project_path: &Path, show_ignored: bool) -> Vec<FileEntry> {
        scan_files(project_path, show_ignored)
    }

    /// Save current state for next open.
    fn save_memory(&self, cx: &mut Context<Self>) {
        // The memory is the file finder's query; the switcher has none to keep.
        if self.is_switcher() {
            return;
        }
        cx.set_global(FileSearchMemory {
            query: self.search_input.read(cx).value().to_string(),
            selected_index: self.selected_index,
        });
    }

    /// Toggle the gitignore filter, re-scan, and emit `FiltersChanged` so
    /// the caller can persist the new value to settings.
    fn toggle_filter(&mut self, filter: &str, cx: &mut Context<Self>) {
        if filter == "ignored" {
            self.show_ignored = !self.show_ignored;
        } else {
            return;
        }
        cx.emit(FileSearchDialogEvent::FiltersChanged {
            show_ignored: self.show_ignored,
        });
        self.rescan(cx);
        cx.notify();
    }

    /// Re-scan files in the background using current filter flags.
    fn rescan(&mut self, cx: &mut Context<Self>) {
        let Some(fs) = self.fs.clone() else {
            return;
        };
        let show_ignored = self.show_ignored;
        self.loading = true;
        self.error_message = None;
        self.files.clear();
        self.filtered_files.clear();
        self.selected_index = 0;
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { fs.list_files(show_ignored) })
                .await;
            let _ = entity.update(cx, |this, cx| {
                // Discard if flag changed during scan (newer rescan in flight)
                if this.show_ignored != show_ignored {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(files) => {
                        this.files = files;
                        this.filter_files(cx);
                    }
                    Err(error) => this.error_message = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Close the dialog, saving state for next open.
    fn close(&self, cx: &mut Context<Self>) {
        self.save_memory(cx);
        cx.emit(FileSearchDialogEvent::Close);
    }

    /// Open the currently selected file.
    fn open_selected(&self, cx: &mut Context<Self>) {
        if let Some(&jump) = self.filtered_jumps.get(self.selected_index) {
            self.save_memory(cx);
            cx.emit(FileSearchDialogEvent::JumpSelected(
                self.jump_targets[jump].id.clone(),
            ));
            return;
        }
        let file_row = self.selected_index - self.filtered_jumps.len();
        if let Some(&(file_index, _)) = self.filtered_files.get(file_row) {
            let file = &self.files[file_index];
            self.save_memory(cx);
            cx.emit(FileSearchDialogEvent::FileSelected(
                file.relative_path.clone(),
            ));
        }
    }

    fn select_prev(&mut self) -> bool {
        if self.is_switcher() {
            if self.selected_index == 0 {
                return false;
            }
            self.selected_index -= 1;
            self.scroll_switcher_to_selected();
            return true;
        }
        crate::list_overlay::select_prev(&mut self.selected_index, &self.scroll_handle)
    }

    fn select_next(&mut self) -> bool {
        let rows = self.row_count();
        if self.is_switcher() {
            if self.selected_index + 1 >= rows {
                return false;
            }
            self.selected_index += 1;
            self.scroll_switcher_to_selected();
            return true;
        }
        crate::list_overlay::select_next(
            &mut self.selected_index,
            rows,
            &self.scroll_handle,
        )
    }

    /// Keep the switcher's selected row in view. Its list has a heading
    /// before each section, so the row's child index counts them too.
    fn scroll_switcher_to_selected(&self) {
        let headings = if self.headed {
            section_breaks(&self.jump_targets, &self.filtered_jumps, self.selected_index)
        } else {
            0
        };
        self.switcher_scroll.scroll_to_item(self.selected_index + headings);
    }

    /// Filter files based on the search query using fuzzy matching with scoring.
    fn filter_files(&mut self, cx: &Context<Self>) {
        let query = self.search_input.read(cx).value().to_lowercase();
        self.filtered_jumps = filter_jumps(&self.jump_targets, &query, self.is_switcher());

        if query.is_empty() {
            self.filtered_files = (0..self.files.len()).map(|i| (i, vec![])).collect();
        } else {
            let mut scored: Vec<(usize, i32, Vec<usize>)> = self
                .files
                .iter()
                .enumerate()
                .filter_map(|(i, file)| {
                    let text = file.relative_path.to_lowercase();
                    Self::fuzzy_score(&text, &query, &file.filename, &file.relative_path)
                        .map(|(score, positions)| (i, score, positions))
                })
                .collect();

            scored.sort_by_key(|b| std::cmp::Reverse(b.1));
            self.filtered_files = scored.into_iter().map(|(i, _, pos)| (i, pos)).collect();
        }

        // With nothing typed the switcher starts where its host said; a query
        // starts on its best match.
        self.headed = self.is_switcher() && query.trim().is_empty();
        self.selected_index = if self.headed {
            self.initial_index
        } else {
            0
        };
        if self.is_switcher() {
            self.scroll_switcher_to_selected();
        }
    }

    /// Fuzzy match with scoring using nucleo-matcher. Returns (score, matched_byte_positions) or None.
    fn fuzzy_score(
        text: &str,
        query: &str,
        filename: &str,
        relative_path: &str,
    ) -> Option<(i32, Vec<usize>)> {
        if query.is_empty() {
            return Some((0, vec![]));
        }

        use nucleo_matcher::{Config, Matcher, Utf32Str};

        let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
        let mut haystack_buf = Vec::new();
        let mut needle_buf = Vec::new();
        let mut indices: Vec<u32> = Vec::new();

        let haystack = Utf32Str::new(text, &mut haystack_buf);
        let needle = Utf32Str::new(query, &mut needle_buf);

        // Run nucleo fuzzy matching
        let nucleo_score = matcher.fuzzy_indices(haystack, needle, &mut indices)?;
        let mut score = nucleo_score as i32;

        // Convert char indices to byte positions
        let char_to_byte: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let positions: Vec<usize> = indices
            .iter()
            .filter_map(|&idx| char_to_byte.get(idx as usize).copied())
            .collect();

        // Additional bonuses on top of nucleo's score

        // Filename match bonus
        let filename_lower = filename.to_lowercase();
        let filename_start_byte = text.len().saturating_sub(filename_lower.len());
        for &pos in &positions {
            if pos >= filename_start_byte {
                score += 25;
            }
        }

        // Exact filename match bonus
        if filename_lower == query {
            score += 200;
        } else if filename_lower.starts_with(query) {
            score += 100;
        } else if filename_lower.contains(query) {
            score += 50;
        }

        // Shorter path bonus
        score -= (relative_path.len() / 8) as i32;

        // Binary extension penalty
        if let Some(ext) = std::path::Path::new(relative_path)
            .extension()
            .and_then(|e| e.to_str())
            && BINARY_EXTENSIONS.contains(&ext.to_lowercase().as_str())
        {
            score -= 1000;
        }

        Some((score, positions))
    }

    /// Build a `StyledText` with highlighted match positions.
    fn styled_text_with_highlights(
        text: &str,
        positions: &[usize],
        accent_color: u32,
    ) -> StyledText {
        let highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = positions
            .iter()
            .filter_map(|&pos| {
                // Find the byte length of the char at this position
                let ch = text.get(pos..)?.chars().next()?;
                Some((
                    pos..pos + ch.len_utf8(),
                    HighlightStyle {
                        color: Some(rgb(accent_color).into()),
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                ))
            })
            .collect();

        StyledText::new(text.to_string()).with_highlights(highlights)
    }

    /// Render a jump target's row: the same two lines as a file's, so the
    /// list stays uniform.
    fn render_jump_row(&self, row: usize, target: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let target = &self.jump_targets[target];
        let tag_color = match target.tone {
            JumpTone::Normal => t.text_secondary,
            JumpTone::Attention => t.warning,
            JumpTone::Muted => t.text_muted,
        };
        selectable_list_item(
            ElementId::Name(format!("jump-{row}").into()),
            row == self.selected_index,
            &t,
        )
        .w_full()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _window, cx| {
                this.selected_index = row;
                this.open_selected(cx);
            }),
        )
        .gap(px(8.0))
        .pl(px(12.0 + 14.0 * target.depth.min(4) as f32))
        .child(
            svg()
                .path(if target.icon.is_empty() {
                    "icons/bot.svg"
                } else {
                    target.icon
                })
                .flex_shrink_0()
                .size(px(14.0))
                .text_color(rgb(t.border_active)),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .overflow_hidden()
                .child(
                    div()
                        .text_size(ui_text(13.0, cx))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.text_primary))
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(target.title.clone()),
                )
                .child(
                    div()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_muted))
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(if target.detail.is_empty() {
                            "\u{00A0}".to_string()
                        } else {
                            target.detail.clone()
                        }),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(ui_text_ms(cx))
                .text_color(rgb(tag_color))
                .child(match (target.kind, target.tag.as_str()) {
                    ("", tag) => tag.to_string(),
                    (kind, "") => kind.to_string(),
                    (kind, tag) => format!("{kind} · {tag}"),
                }),
        )
        .into_any_element()
    }

    /// Render a single file row.
    fn render_file_row(
        &self,
        filtered_index: usize,
        file_index: usize,
        match_positions: &[usize],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let file = &self.files[file_index];
        let is_selected = filtered_index == self.selected_index;

        let filename = &file.filename;
        let relative_path = &file.relative_path;

        // Get directory portion of the path
        let dir_path = if relative_path.contains('/') || relative_path.contains('\\') {
            let path = std::path::Path::new(relative_path.as_str());
            path.parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };

        // Split match positions into dir vs filename ranges
        let filename_start = if relative_path.len() >= filename.len() {
            relative_path.len() - filename.len()
        } else {
            0
        };

        let dir_positions: Vec<usize> = match_positions
            .iter()
            .filter(|&&p| p < filename_start)
            .copied()
            .collect();

        let filename_positions: Vec<usize> = match_positions
            .iter()
            .filter(|&&p| p >= filename_start)
            .map(|&p| p - filename_start)
            .collect();

        let filename_element =
            Self::styled_text_with_highlights(filename, &filename_positions, t.border_active);
        let dir_element = if dir_path.is_empty() {
            StyledText::new("\u{00A0}".to_string())
        } else {
            Self::styled_text_with_highlights(&dir_path, &dir_positions, t.border_active)
        };

        selectable_list_item(
            ElementId::Name(format!("file-{}", filtered_index).into()),
            is_selected,
            &t,
        )
        .w_full()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _window, cx| {
                this.selected_index = filtered_index;
                this.open_selected(cx);
            }),
        )
        .gap(px(8.0))
        .child(file_icon(filename, &t, cx))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .overflow_hidden()
                .child(
                    div()
                        .text_size(ui_text(13.0, cx))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.text_primary))
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(filename_element),
                )
                .child(
                    div()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_muted))
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(dir_element),
                ),
        )
    }

    /// The switcher's list: every matching target, and while nothing is
    /// typed a heading above each section, as the sidebar heads it.
    fn render_switcher_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let headed = self.headed;
        let mut children: Vec<AnyElement> = Vec::new();
        let mut section: Option<&str> = None;
        for (row, &target) in self.filtered_jumps.iter().enumerate() {
            let this_section = self.jump_targets[target].section.as_str();
            if headed && section != Some(this_section) {
                section = Some(this_section);
                if !this_section.is_empty() {
                    children.push(
                        div()
                            .px(px(12.0))
                            .pt(px(if row == 0 { 4.0 } else { 10.0 }))
                            .pb(px(2.0))
                            .text_size(ui_text_ms(cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_muted))
                            .child(this_section.to_uppercase())
                            .into_any_element(),
                    );
                }
            }
            children.push(self.render_jump_row(row, target, cx));
        }
        div()
            .id("switcher-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.switcher_scroll)
            .children(children)
            .into_any_element()
    }

    fn render_filter_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let active_count = self.show_ignored as u8;

        let entity = cx.entity().downgrade();
        let entity2 = entity.clone();

        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(rgb(t.border))
            .child(crate::list_overlay::file_filter_button(
                "filter-btn",
                active_count,
                &t,
                cx,
                move |_, _, cx| {
                    if let Some(e) = entity.upgrade() {
                        e.update(cx, |this, cx| {
                            this.filter_popover_open = !this.filter_popover_open;
                            cx.notify();
                        });
                    }
                },
                move |bounds, _, cx| {
                    if let Some(e) = entity2.upgrade() {
                        e.update(cx, |this, _| this.filter_button_bounds = Some(bounds));
                    }
                },
            ))
    }
}

/// Events emitted by the file search dialog.
#[derive(Clone, Debug)]
pub enum FileSearchDialogEvent {
    /// Dialog was closed without selection.
    Close,
    /// A [`JumpTarget`] was picked. Carries its id.
    JumpSelected(String),
    /// A file was selected. Carries the project-relative path so callers don't
    /// need to know about absolute path semantics (which differ between local
    /// and remote projects).
    FileSelected(String),
    /// User toggled the gitignore filter. The caller persists this to
    /// settings so the new state becomes the default for future opens.
    FiltersChanged { show_ignored: bool },
}

impl EventEmitter<FileSearchDialogEvent> for FileSearchDialog {}

impl okena_ui::overlay::CloseEvent for FileSearchDialogEvent {
    fn is_close(&self) -> bool {
        matches!(self, Self::Close)
    }
}

impl Render for FileSearchDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let focus_handle = self.focus_handle.clone();
        let project_name = self.project_name.clone();

        // Focus search input on first render
        crate::list_overlay::focus_input(&self.search_input, window, cx);

        // The recent switcher switches when its modifier is let go; a tap
        // that was over before this first frame switches now.
        if self.commit_on_release && !self.release_checked {
            self.release_checked = true;
            if !held_switch_modifier(&window.modifiers()) {
                cx.defer_in(window, |this, _window, cx| {
                    if this.commit_on_release {
                        this.commit_on_release = false;
                        this.open_selected(cx);
                    }
                });
            }
        }

        modal_backdrop("file-search-backdrop", &t)
            .track_focus(&focus_handle)
            .key_context(self.config.key_context.as_str())
            .items_start()
            .pt(px(80.0))
            .on_action(cx.listener(|this, _: &Cancel, _window, cx| {
                this.close(cx);
            }))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _window, cx| {
                if this.commit_on_release && !held_switch_modifier(&event.modifiers) {
                    this.commit_on_release = false;
                    this.open_selected(cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                match event.keystroke.key.as_str() {
                    "up" if this.select_prev() => {
                        cx.notify();
                    }
                    "down" if this.select_next() => {
                        cx.notify();
                    }
                    "enter" => this.open_selected(cx),
                    "escape" => this.close(cx),
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _window, cx| {
                    this.close(cx);
                }),
            )
            .child(
                modal_content("file-search-modal", &t)
                    .relative()
                    .w(px(self.config.width))
                    .h(px(self.config.max_height))
                    .child(modal_header(
                        &self.config.title,
                        Some(if self.is_switcher() {
                            "Agents and projects in this space".to_string()
                        } else {
                            format!("Searching in {}", project_name)
                        }),
                        &t,
                        cx,
                        cx.listener(|this, _, _window, cx| this.close(cx)),
                    ))
                    .child(crate::list_overlay::search_input_row(
                        &self.search_input,
                        &t,
                        cx,
                    ))
                    .when(!self.is_switcher(), |d| d.child(self.render_filter_bar(cx)))
                    .child(if self.row_count() == 0 && self.loading {
                        div()
                            .flex_1()
                            .child(empty_state("Loading files…", &t, cx))
                            .into_any_element()
                    } else if let Some(error) =
                        self.error_message.as_ref().filter(|_| self.row_count() == 0)
                    {
                        div()
                            .flex_1()
                            .child(empty_state(error, &t, cx))
                            .into_any_element()
                    } else if self.row_count() == 0 {
                        div()
                            .flex_1()
                            .child(empty_state(
                                if self.is_switcher() {
                                    "No matching agents or projects"
                                } else if self.files.is_empty() {
                                    "No files found in project"
                                } else {
                                    "No matching files"
                                },
                                &t,
                                cx,
                            ))
                            .into_any_element()
                    } else if self.is_switcher() {
                        self.render_switcher_list(cx)
                    } else {
                        let filtered = self.filtered_files.clone();
                        let jumps = self.filtered_jumps.clone();
                        let rows = self.row_count();
                        let view = cx.entity().clone();
                        uniform_list("file-list", rows, move |range, _window, cx| {
                            view.update(cx, |this, cx| {
                                range
                                    .map(|i| match jumps.get(i) {
                                        Some(&target) => this.render_jump_row(i, target, cx),
                                        None => {
                                            let (file_index, positions) =
                                                &filtered[i - jumps.len()];
                                            this.render_file_row(i, *file_index, positions, cx)
                                                .into_any_element()
                                        }
                                    })
                                    .collect()
                            })
                        })
                        .flex_1()
                        .track_scroll(&self.scroll_handle)
                        .into_any_element()
                    })
                    .child(
                        // Footer with hints
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .border_t_1()
                            .border_color(rgb(t.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .gap(px(16.0))
                                    .child(keyboard_hint(
                                        "Enter",
                                        if self.is_switcher() { "to switch" } else { "to open" },
                                        &t,
                                    ))
                                    .child(keyboard_hint("Esc", "to close", &t)),
                            )
                            .child(
                                div()
                                    .text_size(ui_text_sm(cx))
                                    .text_color(rgb(t.text_muted))
                                    .child(if self.is_switcher() {
                                        format!(
                                            "{} of {}",
                                            self.filtered_jumps.len(),
                                            self.jump_targets.len()
                                        )
                                    } else if self.jump_targets.is_empty() {
                                        format!("{} files", self.files.len())
                                    } else {
                                        format!(
                                            "{} files · {} agents",
                                            self.files.len(),
                                            self.jump_targets.len()
                                        )
                                    }),
                            ),
                    )
                    // Filter popover backdrop + overlay (at modal level, like settings dropdowns)
                    .when(self.filter_popover_open, |modal| {
                        modal.child(
                            div()
                                .id("filter-popover-backdrop")
                                .absolute()
                                .inset_0()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.filter_popover_open = false;
                                        cx.notify();
                                    }),
                                ),
                        )
                    })
                    .when_some(
                        self.filter_popover_open
                            .then_some(self.filter_button_bounds)
                            .flatten(),
                        |modal, bounds| {
                            let entity = cx.entity().downgrade();
                            modal.child(crate::list_overlay::file_filter_popover(
                                bounds,
                                self.show_ignored,
                                &t,
                                cx,
                                move |filter, _, cx| {
                                    if let Some(e) = entity.upgrade() {
                                        e.update(cx, |this, cx| this.toggle_filter(filter, cx));
                                    }
                                },
                            ))
                        },
                    ),
            )
    }
}

impl Focusable for FileSearchDialog {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod jump_tests {
    use super::{JumpTarget, filter_jumps, section_breaks};

    fn target(id: &str, title: &str, detail: &str, keywords: &str) -> JumpTarget {
        JumpTarget {
            id: id.into(),
            title: title.into(),
            detail: detail.into(),
            keywords: keywords.into(),
            ..Default::default()
        }
    }

    fn ids(targets: &[JumpTarget], query: &str) -> Vec<String> {
        filter_jumps(targets, query, false)
            .into_iter()
            .map(|i| targets[i].id.clone())
            .collect()
    }

    #[test]
    fn the_switcher_lists_every_target_until_a_query_narrows_them() {
        let targets = [target("a", "Fix login", "", ""), target("b", "okena", "", "")];
        assert_eq!(filter_jumps(&targets, " ", true), [0, 1]);
        assert_eq!(filter_jumps(&targets, "oke", true), [1]);
    }

    #[test]
    fn each_run_of_a_named_section_gets_one_heading() {
        let at = |section: &str| JumpTarget {
            section: section.into(),
            ..Default::default()
        };
        let targets = [at(""), at("Needs you"), at("Needs you"), at("Working")];
        let all = [0, 1, 2, 3];
        // The unnamed top has no heading; each named run has one.
        assert_eq!(section_breaks(&targets, &all, 0), 0);
        assert_eq!(section_breaks(&targets, &all, 2), 1);
        assert_eq!(section_breaks(&targets, &all, 3), 2);
    }

    #[test]
    fn an_empty_query_lists_no_targets() {
        let targets = [target("a", "Fix login", "", "")];
        assert!(ids(&targets, "").is_empty());
        assert!(ids(&targets, "   ").is_empty());
    }

    #[test]
    fn title_description_and_project_are_all_searched() {
        let targets = [
            target("a", "Fix login", "tokens expire too early", "okena"),
            target("b", "Web agents", "port the sidebar", "nance web"),
        ];
        assert_eq!(ids(&targets, "LOGIN"), ["a"]);
        assert_eq!(ids(&targets, "sidebar"), ["b"]);
        assert_eq!(ids(&targets, "okena"), ["a"]);
        // Every word has to be somewhere; they need not be together.
        assert_eq!(ids(&targets, "web nance"), ["b"]);
        assert!(ids(&targets, "web okena").is_empty());
    }

    #[test]
    fn letters_in_order_are_not_a_match_and_titles_rank_first() {
        let targets = [
            target("a", "Billing", "mentions the web client", ""),
            target("b", "Web client", "", ""),
        ];
        // "wbc" would fuzzy-match "Web client"; a target must contain it.
        assert!(ids(&targets, "wbc").is_empty());
        assert_eq!(ids(&targets, "web"), ["b", "a"]);
    }
}
