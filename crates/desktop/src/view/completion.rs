//! `@` file and `/` command completion for the prompt composer.
//!
//! The window only recognises the token under the caret and renders the
//! worker's bounded answer; it never walks the filesystem. Every answer is
//! tagged with a monotonically increasing request id, so a result for an old
//! query, caret or project is dropped instead of replacing the current menu.

use std::path::Path;

use rune::{El, Key, KeyEvent, Mods, ScrollSpec, TextEdit, Tx, col, icon, row, text};
use rune_kit::{Kit, Placement, popover};
use rune_theme_opencode::icons;

use super::{State, style::UI};
use crate::{DesktopAnswer, DesktopPane, DesktopPaneEntry};

/// Matches the worker's bounded file list.
const FILE_ENTRIES: usize = 25;
/// The worker bounds commands itself; this only protects the menu from a
/// caller that grows that bound again.
const COMMAND_ENTRIES: usize = 80;
/// The listbox the prompt field controls while a menu is open.
pub(super) const LIST_KEY: &str = "composer-completion-list";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
	File,
	Command,
}

impl Mode {
	const fn wire(self) -> &'static str {
		match self {
			Self::File => "file",
			Self::Command => "command",
		}
	}

	const fn label(self) -> &'static str {
		match self {
			Self::File => "Files",
			Self::Command => "Commands",
		}
	}

	const fn loading(self) -> &'static str {
		match self {
			Self::File => "Searching files…",
			Self::Command => "Finding commands…",
		}
	}

	const fn empty(self) -> &'static str {
		match self {
			Self::File => "No matching files",
			Self::Command => "No matching commands",
		}
	}

	const fn limit(self) -> usize {
		match self {
			Self::File => FILE_ENTRIES,
			Self::Command => COMMAND_ENTRIES,
		}
	}
}

/// One completion token under the caret. `start` is the sigil's byte offset;
/// `end` is where acceptance stops replacing (the whole token, including a
/// closing quote or trailing punctuation).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Token {
	mode:  Mode,
	start: usize,
	end:   usize,
	query: String,
}

#[derive(Clone)]
struct Entry {
	path:   String,
	label:  String,
	detail: String,
}

enum LoadState {
	Loading,
	Empty,
	Ready,
	Error(String),
}

struct Request {
	id:       u64,
	mode:     Mode,
	start:    usize,
	end:      usize,
	query:    String,
	entries:  Vec<Entry>,
	selected: usize,
	state:    LoadState,
}

/// Completion state for one composer. `clear` invalidates answers without
/// resetting the serial, so a late reply can never match a new request.
#[derive(Default)]
pub(super) struct Completion {
	request:    Option<Request>,
	suppressed: Option<(Mode, usize)>,
	serial:     u64,
}

impl Completion {
	pub(super) fn is_open(&self) -> bool {
		self.request.is_some()
	}

	/// The row the prompt field names as its active descendant.
	pub(super) fn active_key(&self) -> Option<String> {
		let request = self.request.as_ref()?;
		(!request.entries.is_empty())
			.then(|| item_key(request.selected.min(request.entries.len() - 1)))
	}

	/// Invalidate every in-flight answer and close the menu. Request ids keep
	/// increasing so a stale answer is ignored even after new requests.
	pub(super) fn clear(&mut self) {
		self.request = None;
		self.suppressed = None;
	}

	fn dismiss(&mut self) {
		if let Some(request) = &self.request {
			self.suppressed = Some((request.mode, request.start));
		}
		self.request = None;
	}

	fn fail(&mut self, message: impl Into<String>) {
		if let Some(request) = &mut self.request {
			request.state = LoadState::Error(message.into());
		}
	}

	fn next_id(&mut self) -> u64 {
		self.serial = self.serial.wrapping_add(1).max(1);
		self.serial
	}
}

/// Accept a worker answer. Only the open request's id is admitted; every other
/// pane is a result for a caret, query or session that no longer exists.
pub(super) fn apply(completion: &mut Completion, pane: DesktopPane) {
	if pane.kind != "composer-complete" {
		return;
	}
	let Ok(id) = pane.request_id.parse::<u64>() else {
		return;
	};
	let Some(request) = completion.request.as_mut() else {
		return;
	};
	if request.id != id {
		return;
	}
	let had_entries = !pane.entries.is_empty();
	let entries: Vec<Entry> = pane
		.entries
		.into_iter()
		.filter_map(|entry| parse_entry(request.mode, entry))
		.take(request.mode.limit())
		.collect();
	request.selected = 0;
	if !pane.error.trim().is_empty() {
		request.entries.clear();
		request.state = LoadState::Error(clean_message(&pane.error));
		return;
	}
	if entries.is_empty() {
		request.entries.clear();
		request.state = if had_entries {
			LoadState::Error("Suggestions could not be read.".to_owned())
		} else {
			LoadState::Empty
		};
		return;
	}
	request.entries = entries;
	request.state = LoadState::Ready;
}

/// Re-read the token after an edit. A new query starts a new request; the old
/// answer, when it arrives, carries an id this menu no longer has.
pub(super) fn sync(s: &mut State) {
	if s.closing || s.switching || s.composer_pending || !super::composer::ready(s) {
		s.composer_completion.clear();
		return;
	}
	let (start, end) = s.composer.range();
	let token = (start == end)
		.then(|| token_at(&s.composer.text, start))
		.flatten();
	let Some(token) = token else {
		s.composer_completion.clear();
		return;
	};
	if s.composer_completion.suppressed == Some((token.mode, token.start)) {
		s.composer_completion.request = None;
		return;
	}
	s.composer_completion.suppressed = None;
	let unchanged = s
		.composer_completion
		.request
		.as_ref()
		.is_some_and(|request| {
			request.mode == token.mode && request.start == token.start && request.query == token.query
		});
	if unchanged {
		if let Some(request) = &mut s.composer_completion.request {
			request.end = token.end;
		}
		return;
	}
	let id = s.composer_completion.next_id();
	let mode = token.mode;
	let query = token.query.clone();
	s.composer_completion.request = Some(Request {
		id,
		mode,
		start: token.start,
		end: token.end,
		query: token.query,
		entries: Vec::new(),
		selected: 0,
		state: LoadState::Loading,
	});
	s.emit("composer-complete", query, vec![
		DesktopAnswer { id: "requestId".to_owned(), value: id.to_string() },
		DesktopAnswer { id: "mode".to_owned(), value: mode.wire().to_owned() },
	]);
}

/// A caret move only keeps a menu that still describes the same token; moving
/// outside it (or changing the query) drops the menu and its pending answer.
pub(super) fn selection(s: &mut State) {
	let (start, end) = s.composer.range();
	let token = (start == end)
		.then(|| token_at(&s.composer.text, start))
		.flatten();
	let Some(request) = &s.composer_completion.request else {
		return;
	};
	let keep = token.as_ref().is_some_and(|token| {
		token.mode == request.mode && token.start == request.start && token.query == request.query
	});
	if !keep {
		s.composer_completion.clear();
	}
}

/// Up/Down/Enter choose while a list is open; Escape dismisses it. Normal
/// Enter/Ctrl+Enter still submit when the menu has nothing selectable.
pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	if !s.composer_completion.is_open() || event.mods != Mods::default() {
		return false;
	}
	match event.key {
		Key::Escape => {
			s.composer_completion.dismiss();
			true
		},
		Key::Up | Key::Down => {
			let Some(request) = &mut s.composer_completion.request else {
				return true;
			};
			let count = request.entries.len();
			if count == 0 {
				return true;
			}
			let index = request.selected.min(count - 1);
			request.selected = if event.key == Key::Up {
				index.saturating_sub(1)
			} else {
				(index + 1).min(count - 1)
			};
			let key = item_key(request.selected);
			tx.scroll_into_view(key);
			true
		},
		Key::Enter if !tx.key_repeat() => {
			let index = s.composer_completion.request.as_ref().and_then(|request| {
				(!request.entries.is_empty()).then(|| request.selected.min(request.entries.len() - 1))
			});
			match index {
				Some(index) => {
					if exact_command_selected(s, index) {
						return false;
					}
					choose(s, index, tx);
					true
				},
				None => false,
			}
		},
		Key::Enter => true,
		_ => false,
	}
}

/// Enter sends the literal command when the first suggestion is exactly what
/// the user typed and no arguments follow. A near miss or a lower selection
/// still accepts the suggestion, as does Ctrl+Enter everywhere.
fn exact_command_selected(s: &State, index: usize) -> bool {
	let Some(request) = &s.composer_completion.request else {
		return false;
	};
	if request.mode != Mode::Command || index != 0 || request.query.is_empty() {
		return false;
	}
	let Some(entry) = request.entries.first() else {
		return false;
	};
	let (start, end) = s.composer.range();
	start == end
		&& end == s.composer.text.len()
		&& request.end == end
		&& entry.path.strip_prefix('/') == Some(request.query.as_str())
}

fn choose(s: &mut State, index: usize, tx: &mut Tx) {
	let Some(request) = s.composer_completion.request.as_ref() else {
		return;
	};
	let mode = request.mode;
	let start = request.start;
	let query = request.query.clone();
	let Some(entry) = request.entries.get(index).cloned() else {
		return;
	};
	let (start_caret, end_caret) = s.composer.range();
	if start_caret != end_caret {
		s.composer_completion.clear();
		return;
	}
	let Some(token) = token_at(&s.composer.text, start_caret) else {
		s.composer_completion.clear();
		return;
	};
	if token.mode != mode || token.start != start || token.query != query {
		s.composer_completion.clear();
		return;
	}
	match mode {
		Mode::File => match s.attachments.add_path(Path::new(&entry.path)) {
			Ok(()) => {
				replace_token(&mut s.composer, token.start, token.end, "");
				s.composer_completion.clear();
				tx.focus_when_shown("composer", tx.by_keys());
			},
			Err(error) => s
				.composer_completion
				.fail(format!("Cannot attach {}: {error}", entry.label)),
		},
		Mode::Command => {
			if !entry.path.starts_with('/') || entry.path.chars().any(char::is_whitespace) {
				s.composer_completion
					.fail("That command is not usable here.");
				return;
			}
			let followed_by_space = s.composer.text[token.end..]
				.chars()
				.next()
				.is_some_and(char::is_whitespace);
			let replacement = if followed_by_space {
				entry.path.clone()
			} else {
				format!("{} ", entry.path)
			};
			replace_token(&mut s.composer, token.start, token.end, &replacement);
			s.composer_completion.clear();
			tx.focus_when_shown("composer", tx.by_keys());
		},
	}
}

pub(super) fn mount(s: &State, kit: &Kit, layer: &mut Vec<El>, width: f32) {
	if !visible(s) {
		return;
	}
	let Some(request) = &s.composer_completion.request else {
		return;
	};
	let (start, end) = s.composer.range();
	if start != end {
		return;
	}
	let Some(token) = token_at(&s.composer.text, start) else {
		return;
	};
	if token.mode != request.mode || token.start != request.start || token.query != request.query {
		return;
	}
	let available = (width - 32.0).max(0.0);
	let panel_width = available.clamp(available.min(220.0), 620.0);
	let label_width = entry_label_width(&request.entries, panel_width);
	let mut list = col().w_full().padding(4.0).gap(1.0);
	match &request.state {
		LoadState::Error(message) => {
			list = list.child(message_row(kit, message, true));
		},
		LoadState::Loading => {
			list = list.child(message_row(kit, request.mode.loading(), false));
		},
		LoadState::Empty => {
			list = list.child(message_row(kit, request.mode.empty(), false));
		},
		LoadState::Ready => {},
	}
	for (index, entry) in request.entries.iter().enumerate() {
		list = list.child(item_row(kit, index, entry, index == request.selected, label_width));
	}
	let panel = col()
		.key("composer-completion")
		.role("group")
		.label_static(request.mode.label())
		.w(panel_width)
		.min_h(0.0)
		.shrink()
		.radius(10.0)
		.fill(kit.c.bg_base)
		.border(1.0, kit.c.border_base)
		.child(
			kit.scroll_bar(
				col()
					.key(LIST_KEY)
					.role("listbox")
					.label_static(request.mode.label())
					.w_full()
					.max_h(280.0)
					.min_h(0.0)
					.shrink()
					.scroll(ScrollSpec::default())
					.child(list),
			),
		);
	layer.push(popover::anchored(
		kit,
		kit.elevate(panel, &kit.elevation.floating),
		"composer-box",
		Placement::TopStart,
		6.0,
	));
}

/// The identity column: wide enough for the longest visible label, but never
/// so wide that descriptions lose their half of the menu.
fn entry_label_width(entries: &[Entry], panel_width: f32) -> f32 {
	const CHAR: f32 = 7.2;
	let floor = (panel_width * 0.3).clamp(32.0, 64.0);
	let longest = entries
		.iter()
		.map(|entry| entry.label.chars().count())
		.max()
		.unwrap_or(0);
	let wanted = longest as f32 * CHAR + 2.0;
	let ceiling = (panel_width * 0.42).max(floor);
	wanted.clamp(floor, ceiling)
}

fn item_row(kit: &Kit, index: usize, entry: &Entry, active: bool, label_width: f32) -> El {
	let label = if entry.detail.is_empty() {
		entry.label.clone()
	} else {
		format!("{}, {}", entry.label, entry.detail)
	};
	let mut line = row()
		.key(item_key(index))
		.role("option")
		.label(label)
		.w_full()
		.h(32.0)
		.radius(6.0)
		.center_y()
		.pl(10.0)
		.pr(8.0)
		.gap(8.0)
		.tab_index(-1)
		.preserve_focus_on_press(true)
		.hover(kit.c.hover)
		.press(kit.c.pressed)
		.child(
			row().w(label_width).center_y().child(
				text(entry.label.clone())
					.key(item_label_key(index))
					.font(UI)
					.color(kit.c.text_base)
					.w_full()
					.truncate()
					.a11y_hidden(),
			),
		)
		.on_press_tx(move |s: &mut State, tx: &mut Tx| choose(s, index, tx));
	if !entry.detail.is_empty() {
		line = line.child(
			text(entry.detail.clone())
				.key(item_detail_key(index))
				.font(UI)
				.color(kit.c.text_muted)
				.grow(1.0)
				.truncate()
				.min_w(0.0)
				.a11y_hidden(),
		);
	}
	if active {
		line = line.fill(kit.c.hover);
	}
	line
}

fn message_row(kit: &Kit, message: &str, warning: bool) -> El {
	let mut line = row().w_full().px(10.0).py(8.0).gap(6.0).items_start();
	if warning {
		line = line.child(
			icon(&icons::WARNING, 14.0)
				.color(kit.c.warning.icon)
				.a11y_hidden(),
		);
	}
	line.child(
		text(message.to_owned())
			.font(UI)
			.color(if warning {
				kit.c.text_base
			} else {
				kit.c.text_muted
			})
			.wrap()
			.shrink()
			.min_w(0.0),
	)
}

fn visible(s: &State) -> bool {
	!s.closing
		&& !s.switching
		&& !s.composer_pending
		&& super::composer::ready(s)
		&& s.settings.is_none()
		&& s.dialog.is_none()
		&& s.picker.is_none()
		&& s.palette.is_none()
		&& !s.extensions.is_open()
		&& s.navigation.overlay.is_none()
		&& !s.navigation.home
		&& !s.find.visible
}

fn item_key(index: usize) -> String {
	format!("composer-completion-item-{index}")
}

fn item_label_key(index: usize) -> String {
	format!("{}-label", item_key(index))
}

fn item_detail_key(index: usize) -> String {
	format!("{}-detail", item_key(index))
}

fn replace_token(editor: &mut TextEdit, start: usize, end: usize, replacement: &str) {
	let len = editor.text.len();
	let start = start.min(len);
	let end = end.min(len).max(start);
	editor.set_selection(start, end);
	editor.insert(replacement);
	editor.set_caret(start + replacement.len());
}

fn parse_entry(mode: Mode, entry: DesktopPaneEntry) -> Option<Entry> {
	let path = entry.path.trim().to_owned();
	if path.is_empty() {
		return None;
	}
	let label = entry.label.trim().to_owned();
	let detail = entry.status.trim().to_owned();
	match mode {
		Mode::File => {
			if entry.kind == "dir" || !Path::new(&path).is_absolute() {
				return None;
			}
			let label = if label.is_empty() {
				Path::new(&path)
					.file_name()
					.map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned())
			} else {
				label
			};
			Some(Entry { path, label, detail })
		},
		Mode::Command => {
			if !path.starts_with('/') || path.chars().any(char::is_whitespace) {
				return None;
			}
			let label = if label.is_empty() {
				path.clone()
			} else {
				label
			};
			Some(Entry { path, label, detail })
		},
	}
}

fn clean_message(message: &str) -> String {
	let cleaned = message
		.trim()
		.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
	if cleaned.is_empty() {
		"The completion search failed.".to_owned()
	} else {
		cleaned.to_owned()
	}
}

fn token_at(text: &str, caret: usize) -> Option<Token> {
	let caret = caret.min(text.len());
	if !text.is_char_boundary(caret) {
		return None;
	}
	command_token(text, caret).or_else(|| file_token(text, caret))
}

fn command_token(text: &str, caret: usize) -> Option<Token> {
	let start = text
		.char_indices()
		.find(|(_, c)| !c.is_whitespace())
		.map(|(index, _)| index)?;
	if text[start..].chars().next()? != '/' {
		return None;
	}
	let after = start + 1;
	let end = text[after..]
		.char_indices()
		.find(|(_, c)| c.is_whitespace())
		.map_or(text.len(), |(offset, _)| after + offset);
	if caret < after || caret > end {
		return None;
	}
	Some(Token { mode: Mode::Command, start, end, query: text[after..caret].to_owned() })
}

fn file_token(text: &str, caret: usize) -> Option<Token> {
	let mut index = caret;
	while index > 0 {
		let (before, c) = text[..index].char_indices().next_back()?;
		index = before;
		if c == '\n' {
			return None;
		}
		if c != '@' {
			continue;
		}
		if !file_boundary(text, index) {
			return None;
		}
		let after = index + 1;
		if caret > after && text[after..].starts_with('"') {
			let body = after + 1;
			if body > caret || text[body..caret].contains('\n') {
				return None;
			}
			let close = text[body..].find('"').map(|offset| body + offset);
			if close.is_some_and(|close| caret > close) {
				return None;
			}
			let end = close.map_or(text.len(), |close| close + 1);
			return Some(Token {
				mode: Mode::File,
				start: index,
				end,
				query: text[body..caret.min(close.unwrap_or(caret))].to_owned(),
			});
		}
		let end = text[after..]
			.char_indices()
			.find(|(_, c)| c.is_whitespace() || matches!(c, ')' | ']' | '}' | ',' | ';' | ':'))
			.map_or(text.len(), |(offset, _)| after + offset);
		if caret > end {
			return None;
		}
		return Some(Token {
			mode: Mode::File,
			start: index,
			end,
			query: text[after..caret].to_owned(),
		});
	}
	None
}

fn file_boundary(text: &str, index: usize) -> bool {
	match text[..index].chars().next_back() {
		None => true,
		Some('\\') => false,
		Some(c) => c.is_whitespace() || matches!(c, '(' | '[' | '{' | '<' | '"' | '\''),
	}
}

#[cfg(test)]
mod tests {
	use std::fs;

	use rune::{Env, Runtime};

	use super::*;

	fn state_with(text: &str, caret: usize) -> State {
		let mut state = State::default();
		state.workspace.model_id = "model".to_owned();
		state.composer.replace_text(text);
		state.composer.set_caret(caret);
		state
	}

	fn reply(id: u64, mode: &str, path: &str) -> DesktopPane {
		DesktopPane {
			request_id: id.to_string(),
			kind: "composer-complete".to_owned(),
			entries: vec![DesktopPaneEntry {
				path:   path.to_owned(),
				label:  path.rsplit('/').next().unwrap_or(path).to_owned(),
				kind:   mode.to_owned(),
				status: "detail".to_owned(),
			}],
			..DesktopPane::default()
		}
	}

	#[test]
	fn file_tokens_start_only_at_boundaries_and_never_on_emails() {
		assert_eq!(token_at("mail me@example.com", 18), None);
		assert_eq!(token_at("word@word", 9), None);
		assert_eq!(token_at("\\@escaped", 9), None);
		assert_eq!(
			token_at("look at @src/ma", 15),
			Some(Token { mode: Mode::File, start: 8, end: 15, query: "src/ma".to_owned() })
		);
		assert_eq!(
			token_at("(@foo)", 5),
			Some(Token { mode: Mode::File, start: 1, end: 5, query: "foo".to_owned() })
		);
		assert_eq!(
			token_at("@\"my file", 9),
			Some(Token { mode: Mode::File, start: 0, end: 9, query: "my file".to_owned() })
		);
		assert_eq!(token_at("@\"my file\"", 10), None);
	}

	#[test]
	fn slash_tokens_exist_only_at_the_prompt_start_and_end_at_arguments() {
		assert_eq!(
			token_at("/com", 4),
			Some(Token { mode: Mode::Command, start: 0, end: 4, query: "com".to_owned() })
		);
		assert_eq!(token_at("hello /com", 10), None);
		assert_eq!(
			token_at("/com arg", 4),
			Some(Token { mode: Mode::Command, start: 0, end: 4, query: "com".to_owned() })
		);
		assert_eq!(token_at("/com arg", 8), None);
	}

	#[test]
	fn a_stale_answer_and_cleared_request_are_ignored() {
		let mut state = state_with("@sr", 3);
		sync(&mut state);
		let first = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(&mut state.composer_completion, reply(first + 1, "file", "/tmp/stale.txt"));
		let request = state.composer_completion.request.as_ref().expect("request");
		assert!(request.entries.is_empty(), "a stale id must not paint");
		assert!(matches!(request.state, LoadState::Loading));

		apply(&mut state.composer_completion, reply(first, "file", "/tmp/fresh.txt"));
		assert_eq!(
			state
				.composer_completion
				.request
				.as_ref()
				.expect("request")
				.entries
				.len(),
			1
		);

		state.composer_completion.clear();
		sync(&mut state);
		let second = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		assert!(second > first, "clearing must not recycle request ids");
		apply(&mut state.composer_completion, reply(first, "file", "/tmp/old.txt"));
		assert!(
			state
				.composer_completion
				.request
				.as_ref()
				.expect("request")
				.entries
				.is_empty(),
			"an answer older than the cleared request must not paint"
		);
	}

	#[test]
	fn choosing_a_file_removes_only_the_token_and_attaches_the_path() {
		let dir = tempfile::tempdir().unwrap();
		let file = dir.path().join("notes.txt");
		fs::write(&file, "notes").unwrap();
		let text = "before @note after";
		let at = text.find("@note").unwrap();
		let mut state = state_with(text, at + "@note".len());
		sync(&mut state);
		let id = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(&mut state.composer_completion, reply(id, "file", file.to_str().unwrap()));
		choose(&mut state, 0, &mut Tx::default());
		assert_eq!(state.composer.text, "before  after");
		assert_eq!(state.composer.focus, at);
		assert!(state.attachments.contains(&file));
		assert!(!state.composer_completion.is_open());
	}

	#[test]
	fn a_failed_attachment_keeps_the_token_and_reports_the_error() {
		let missing = "/definitely/missing/notes.txt";
		let text = "use @note";
		let mut state = state_with(text, text.len());
		sync(&mut state);
		let id = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(&mut state.composer_completion, reply(id, "file", missing));
		choose(&mut state, 0, &mut Tx::default());
		assert_eq!(state.composer.text, text);
		assert!(state.attachments.is_empty());
		let request = state
			.composer_completion
			.request
			.as_ref()
			.expect("the menu stays open");
		assert!(matches!(request.state, LoadState::Error(_)));
	}

	#[test]
	fn choosing_a_command_replaces_the_token_with_an_executable_literal() {
		let text = "/mod";
		let mut state = state_with(text, text.len());
		sync(&mut state);
		let id = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(&mut state.composer_completion, reply(id, "command", "/model"));
		choose(&mut state, 0, &mut Tx::default());
		assert_eq!(state.composer.text, "/model ");
		assert_eq!(state.composer.focus, "/model ".len());
		assert!(!state.composer_completion.is_open());
	}

	#[test]
	fn choosing_a_command_keeps_already_typed_arguments() {
		let text = "/mod keep this";
		let mut state = state_with(text, "/mod".len());
		sync(&mut state);
		let id = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(&mut state.composer_completion, reply(id, "command", "/model"));
		choose(&mut state, 0, &mut Tx::default());
		assert_eq!(state.composer.text, "/model keep this");
	}

	#[test]
	fn enter_submits_an_exact_command_but_accepts_a_near_match() {
		let exact = "/plan";
		let mut state = state_with(exact, exact.len());
		sync(&mut state);
		let id = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(&mut state.composer_completion, reply(id, "command", exact));
		let mut tx = Tx::default();
		assert!(
			!key(&mut state, &KeyEvent { key: Key::Enter, mods: Mods::default() }, &mut tx),
			"an exact command falls through to the normal submit"
		);
		assert_eq!(state.composer.text, exact);
		assert!(state.composer_completion.is_open());

		let typo = "/plna";
		let mut state = state_with(typo, typo.len());
		sync(&mut state);
		let id = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(&mut state.composer_completion, reply(id, "command", exact));
		assert!(
			key(&mut state, &KeyEvent { key: Key::Enter, mods: Mods::default() }, &mut tx),
			"a near match still accepts the selected suggestion"
		);
		assert_eq!(state.composer.text, "/plan ");
	}

	#[test]
	fn exact_command_matching_keeps_the_canonical_case() {
		let mut state = state_with("/PLAN", "/PLAN".len());
		sync(&mut state);
		let id = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(&mut state.composer_completion, reply(id, "command", "/plan"));
		assert!(
			key(&mut state, &KeyEvent { key: Key::Enter, mods: Mods::default() }, &mut Tx::default()),
			"a differently cased command is a suggestion, not an exact send"
		);
		assert_eq!(state.composer.text, "/plan ");
	}

	#[test]
	fn command_answers_carry_more_entries_than_file_answers() {
		fn pane(id: u64, mode: &str, count: usize, path: impl Fn(usize) -> String) -> DesktopPane {
			DesktopPane {
				request_id: id.to_string(),
				kind: "composer-complete".to_owned(),
				entries: (0..count)
					.into_iter()
					.map(|index| DesktopPaneEntry {
						path:   path(index),
						label:  String::new(),
						kind:   mode.to_owned(),
						status: String::new(),
					})
					.collect(),
				..DesktopPane::default()
			}
		}

		let mut state = state_with("/", 1);
		sync(&mut state);
		let id = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(
			&mut state.composer_completion,
			pane(id, "command", 90, |index| format!("/command-{index}")),
		);
		assert_eq!(
			state
				.composer_completion
				.request
				.as_ref()
				.expect("request")
				.entries
				.len(),
			COMMAND_ENTRIES
		);

		let mut state = state_with("@", 1);
		sync(&mut state);
		let id = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(
			&mut state.composer_completion,
			pane(id, "file", 90, |index| format!("/tmp/file-{index}.txt")),
		);
		assert_eq!(
			state
				.composer_completion
				.request
				.as_ref()
				.expect("request")
				.entries
				.len(),
			FILE_ENTRIES
		);
	}

	#[test]
	fn command_rows_keep_a_stable_identity_column() {
		use rune::{Env, Runtime};

		let text = "/";
		let mut state = state_with(text, text.len());
		sync(&mut state);
		let id = state
			.composer_completion
			.request
			.as_ref()
			.expect("request")
			.id;
		apply(&mut state.composer_completion, DesktopPane {
			request_id: id.to_string(),
			kind: "composer-complete".to_owned(),
			entries: vec![
				DesktopPaneEntry {
					path:   "/plan".to_owned(),
					label:  "/plan".to_owned(),
					kind:   "command".to_owned(),
					status: "Persistent file-based planning for a long-running task".to_owned(),
				},
				DesktopPaneEntry {
					path:   "/rea:compare-application-artifacts".to_owned(),
					label:  "/rea:compare-application-artifacts".to_owned(),
					kind:   "command".to_owned(),
					status: "Compare two shipped application artifacts".to_owned(),
				},
			],
			..DesktopPane::default()
		});
		let mut rt = Runtime::new(state, super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let first = rt.presented(&item_label_key(0)).expect("first label").0;
		let second = rt.presented(&item_label_key(1)).expect("second label").0;
		assert_eq!(first[0], second[0], "identity columns start together");
		assert_eq!(first[2], second[2], "identity columns share one width");
		assert!(first[2] >= 64.0, "short commands keep a readable identity");
		let detail0 = rt
			.presented(&item_detail_key(0))
			.expect("first description")
			.0;
		let detail1 = rt
			.presented(&item_detail_key(1))
			.expect("second description")
			.0;
		assert!((detail0[0] - detail1[0]).abs() < 0.5, "descriptions share a column");
		assert!(detail0[0] > first[0] + first[2]);
	}

	#[test]
	fn pending_or_switching_state_closes_completion() {
		let text = "@note";
		let mut state = state_with(text, text.len());
		sync(&mut state);
		assert!(state.composer_completion.is_open());
		state.composer_pending = true;
		sync(&mut state);
		assert!(!state.composer_completion.is_open());
		state.composer_pending = false;
		sync(&mut state);
		assert!(state.composer_completion.is_open());
		state.switching = true;
		sync(&mut state);
		assert!(!state.composer_completion.is_open());
	}

	#[test]
	fn typing_opens_completion_and_a_caret_move_away_closes_it() {
		let mut state = State::default();
		state.workspace.model_id = "model".to_owned();
		let mut rt = Runtime::new(state, super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let (x, y) = rt.find("composer").expect("prompt field");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.composer.focused, "the prompt field takes focus");
		rt.key(KeyEvent { key: Key::Text("@".to_owned()), mods: Mods::default() });
		rt.frame(0.0);
		assert_eq!(rt.state.composer.text, "@");
		assert!(rt.state.composer_completion.is_open());
		assert_eq!(
			rt.state
				.composer_completion
				.request
				.as_ref()
				.expect("request")
				.query,
			""
		);
		rt.key(KeyEvent { key: Key::Text("s".to_owned()), mods: Mods::default() });
		rt.frame(0.0);
		assert_eq!(
			rt.state
				.composer_completion
				.request
				.as_ref()
				.expect("request")
				.query,
			"s"
		);
		rt.key(KeyEvent { key: Key::Left, mods: Mods::default() });
		rt.frame(0.0);
		assert!(
			!rt.state.composer_completion.is_open(),
			"a caret move out of the query must drop the pending answer"
		);
	}
}
