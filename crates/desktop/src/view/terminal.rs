//! The integrated project terminal.
//!
//! The pane only draws rendered rows. Saved chats attach to daemon-owned
//! shells; hiding the pane does not stop a shell.

use std::sync::atomic::{AtomicU64, Ordering};

use rune::{
	Current, El, Key, KeyEvent, ScrollSpec, Span, TextEdit, TextStyle, Tx, col, el, icon, rich, row,
	spacer, text, text_input,
};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons;

use super::{
	State,
	style::{UI, UI_MED},
};
use crate::{DesktopAnswer, DesktopTerminal, DesktopTerminalTab};

/// The keyboard focus target: the screen scroll region, not the header.
pub(super) const SCREEN_KEY: &str = "terminal-screen";
const TOGGLE_KEY: &str = "terminal-toggle";
const CLOSE_KEY: &str = "terminal-close";
const RESTART_KEY: &str = "terminal-restart";
const RENAME_KEY: &str = "terminal-rename";

const HEADER_H: f32 = 32.0;
const BODY_PAD_X: f32 = 12.0;
const BODY_PAD_Y: f32 = 8.0;
const TERM_SIZE: f32 = 12.0;
const TERM_LINE_H: f32 = 16.0;
/// IBM Plex Mono's advance at `TERM_SIZE` (0.6 em).
const TERM_CHAR_W: f32 = 7.2;
const MIN_COLS: u32 = 20;
const MAX_COLS: u32 = 400;
const MIN_ROWS: u32 = 4;
const MAX_ROWS: u32 = 300;
/// Rows the native pane keeps from one publication (the worker also bounds its
/// own scrollback). Older rows are dropped from the top.
const MAX_LINES: usize = 2_000;
const MAX_LINE_CHARS: usize = 2_048;
const MAX_STATUS_CHARS: usize = 200;
const MAX_INPUT_CHARS: usize = 1 << 20;

const TERM: TextStyle = TextStyle::new(TERM_SIZE, 440.0).mono().lh(TERM_LINE_H);

/// Terminal instances get process-unique ids, so a native state reset can
/// never make a stale worker publication match the next shell.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> String {
	format!("terminal-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed))
}

/// The terminal pane's state. The worker's last publication is mirrored here,
/// plus the cwd it belongs to and the grid size last measured by layout.
pub(crate) struct TerminalPane {
	visible:      bool,
	id:           String,
	selected:     Option<String>,
	shells:       Vec<DesktopTerminalTab>,
	rename:       Option<TextEdit>,
	state:        String,
	lines:        Vec<String>,
	content:      String,
	status:       String,
	cursor_row:   Option<u32>,
	cursor_col:   Option<u32>,
	cwd:          String,
	cols:         u32,
	rows:         u32,
	/// The worker published something for the current id, so its open was not
	/// dropped while the host was switching sessions.
	acknowledged: bool,
}

impl TerminalPane {
	/// Forget the shell, keeping nothing that could show under another cwd.
	fn reset_session(&mut self, cwd: &str) {
		self.visible = false;
		self.id.clear();
		self.selected = None;
		self.shells.clear();
		self.rename = None;
		self.state = "closed".to_owned();
		self.lines.clear();
		self.content.clear();
		self.status.clear();
		self.cursor_row = None;
		self.cursor_col = None;
		self.cwd = cwd.to_owned();
		self.acknowledged = false;
	}

	/// Begin a shell and return the id the worker must echo.
	fn begin(&mut self, cwd: &str) -> String {
		self.visible = true;
		self.id = next_id();
		self.rename = None;
		self.state = "starting".to_owned();
		self.lines.clear();
		self.content.clear();
		self.status = "Starting shell…".to_owned();
		self.cursor_row = None;
		self.cursor_col = None;
		self.cwd = cwd.to_owned();
		self.acknowledged = false;
		self.id.clone()
	}

	fn running(&self) -> bool {
		!self.id.is_empty() && matches!(self.state.as_str(), "starting" | "running")
	}

	fn ended(&self) -> bool {
		!self.id.is_empty() && matches!(self.state.as_str(), "exited" | "error")
	}
}

impl Default for TerminalPane {
	fn default() -> Self {
		TerminalPane {
			visible:      false,
			id:           String::new(),
			selected:     None,
			shells:       Vec::new(),
			rename:       None,
			state:        "closed".to_owned(),
			lines:        Vec::new(),
			content:      String::new(),
			status:       String::new(),
			cursor_row:   None,
			cursor_col:   None,
			cwd:          String::new(),
			cols:         80,
			rows:         24,
			acknowledged: false,
		}
	}
}

/// A compact terminal trigger for the session header.
pub(super) fn button(s: &State, kit: &Kit) -> El {
	let help = if s.terminal.visible {
		"Hide terminal  Ctrl+J"
	} else if s.terminal.running() {
		"Show terminal (running)  Ctrl+J"
	} else {
		"Open terminal  Ctrl+J"
	};
	IconButton::new(&icons::TERMINAL)
		.variant(IconButtonVariant::GhostMuted)
		.label("Terminal")
		.help(help)
		.pressed(s.terminal.visible)
		.on_press_tx(toggle)
		.build(kit)
		.key(TOGGLE_KEY)
		.size(28.0, 28.0)
}

/// The pane, when it is showing. `height` is the dock height the caller gave
/// the pane, including its header.
pub(super) fn view(s: &State, kit: &Kit, height: f32) -> Option<El> {
	let pane = &s.terminal;
	if !pane.visible || height < HEADER_H + 24.0 {
		return None;
	}
	// The workspace command resets the pane, but a publication can race that
	// reset; never draw rows from another project under this one.
	if !pane.cwd.is_empty() && pane.cwd != s.workspace.project_path {
		return None;
	}
	let body = terminal_body(kit, pane);
	Some(
		col()
			.key("terminal-pane")
			.role("region")
			.w_full()
			.h(height)
			.min_h(0.0)
			.radius(kit.radius.lg)
			.fill(super::style::composer_fill(kit))
			.border(0.5, kit.c.border_muted)
			.clip_soft(0.0)
			.child(header(kit, pane))
			.child(body),
	)
}

fn header(kit: &Kit, pane: &TerminalPane) -> El {
	let label = match pane.state.as_str() {
		"starting" => "Starting…",
		"running" if !pane.status.is_empty() => pane.status.as_str(),
		"running" => "Running",
		"exited" if !pane.status.is_empty() => pane.status.as_str(),
		"exited" => "Exited",
		"error" if !pane.status.is_empty() => pane.status.as_str(),
		"error" => "Failed",
		_ => "Closed",
	};
	let dot = el()
		.size(6.0, 6.0)
		.radius(3.0)
		.fill(match pane.state.as_str() {
			"running" => kit.c.success.fg,
			"starting" => kit.c.info.fg,
			"error" => kit.c.danger.fg,
			_ => kit.c.text_faint,
		})
		.shrink();
	let mut bar = row()
		.key("terminal-header")
		.w_full()
		.h(HEADER_H)
		.px(10.0)
		.gap(8.0)
		.center_y()
		.child(
			icon(&icons::TERMINAL, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		);
	if let Some(edit) = &pane.rename {
		bar = bar.child(
			text_input(edit, UI)
				.key(RENAME_KEY)
				.label_static("Terminal name")
				.single_line()
				.min_w(80.0)
				.max_w(180.0)
				.grow(1.0)
				.px(6.0)
				.color(kit.c.text_base)
				.caret(kit.c.text_base, kit.selection())
				.focus_ring(1.0, -1.0, kit.c.border_focus)
				.on_edit(|s: &mut State| s.terminal.rename.as_mut().unwrap())
				.on_key_preview(rename_key),
		);
	} else if pane.shells.is_empty() {
		bar = bar.child(text("Terminal").font(UI_MED).color(kit.c.text_base));
	} else {
		bar = bar.child(row().grow(1.0).min_w(0.0).center_y().gap(3.0).children(
			pane.shells.iter().map(|tab| {
				let id = tab.id.clone();
				let active = pane.selected.as_deref() == Some(tab.id.as_str());
				let label = clean_text(&tab.label, 48);
				let button = super::navigation::button(kit, format!("terminal-tab-{id}"))
					.h(24.0)
					.px(6.0)
					.min_w(0.0)
					.max_w(124.0)
					.grow(1.0)
					.label(label.clone())
					.help(label.clone())
					.child(
						text(label)
							.font(UI)
							.color(if active {
								kit.c.text_base
							} else {
								kit.c.text_muted
							})
							.truncate(),
					)
					.on_press_tx(move |s: &mut State, tx| {
						if s.terminal.selected.as_deref() != Some(id.as_str()) {
							open_terminal(s, "terminal-select", Some(id.clone()));
						}
						tx.focus_when_shown(SCREEN_KEY, tx.by_keys());
					});
				if active {
					button.fill(kit.c.hover).current(Current::Page)
				} else {
					button
				}
			}),
		));
	}
	bar = bar.child(spacer()).child(dot).child(
		text(label)
			.key("terminal-status")
			.role("status")
			.font(UI)
			.color(kit.c.text_muted)
			.max_w(if pane.shells.is_empty() { 220.0 } else { 112.0 })
			.min_w(0.0)
			.shrink()
			.truncate()
			.help(label.to_owned()),
	);
	if pane.selected.is_some() {
		bar = bar.child(
			IconButton::new(&icons::PENCIL_LINE)
				.variant(IconButtonVariant::GhostMuted)
				.control_size(ControlSize::Small)
				.label("Rename terminal")
				.on_press_tx(begin_rename)
				.build(kit),
		);
	}
	if !pane.shells.is_empty() || pane.ended() || pane.id.is_empty() {
		bar = bar.child(
			IconButton::new(&icons::PLUS)
				.variant(IconButtonVariant::GhostMuted)
				.control_size(ControlSize::Small)
				.label("New terminal")
				.help("Start a new terminal in this chat")
				.on_press_tx(restart)
				.build(kit)
				.key(RESTART_KEY),
		);
	}
	bar.child(
		IconButton::new(&icons::CLOSE)
			.variant(IconButtonVariant::GhostMuted)
			.control_size(ControlSize::Small)
			.label("Close terminal")
			.help("End this shell and discard its scrollback")
			.on_press_tx(close)
			.build(kit)
			.key(CLOSE_KEY),
	)
}

fn begin_rename(s: &mut State, tx: &mut Tx) {
	let Some(tab) = s
		.terminal
		.shells
		.iter()
		.find(|tab| Some(&tab.id) == s.terminal.selected.as_ref())
	else {
		return;
	};
	s.terminal.rename = Some(TextEdit::new(&tab.label));
	tx.focus_when_shown(RENAME_KEY, tx.by_keys());
}

fn rename_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	match event.key {
		Key::Enter => {
			if let Some(edit) = s.terminal.rename.take() {
				let label = edit.text.trim();
				if !label.is_empty() {
					s.emit("terminal-rename", s.terminal.id.clone(), vec![DesktopAnswer {
						id:    "label".into(),
						value: label.into(),
					}]);
				}
			}
		},
		Key::Escape => {
			s.terminal.rename = None;
		},
		_ => return false,
	}
	tx.focus_when_shown(SCREEN_KEY, tx.by_keys());
	true
}

fn terminal_body(kit: &Kit, pane: &TerminalPane) -> El {
	let mut content = col()
		.key("terminal-content")
		.w_full()
		.min_w(0.0)
		.px(BODY_PAD_X)
		.py(BODY_PAD_Y);
	if let Some((message, ink)) = placeholder(pane, kit) {
		content = content.child(text(message).font(UI).color(ink).wrap_anywhere().min_w(0.0));
	} else if !pane.content.is_empty() {
		content = content.child(rendered(pane, kit));
	}
	col()
		.key(SCREEN_KEY)
		.role("group")
		.label("Terminal screen")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.focusable(true)
		.focus_ring(1.0, -1.0, kit.c.border_focus)
		.scroll(ScrollSpec::stick_bottom())
		.scroll_edge_fade(12.0)
		.on_key(handle_key)
		.on_layout_tx(fit)
		.child(content)
}

fn placeholder(pane: &TerminalPane, kit: &Kit) -> Option<(String, rune::Color)> {
	if !pane.lines.is_empty() {
		return None;
	}
	match pane.state.as_str() {
		"starting" => Some(("Starting shell…".to_owned(), kit.c.text_muted)),
		"error" => Some((
			if pane.status.is_empty() {
				"Shell could not start.".to_owned()
			} else {
				pane.status.clone()
			},
			kit.c.danger.fg,
		)),
		"exited" => Some((
			if pane.status.is_empty() {
				"Shell exited. Start a new one with +.".to_owned()
			} else {
				format!("{}\nStart a new shell with +.", pane.status)
			},
			kit.c.text_muted,
		)),
		_ => None,
	}
}

fn rendered(pane: &TerminalPane, kit: &Kit) -> El {
	let mut spans = Vec::new();
	if let (Some(row), Some(column)) = (pane.cursor_row, pane.cursor_col)
		&& let Some((start, end)) = cursor_span(&pane.lines, row, column)
	{
		spans.push(Span::new(start, end).bg(kit.alpha(kit.c.text_base, 0.24), 0.0));
	}
	let body = if spans.is_empty() {
		text(pane.content.clone())
	} else {
		rich(pane.content.clone(), spans)
	};
	body
		.font(TERM)
		.color(kit.c.text_base)
		.nowrap()
		.selectable(true)
		.w_full()
		.min_w(0.0)
}

/// The byte range of the cell at `row`/`column`, when it exists and is not
/// past the end of that line.
fn cursor_span(lines: &[String], row: u32, column: u32) -> Option<(usize, usize)> {
	let line = lines.get(row as usize)?;
	let mut start = 0;
	for previous in &lines[..row as usize] {
		start += previous.len() + 1;
	}
	let offset = line
		.char_indices()
		.nth(column as usize)
		.map_or(line.len(), |(index, _)| index);
	let width = line[offset..].chars().next().map_or(0, char::len_utf8);
	if width == 0 {
		return None;
	}
	Some((start + offset, start + offset + width))
}

/// Controller publication for the pane. Only the shell this pane opened may
/// change it, so a late chunk from a replaced project cannot overwrite the new
/// screen.
pub(crate) fn apply(pane: &mut TerminalPane, terminal: DesktopTerminal) {
	if terminal.id.is_empty() || pane.id.is_empty() || terminal.id != pane.id {
		return;
	}
	pane.acknowledged = true;
	let state = clean_text(&terminal.state, 32).trim().to_ascii_lowercase();
	if state == "closed" {
		let cwd = pane.cwd.clone();
		pane.reset_session(&cwd);
		return;
	}
	if !state.is_empty() {
		pane.state = state;
	}
	pane.selected = terminal.selected;
	pane.shells = terminal.shells.unwrap_or_default();
	pane.status = clean_text(&terminal.status, MAX_STATUS_CHARS)
		.trim()
		.to_owned();
	let start = terminal.lines.len().saturating_sub(MAX_LINES);
	pane.lines = terminal
		.lines
		.iter()
		.skip(start)
		.map(|line| clean_text(line, MAX_LINE_CHARS))
		.collect();
	pane.content = pane.lines.join("\n");
	pane.cursor_row = terminal
		.cursor_row
		.filter(|row| (*row as usize) < pane.lines.len());
	let has_cursor_row = pane.cursor_row.is_some();
	pane.cursor_col = terminal.cursor_col.filter(|_| has_cursor_row);
	if !has_cursor_row {
		pane.cursor_col = None;
	}
}

/// Ctrl+J anywhere the app handles keys.
pub(super) fn is_toggle(event: &KeyEvent) -> bool {
	if event.mods.alt {
		return false;
	}
	match &event.key {
		Key::Command('j') => !(cfg!(target_os = "macos") && event.mods.cmd && !event.mods.ctrl),
		Key::Text(text) => text.eq_ignore_ascii_case("j") && event.mods.ctrl,
		_ => false,
	}
}

/// Show or hide the pane without closing any shell.
pub(super) fn toggle(s: &mut State, tx: &mut Tx) {
	if s.closing
		|| s.switching
		|| s.settings.is_some()
		|| s.dialog.is_some()
		|| s.picker.is_some()
		|| s.palette.is_some()
		|| s.navigation.overlay.is_some()
	{
		return;
	}
	if s.terminal.visible {
		s.terminal.visible = false;
		s.terminal.rename = None;
		s.emit("terminal-hide", s.terminal.id.clone(), Vec::new());
		if tx.focus_within(SCREEN_KEY) {
			tx.focus("composer", tx.by_keys());
		}
		return;
	}
	let cwd = s.workspace.project_path.clone();
	if cwd.is_empty() {
		return;
	}
	if s.terminal.cwd != cwd {
		s.terminal.reset_session(&cwd);
	}
	let selected = s.terminal.selected.clone();
	if !s.terminal.acknowledged || s.terminal.id.is_empty() {
		open_terminal(s, "terminal-open", selected);
	} else {
		s.terminal.visible = true;
		s.emit("terminal-open", s.terminal.id.clone(), terminal_answers(&s.terminal, selected));
	}
	tx.focus_when_shown(SCREEN_KEY, tx.by_keys());
}

/// Forget this pane's view, not the shell in the previous chat.
pub(super) fn project_changed(s: &mut State) {
	s.terminal = TerminalPane::default();
}

fn terminal_answers(pane: &TerminalPane, shell: Option<String>) -> Vec<DesktopAnswer> {
	let mut answers =
		vec![DesktopAnswer { id: "cols".into(), value: pane.cols.to_string() }, DesktopAnswer {
			id:    "rows".into(),
			value: pane.rows.to_string(),
		}];
	if let Some(value) = shell {
		answers.push(DesktopAnswer { id: "shell".into(), value });
	}
	answers
}

fn open_terminal(s: &mut State, kind: &str, shell: Option<String>) {
	let cwd = s.workspace.project_path.clone();
	let id = s.terminal.begin(&cwd);
	s.emit(kind, id, terminal_answers(&s.terminal, shell));
}

fn restart(s: &mut State, tx: &mut Tx) {
	if s.closing || s.switching {
		return;
	}
	open_terminal(s, "terminal-new", None);
	tx.focus_when_shown(SCREEN_KEY, tx.by_keys());
}

fn close(s: &mut State, tx: &mut Tx) {
	if !s.terminal.id.is_empty() {
		s.emit("terminal-close", s.terminal.id.clone(), Vec::new());
		s.terminal.rename = None;
		tx.focus_when_shown(SCREEN_KEY, tx.by_keys());
	}
}

/// Root paste while the terminal screen has focus. Text is forwarded as typed;
/// pasted newlines become carriage returns, as a terminal sends Return.
pub(super) fn paste(s: &mut State, text: &str, tx: &Tx) {
	if !s.terminal.visible || s.terminal.id.is_empty() || !tx.focus_within(SCREEN_KEY) {
		return;
	}
	paste_text(s, text);
}

fn paste_text(s: &State, text: &str) {
	let mut bytes = String::with_capacity(text.len().min(MAX_INPUT_CHARS));
	let mut last_was_cr = false;
	for ch in text.chars() {
		if bytes.len() >= MAX_INPUT_CHARS {
			break;
		}
		match ch {
			'\r' => {
				bytes.push('\r');
				last_was_cr = true;
			},
			'\n' => {
				if !last_was_cr {
					bytes.push('\r');
				}
				last_was_cr = false;
			},
			'\0' => {},
			_ => {
				bytes.push(ch);
				last_was_cr = false;
			},
		}
	}
	send_input(s, &bytes);
}

fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	if is_toggle(event) {
		if !tx.key_repeat() {
			toggle(s, tx);
		}
		return true;
	}
	if event.mods.shift && !event.mods.ctrl && !event.mods.cmd && !event.mods.alt {
		match &event.key {
			Key::PageUp => {
				tx.scroll_page(SCREEN_KEY, -1);
				return true;
			},
			Key::PageDown => {
				tx.scroll_page(SCREEN_KEY, 1);
				return true;
			},
			_ => {},
		}
	}
	// On macOS the primary modifier belongs to the app (copy, paste, close),
	// not to the shell; let those chords fall through.
	if cfg!(target_os = "macos") && event.mods.cmd {
		return false;
	}
	if let Some(bytes) = key_bytes(event) {
		send_input(s, &bytes);
	}
	true
}

fn send_input(s: &State, bytes: &str) {
	if s.terminal.id.is_empty() || !s.terminal.visible {
		return;
	}
	s.emit("terminal-input", s.terminal.id.clone(), vec![DesktopAnswer {
		id:    "input".to_owned(),
		value: bytes.to_owned(),
	}]);
}

/// Measure the screen and tell the worker its grid. The scroll region's rect
/// is the exact area the text has, so the PTY wraps where the pane clips.
fn fit(s: &mut State, [_, _, width, height]: [f32; 4], _tx: &mut Tx) {
	let available_w = (width - 2.0 * BODY_PAD_X).max(0.0);
	let available_h = (height - 2.0 * BODY_PAD_Y).max(0.0);
	let cols = ((available_w / TERM_CHAR_W).floor() as u32).clamp(MIN_COLS, MAX_COLS);
	let rows = ((available_h / TERM_LINE_H).floor() as u32).clamp(MIN_ROWS, MAX_ROWS);
	if cols == s.terminal.cols && rows == s.terminal.rows {
		return;
	}
	s.terminal.cols = cols;
	s.terminal.rows = rows;
	if s.terminal.id.is_empty() {
		return;
	}
	s.emit("terminal-resize", s.terminal.id.clone(), vec![
		DesktopAnswer { id: "cols".to_owned(), value: cols.to_string() },
		DesktopAnswer { id: "rows".to_owned(), value: rows.to_string() },
	]);
}

/// The bytes a terminal sends for `event`: text as typed, cursor keys, control
/// letters, Alt as a meta prefix, and the common named keys. Releases, command
/// chords and unknown keys send nothing.
fn key_bytes(event: &KeyEvent) -> Option<String> {
	let alt = event.mods.alt;
	let named = |bytes: &str| Some(meta(bytes.to_owned(), alt));
	match &event.key {
		Key::Text(text) => {
			if text.is_empty() {
				return None;
			}
			if event.mods.ctrl {
				// Ctrl+Alt is AltGr on Windows and Linux: it types the character.
				if event.mods.alt && !cfg!(target_os = "macos") {
					return Some(text.clone());
				}
				return text
					.chars()
					.next()
					.and_then(control_char)
					.map(|c| meta(c.to_string(), alt));
			}
			if alt {
				return Some(format!("\x1b{text}"));
			}
			Some(text.clone())
		},
		Key::Command(c) => {
			if cfg!(target_os = "macos") && event.mods.cmd {
				return None;
			}
			control_char(*c).map(|c| c.to_string())
		},
		Key::Enter => Some(meta("\r".to_owned(), alt)),
		Key::Backspace => Some(meta("\x7f".to_owned(), alt)),
		Key::Delete => named("\x1b[3~"),
		Key::Insert => named("\x1b[2~"),
		Key::Tab if event.mods.shift => named("\x1b[Z"),
		Key::Tab => Some(meta("\t".to_owned(), alt)),
		Key::Escape => Some("\x1b".to_owned()),
		Key::Up => named("\x1b[A"),
		Key::Down => named("\x1b[B"),
		Key::Right => named("\x1b[C"),
		Key::Left => named("\x1b[D"),
		Key::Home => named("\x1b[H"),
		Key::End => named("\x1b[F"),
		Key::PageUp => named("\x1b[5~"),
		Key::PageDown => named("\x1b[6~"),
		Key::Function(number) => function_key(*number).map(|bytes| meta(bytes.to_owned(), alt)),
		_ => None,
	}
}

fn meta(bytes: String, alt: bool) -> String {
	if alt { format!("\x1b{bytes}") } else { bytes }
}

fn control_char(c: char) -> Option<char> {
	let byte = match c.to_ascii_lowercase() {
		'a'..='z' => c.to_ascii_lowercase() as u8 - b'a' + 1,
		'@' => 0,
		'[' => 27,
		'\\' => 28,
		']' => 29,
		'^' => 30,
		'_' => 31,
		'?' => 127,
		_ => return None,
	};
	Some(char::from(byte))
}

fn function_key(number: u8) -> Option<&'static str> {
	Some(match number {
		1 => "\x1bOP",
		2 => "\x1bOQ",
		3 => "\x1bOR",
		4 => "\x1bOS",
		5 => "\x1b[15~",
		6 => "\x1b[17~",
		7 => "\x1b[18~",
		8 => "\x1b[19~",
		9 => "\x1b[20~",
		10 => "\x1b[21~",
		11 => "\x1b[23~",
		12 => "\x1b[24~",
		_ => return None,
	})
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Escape {
	Ground,
	Esc,
	Charset,
	Csi,
	Osc,
	OscEsc,
	ControlString,
	ControlStringEsc,
}

/// Strip escape sequences and control characters from a terminal row before it
/// reaches Rune's text layer, expand tabs, and bound the row. The worker's
/// emulator already resolves cursor movement and style; this is defense for a
/// malformed or raced publication, not a terminal parser.
fn clean_text(input: &str, max_chars: usize) -> String {
	let mut out = String::with_capacity(input.len().min(max_chars));
	let mut state = Escape::Ground;
	let mut columns = 0usize;
	let push = |out: &mut String, columns: &mut usize, ch: char| {
		if *columns >= max_chars {
			return false;
		}
		out.push(ch);
		*columns += 1;
		true
	};
	for ch in input.chars() {
		match state {
			Escape::Ground => match ch {
				'\x1b' => state = Escape::Esc,
				'\u{9b}' => state = Escape::Csi,
				'\u{9d}' => state = Escape::Osc,
				'\t' => {
					let spaces = 4 - columns % 4;
					for _ in 0..spaces {
						if !push(&mut out, &mut columns, ' ') {
							break;
						}
					}
				},
				_ if ch.is_control() => {},
				_ => {
					if !push(&mut out, &mut columns, ch) {
						break;
					}
				},
			},
			Escape::Esc => match ch {
				'[' => state = Escape::Csi,
				']' => state = Escape::Osc,
				'P' | '^' | '_' => state = Escape::ControlString,
				'(' | ')' | '*' | '+' | '-' | '.' | '/' | '#' | '%' => state = Escape::Charset,
				'\x1b' => {},
				_ => state = Escape::Ground,
			},
			Escape::Charset => state = Escape::Ground,
			Escape::Csi => {
				if ('\x40'..='\x7e').contains(&ch) {
					state = Escape::Ground;
				} else if ch == '\x1b' {
					state = Escape::Esc;
				}
			},
			Escape::Osc => match ch {
				'\x07' => state = Escape::Ground,
				'\x1b' => state = Escape::OscEsc,
				_ => {},
			},
			Escape::OscEsc => {
				state = if ch == '\\' {
					Escape::Ground
				} else if ch == '\x1b' {
					Escape::OscEsc
				} else {
					Escape::Osc
				};
			},
			Escape::ControlString => {
				if ch == '\x1b' {
					state = Escape::ControlStringEsc;
				}
			},
			Escape::ControlStringEsc => {
				state = if ch == '\\' {
					Escape::Ground
				} else if ch == '\x1b' {
					Escape::ControlStringEsc
				} else {
					Escape::ControlString
				};
			},
		}
	}
	out
}

#[cfg(test)]
mod tests {
	use rune::{Key, KeyEvent, Mods};

	use super::*;

	fn event(key: Key, mods: Mods) -> KeyEvent {
		KeyEvent { key, mods }
	}

	#[test]
	fn control_and_named_keys_send_the_bytes_a_shell_reads() {
		assert_eq!(
			key_bytes(&event(Key::Text("c".into()), Mods { ctrl: true, ..Mods::default() }))
				.as_deref(),
			Some("\u{3}")
		);
		assert_eq!(key_bytes(&event(Key::Up, Mods::default())).as_deref(), Some("\x1b[A"));
		assert_eq!(key_bytes(&event(Key::Down, Mods::default())).as_deref(), Some("\x1b[B"));
		assert_eq!(key_bytes(&event(Key::Enter, Mods::default())).as_deref(), Some("\r"));
		assert_eq!(key_bytes(&event(Key::Backspace, Mods::default())).as_deref(), Some("\x7f"));
		assert_eq!(key_bytes(&event(Key::Delete, Mods::default())).as_deref(), Some("\x1b[3~"));
		assert_eq!(key_bytes(&event(Key::PageUp, Mods::default())).as_deref(), Some("\x1b[5~"));
	}

	#[test]
	fn alt_prefixes_meta_and_ctrl_j_is_the_toggle() {
		assert_eq!(
			key_bytes(&event(Key::Text("x".into()), Mods { alt: true, ..Mods::default() })).as_deref(),
			Some("\x1bx")
		);
		assert!(is_toggle(&event(Key::Text("j".into()), Mods { ctrl: true, ..Mods::default() })));
		assert!(!is_toggle(&event(Key::Text("j".into()), Mods::default())));
	}

	#[test]
	fn a_stale_publication_cannot_replace_the_current_screen() {
		let mut pane = TerminalPane::default();
		let id = pane.begin("/work/omp");
		apply(&mut pane, DesktopTerminal {
			id: "terminal-other".to_owned(),
			state: "running".to_owned(),
			lines: vec!["wrong".to_owned()],
			..DesktopTerminal::default()
		});
		assert!(pane.lines.is_empty());
		apply(&mut pane, DesktopTerminal {
			id: id.clone(),
			state: "running".to_owned(),
			lines: vec!["right".to_owned()],
			..DesktopTerminal::default()
		});
		assert_eq!(pane.lines, vec!["right".to_owned()]);
		assert_eq!(pane.content, "right");
		assert!(pane.acknowledged);
	}

	#[test]
	fn a_project_change_forgets_the_old_view_and_its_id() {
		let mut state = State::default();
		let old = state.terminal.begin("/work/a");
		state.terminal.visible = true;
		project_changed(&mut state);
		assert!(!state.terminal.visible);
		assert!(state.terminal.id.is_empty());
		let new = state.terminal.begin("/work/b");
		assert_ne!(new, old);
	}

	#[test]
	fn raw_sequences_are_dropped_and_scrollback_is_bounded() {
		assert_eq!(clean_text("\x1b[31mred\x1b[0m \x1b]0;title\x07ok", 100), "red ok");
		assert_eq!(clean_text("a\tb", 100), "a   b");
		assert_eq!(clean_text("a\x07b", 100), "ab");
		let mut pane = TerminalPane::default();
		let id = pane.begin("/work");
		let lines: Vec<String> = (0..MAX_LINES + 32)
			.map(|index| format!("line {index}"))
			.collect();
		apply(&mut pane, DesktopTerminal {
			id,
			state: "running".to_owned(),
			lines,
			..DesktopTerminal::default()
		});
		assert_eq!(pane.lines.len(), MAX_LINES);
		assert_eq!(pane.lines.first().map(String::as_str), Some("line 32"));
	}

	#[test]
	fn a_closed_publication_hides_the_pane_and_forgets_the_shell() {
		let mut pane = TerminalPane::default();
		let id = pane.begin("/work");
		pane.visible = true;
		apply(&mut pane, DesktopTerminal {
			id,
			state: "closed".to_owned(),
			..DesktopTerminal::default()
		});
		assert!(!pane.visible);
		assert!(pane.id.is_empty());
	}
}
