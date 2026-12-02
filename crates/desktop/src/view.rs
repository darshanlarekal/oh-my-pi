//! The native workspace. The worker publishes snapshots and receives user
//! gestures; routes, overlays and editor drafts stay in the window.

mod composer;
mod dialogs;
mod home;
mod navigation;
mod picker;
mod settings;
mod style;
mod timeline;

use std::{collections::HashSet, mem};

use napi::threadsafe_function::ThreadsafeFunctionCallMode;
use rune::{AppSpec, ColorScheme, Cx, El, Key, KeyEvent, TextEdit, Tx, col, row};
use rune_kit::Kit;
use serde_json::json;

use crate::{
	Command, DesktopAction, DesktopAnswer, DesktopDialog, DesktopField, DesktopRow,
	DesktopWorkspace, Emitter,
};

const PANEL_INSET: f32 = 8.0;
const NARROW_W: f32 = 768.0;
pub(crate) const TITLEBAR_H: f32 = style::TITLEBAR_H;

/// One field's draft value. A new dialog id discards these.
struct FieldEdit {
	id:      String,
	text:    TextEdit,
	choices: Vec<String>,
	checked: bool,
}

impl FieldEdit {
	fn from_field(field: &DesktopField) -> Self {
		let choices = match field.kind.as_str() {
			"multi" => serde_json::from_str::<Vec<String>>(&field.value).unwrap_or_else(|_| {
				field
					.value
					.split(',')
					.map(str::trim)
					.filter(|s| !s.is_empty())
					.map(str::to_owned)
					.collect()
			}),
			"select" => {
				if field.value.is_empty() {
					Vec::new()
				} else {
					vec![field.value.clone()]
				}
			},
			_ => Vec::new(),
		};
		FieldEdit {
			id: field.id.clone(),
			text: TextEdit::new(field.value.clone()),
			choices,
			checked: field.value == "true",
		}
	}
}

/// Window state. The first block is the worker-facing snapshot; the rest is
/// local interaction state the worker never sees.
pub(crate) struct State {
	workspace:             DesktopWorkspace,
	pub(crate) rows:       Vec<DesktopRow>,
	pub(crate) busy:       bool,
	pub(crate) dialog:     Option<DesktopDialog>,
	pub(crate) status:     String,
	pub(crate) emitter:    Emitter,
	composer:              TextEdit,
	picker:                Option<composer::Picker>,
	picker_query:          TextEdit,
	picker_index:          usize,
	expanded_tools:        HashSet<String>,
	editors:               Vec<FieldEdit>,
	dialog_id:             String,
	dialog_error:          String,
	navigation:            navigation::Navigation,
	settings:              Option<settings::Screen>,
	settings_status:       String,
	settings_return_focus: &'static str,
	switching:             bool,
	pending_scheme:        Option<ColorScheme>,
	workspace_seen:        bool,
	pending_focus:         Option<&'static str>,
	closing:               bool,
}

impl Default for State {
	fn default() -> Self {
		State {
			workspace:             DesktopWorkspace::default(),
			rows:                  Vec::new(),
			busy:                  false,
			dialog:                None,
			status:                String::new(),
			emitter:               Emitter::default(),
			composer:              TextEdit::new(""),
			picker:                None,
			picker_query:          TextEdit::new(""),
			picker_index:          0,
			expanded_tools:        HashSet::new(),
			editors:               Vec::new(),
			dialog_id:             String::new(),
			dialog_error:          String::new(),
			navigation:            navigation::Navigation::default(),
			settings:              None,
			settings_status:       String::new(),
			settings_return_focus: "composer",
			switching:             false,
			pending_scheme:        None,
			workspace_seen:        false,
			pending_focus:         Some("composer"),
			closing:               false,
		}
	}
}

impl State {
	pub(crate) fn apply(&mut self, command: Command) {
		let focused_layout = self.composer.focused.then(|| self.is_draft());
		match command {
			Command::Workspace(mut workspace) => {
				if workspace.session_switched {
					self.composer.replace_text("");
					self.expanded_tools.clear();
				} else if self.workspace.active_session_id != workspace.active_session_id {
					self.expanded_tools.clear();
				}
				if !self.workspace_seen && workspace.start_on_home && self.dialog.is_none() {
					self.navigation.home = true;
					self.pending_focus = Some(home::SEARCH);
				}
				if self.workspace.preferences.color_scheme != workspace.preferences.color_scheme {
					self.pending_scheme = Some(color_scheme(&workspace.preferences.color_scheme));
				}
				if !workspace.opened_project.is_empty() {
					self.settings = None;
					self
						.navigation
						.project_opened(mem::take(&mut workspace.opened_project));
					if self.dialog.is_some() {
						self.navigation.reveal_session();
					} else {
						self.pending_focus = Some(home::SEARCH);
					}
				}
				self.workspace_seen = true;
				self.workspace = *workspace;
			},
			Command::Rows(rows) => {
				if rows.is_empty() {
					self.expanded_tools.clear();
				}
				self.rows = rows;
			},
			Command::Row(index, row) => {
				let index = index as usize;
				if let Some(slot) = self.rows.get_mut(index) {
					*slot = row;
				} else if index == self.rows.len() {
					// Streaming appends arrive as the next row's index.
					self.rows.push(row);
				}
			},
			Command::Busy(busy) => self.busy = busy,
			Command::Switching(switching) => self.switching = switching,
			Command::ProjectOpenError(message) => self.navigation.project_open_failed(&message),
			Command::SettingsStatus(message) => self.settings_status = message,
			Command::Dialog(dialog) => self.set_dialog(dialog),
			Command::Status(status) => self.status = status,
			Command::RequestClose => self.request_close(),
			// Handled by the update closure, which has the transaction that quits.
			Command::Close => {},
		}
		if focused_layout.is_some_and(|draft| draft != self.is_draft())
			&& !self.navigation.home
			&& self.settings.is_none()
			&& self.dialog.is_none()
			&& self.picker.is_none()
			&& self.navigation.overlay.is_none()
		{
			self.pending_focus = Some("composer");
		}
	}

	/// Replace the visible dialog. A new id starts fresh editors; the same id
	/// keeps what the user typed.
	pub(crate) fn set_dialog(&mut self, dialog: Option<DesktopDialog>) {
		match dialog {
			Some(next) => {
				if self.dialog.is_none() || next.id != self.dialog_id {
					self.dialog_id.clone_from(&next.id);
					self.editors = next.fields.iter().map(FieldEdit::from_field).collect();
					self.dialog_error.clear();
					self.pending_focus = Some("dialog-initial");
				}
				self.settings = None;
				self.navigation.reveal_session();
				self.picker = None;
				self.dialog = Some(next);
			},
			None => {
				if self.dialog.take().is_some() {
					self.pending_focus = Some("composer");
				}
				self.dialog_id.clear();
				self.editors.clear();
				self.dialog_error.clear();
			},
		}
	}

	fn emit(&self, kind: &str, value: impl Into<String>, answers: Vec<DesktopAnswer>) {
		let emitter = self
			.emitter
			.lock()
			.unwrap_or_else(|e| e.into_inner())
			.clone();
		if let Some(emitter) = emitter {
			let action = DesktopAction { kind: kind.to_owned(), value: value.into(), answers };
			emitter.call(Ok(action), ThreadsafeFunctionCallMode::NonBlocking);
		}
	}

	fn send(&mut self) {
		let prompt = self.composer.text.trim();
		if prompt.is_empty() || self.workspace.model_id.is_empty() || self.closing || self.switching {
			return;
		}
		let prompt = prompt.to_owned();
		self.composer.replace_text("");
		self.emit("send", prompt, Vec::new());
	}

	fn emit_simple(&self, kind: &str) {
		self.emit(kind, String::new(), Vec::new());
	}

	/// Ask the worker to settle the session before the window quits.
	pub(crate) fn request_close(&mut self) {
		if self.closing {
			return;
		}
		self.closing = true;
		self.status = "Closing…".to_owned();
		self.emit_simple("quit");
	}

	fn select_session(&mut self, id: &str) {
		if self.closing || self.switching || self.dialog.is_some() {
			return;
		}
		self.settings = None;
		self.navigation.reveal_session();
		self.picker = None;
		if id != self.workspace.active_session_id {
			self.switching = true;
			self.emit("resume", id, Vec::new());
		}
	}

	fn new_session(&mut self, project: &str) {
		if self.closing || self.switching || self.dialog.is_some() {
			return;
		}
		self.settings = None;
		self.navigation.reveal_session();
		self.picker = None;
		self.switching = true;
		self.emit("new", project, Vec::new());
	}

	fn open_settings_from(&mut self, source: &'static str, tx: &mut Tx) {
		if self.dialog.is_some() || self.closing || self.switching {
			return;
		}
		self.navigation.overlay = None;
		self.picker = None;
		self.settings_status.clear();
		self.settings_return_focus = source;
		self.settings = Some(settings::Screen::default());
		tx.focus_when_shown(settings::FOCUS, tx.by_keys());
	}

	fn close_settings(&mut self, tx: &mut Tx) {
		self.settings = None;
		tx.focus_when_shown(self.settings_return_focus, tx.by_keys());
	}

	fn change_setting(&self, key: &str, value: &str) {
		self.emit("setting", key, vec![DesktopAnswer {
			id:    "value".to_owned(),
			value: value.to_owned(),
		}]);
	}

	fn is_draft(&self) -> bool {
		self.rows.is_empty() && !self.busy && self.dialog.is_none()
	}

	fn select_model(&mut self, id: String) {
		self.emit("model", id, Vec::new());
	}

	fn editor(&self, id: &str) -> Option<&TextEdit> {
		self.editors.iter().find(|e| e.id == id).map(|e| &e.text)
	}

	fn editor_mut(&mut self, id: &str) -> &mut TextEdit {
		let index = match self.editors.iter().position(|e| e.id == id) {
			Some(index) => index,
			None => {
				self.editors.push(FieldEdit {
					id:      id.to_owned(),
					text:    TextEdit::new(""),
					choices: Vec::new(),
					checked: false,
				});
				self.editors.len() - 1
			},
		};
		&mut self.editors[index].text
	}

	fn checked(&self, id: &str) -> bool {
		self
			.editors
			.iter()
			.find(|e| e.id == id)
			.is_some_and(|e| e.checked)
	}

	fn chosen(&self, id: &str, option: &str) -> bool {
		self
			.editors
			.iter()
			.find(|e| e.id == id)
			.is_some_and(|e| e.choices.iter().any(|c| c == option))
	}

	fn toggle_option(&mut self, id: &str, option: &str) {
		let multi = self
			.dialog
			.as_ref()
			.and_then(|d| d.fields.iter().find(|f| f.id == id))
			.is_some_and(|f| f.kind == "multi");
		if let Some(editor) = self.editors.iter_mut().find(|e| e.id == id) {
			if multi {
				if let Some(index) = editor.choices.iter().position(|c| c == option) {
					editor.choices.remove(index);
				} else {
					editor.choices.push(option.to_owned());
				}
			} else {
				editor.choices = vec![option.to_owned()];
			}
			self.emit_edit();
		}
	}

	fn toggle_checkbox(&mut self, id: &str) {
		if let Some(editor) = self.editors.iter_mut().find(|e| e.id == id) {
			editor.checked = !editor.checked;
			self.emit_edit();
		}
	}

	fn emit_edit(&self) {
		if let Some(dialog) = &self.dialog
			&& let Ok(answers) = self.collect_answers(false)
		{
			let id = dialog.id.clone();
			self.emit("edit", id, answers);
		}
	}

	/// Current values in dialog field order. With `validate`, required and
	/// numeric constraints are enforced; the first failure becomes the inline
	/// message.
	fn collect_answers(&self, validate: bool) -> Result<Vec<DesktopAnswer>, String> {
		let dialog = self
			.dialog
			.as_ref()
			.ok_or_else(|| "No dialog is open.".to_owned())?;
		let mut answers = Vec::with_capacity(dialog.fields.len());
		for field in &dialog.fields {
			let editor = self.editors.iter().find(|e| e.id == field.id);
			let value = match field.kind.as_str() {
				"checkbox" => {
					if editor.is_some_and(|e| e.checked) {
						"true".to_owned()
					} else {
						"false".to_owned()
					}
				},
				"select" | "multi" => {
					let choices = editor.map(|e| e.choices.clone()).unwrap_or_default();
					if field.kind == "multi" {
						json!(choices).to_string()
					} else {
						choices.first().cloned().unwrap_or_default()
					}
				},
				_ => editor
					.map(|e| e.text.text.trim().to_owned())
					.unwrap_or_default(),
			};
			if validate {
				if field.required && value.is_empty() {
					return Err(format!("{} is required.", field.label));
				}
				if field.kind == "number" && !value.is_empty() && value.parse::<f64>().is_err() {
					return Err(format!("{} must be a number.", field.label));
				}
			}
			answers.push(DesktopAnswer { id: field.id.clone(), value });
		}
		Ok(answers)
	}

	fn submit_dialog(&mut self) {
		let Some(id) = self.dialog.as_ref().map(|d| d.id.clone()) else {
			return;
		};
		match self.collect_answers(true) {
			Ok(answers) => self.emit("answer", id, answers),
			Err(message) => self.dialog_error = message,
		}
	}

	fn cancel_dialog(&mut self) {
		let Some(id) = self.dialog.as_ref().map(|d| d.id.clone()) else {
			return;
		};
		self.emit("cancel", id, Vec::new());
		self.set_dialog(None);
	}
}

pub(crate) fn spec() -> AppSpec<State> {
	AppSpec {
		min_size: Some((720.0, 560.0)),
		fonts: rune_theme_opencode::FONTS,
		families: rune_theme_opencode::FAMILIES,
		poll: Some(apply_window_requests),
		on_key: Some(shortcut),
		..AppSpec::new("oh-my-pi", (1280.0, 800.0), State::default, view)
	}
}

fn color_scheme(value: &str) -> ColorScheme {
	match value {
		"light" => ColorScheme::Light,
		"dark" => ColorScheme::Dark,
		_ => ColorScheme::System,
	}
}

fn apply_window_requests(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
	if let Some(key) = s.pending_focus.take() {
		tx.focus_when_shown(key, true);
	}
	if let Some(scheme) = s.pending_scheme.take() {
		tx.set_color_scheme(scheme);
	}
	false
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
	let dark = match color_scheme(&s.workspace.preferences.color_scheme) {
		ColorScheme::Light => false,
		ColorScheme::Dark => true,
		_ => cx.system_dark(),
	};
	let kit = rune_theme_opencode::kit(dark);
	let (width, height) = cx.window_size();
	let insets = cx.chrome_insets();
	let mut layer = Vec::new();
	if let Some(screen) = &s.settings {
		let page = col()
			.key("settings-window")
			.role("main")
			.w_full()
			.h_full()
			.fill(kit.c.bg_base)
			.pt(insets.top)
			.children((insets.height > 0.0).then(|| row().h(insets.height).w_full().window_drag()))
			.child(settings::view(s, screen, kit, width));
		layer.extend(navigation::overlay(s, kit, insets, width < NARROW_W));
		return rune_kit::root(page, layer);
	}
	let narrow = width < NARROW_W;
	let side = s.workspace.preferences.tab_layout != "top" && !narrow;
	let top_bar = !side || insets.trailing > 0.0;
	let side_width = if side { navigation::SIDE_W } else { 0.0 };
	let horizontal_inset = if narrow { 0.0 } else { PANEL_INSET };
	let top = if top_bar { TITLEBAR_H } else { PANEL_INSET };
	let panel_width = (width - side_width - 2.0 * horizontal_inset).max(0.0);
	let panel_height = (height - insets.top - top - PANEL_INSET).max(0.0);

	let content = if s.navigation.home {
		home::view(s, kit, panel_width)
	} else if s.is_draft() {
		composer::draft(s, kit, panel_height, panel_width, &mut layer)
	} else {
		conversation(s, kit, &mut layer)
	};
	let panel = style::surface(
		col()
			.key("workspace-panel")
			.role("main")
			.grow(1.0)
			.shrink()
			.min_w(0.0)
			.min_h(0.0)
			.mx(horizontal_inset)
			.mt(if side && !top_bar { PANEL_INSET } else { 0.0 })
			.mb(PANEL_INSET)
			.child(content),
		kit,
	);
	let base = col()
		.key("window")
		.fill(kit.c.bg_deep)
		.pt(insets.top)
		.children(top_bar.then(|| navigation::titlebar(s, kit, insets, width, narrow, side)))
		.child(
			row()
				.w_full()
				.grow(1.0)
				.min_h(0.0)
				.children(side.then(|| navigation::sidebar(s, kit, insets, top_bar)))
				.child(panel),
		);
	if s.dialog.is_none() && s.picker.is_none() {
		layer.extend(navigation::overlay(s, kit, insets, narrow));
	}
	rune_kit::root(base, layer)
}

fn conversation(s: &State, kit: &Kit, layer: &mut Vec<El>) -> El {
	let dock = match dialogs::dock(s, kit) {
		Some(dock) => dock.role("dialog").modal(false, State::cancel_dialog),
		None => composer::view(s, kit, layer),
	};
	col()
		.key("conversation")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.child(timeline::header(s, kit))
		.child(timeline::view(s, kit))
		.child(dock)
}

fn shortcut(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	if event.key == Key::Command('w') {
		s.request_close();
		return true;
	}
	if s.dialog.is_some() || s.picker.is_some() || s.navigation.overlay.is_some() {
		return false;
	}
	if s.navigation.project_dialog_active() {
		return false;
	}
	if tx.key_repeat() {
		return false;
	}
	match event.key {
		Key::Command(',') => {
			if s.settings.is_some() {
				s.close_settings(tx);
			} else {
				let source = if s.navigation.home {
					home::SEARCH
				} else {
					"composer"
				};
				s.open_settings_from(source, tx);
			}
		},
		Key::Escape if s.settings.is_some() => s.close_settings(tx),
		Key::Command('o') => navigation::open_project(s, tx),
		Key::Command('l') => {
			s.settings = None;
			s.navigation.reveal_session();
			tx.focus("composer", true);
		},
		Key::Command('k') => {
			s.settings = None;
			navigation::search(s, tx);
		},
		Key::Command('n') => navigation::new_session(s, tx),
		_ => return false,
	}
	true
}

#[cfg(test)]
mod tests {
	use rune::{Env, Runtime};

	use super::*;

	fn dialog_state() -> State {
		let mut state = State::default();
		state.set_dialog(Some(DesktopDialog {
			id:     "q1".into(),
			title:  "Deploy".into(),
			fields: vec![
				DesktopField {
					id:       "branch".into(),
					label:    "Branch".into(),
					kind:     "text".into(),
					options:  Vec::new(),
					value:    String::new(),
					required: true,
				},
				DesktopField {
					id:       "count".into(),
					label:    "Count".into(),
					kind:     "number".into(),
					options:  Vec::new(),
					value:    String::new(),
					required: false,
				},
			],
		}));
		state
	}

	#[test]
	fn a_required_field_keeps_the_dialog_open_and_shows_why() {
		let mut state = dialog_state();
		state.submit_dialog();
		assert!(state.dialog.is_some(), "an invalid submit must not close the dialog");
		assert_eq!(state.dialog_error, "Branch is required.");
	}

	#[test]
	fn a_non_numeric_value_is_refused() {
		let mut state = dialog_state();
		state.editor_mut("branch").replace_text("main");
		state.editor_mut("count").replace_text("three");
		state.submit_dialog();
		assert!(state.dialog.is_some());
		assert_eq!(state.dialog_error, "Count must be a number.");
	}

	#[test]
	fn a_new_dialog_id_discards_the_previous_draft() {
		let mut state = dialog_state();
		state.editor_mut("branch").replace_text("typed by mistake");
		let mut next = dialog_state().dialog.unwrap();
		next.id = "q2".into();
		state.set_dialog(Some(next));
		assert_eq!(state.editor("branch").unwrap().text, "");
	}

	#[test]
	fn the_same_dialog_id_keeps_the_typed_value() {
		let mut state = dialog_state();
		state.editor_mut("branch").replace_text("kept");
		let same = state.dialog.clone();
		state.set_dialog(same);
		assert_eq!(state.editor("branch").unwrap().text, "kept");
	}

	#[test]
	fn a_streamed_row_at_the_tail_is_appended() {
		let mut state = State {
			rows: vec![DesktopRow {
				kind: "user".into(),
				label: "You".into(),
				text: "go".into(),
				..DesktopRow::default()
			}],
			..State::default()
		};
		state.apply(Command::Row(1, DesktopRow {
			kind: "assistant".into(),
			label: "Assistant".into(),
			text: "ok".into(),
			..DesktopRow::default()
		}));
		assert_eq!(state.rows.len(), 2);
		assert_eq!(state.rows[1].kind, "assistant");
	}

	#[test]
	fn a_tool_row_updates_in_place_instead_of_appending() {
		let mut state = State {
			rows: vec![
				DesktopRow {
					kind: "user".into(),
					label: "You".into(),
					text: "go".into(),
					..DesktopRow::default()
				},
				DesktopRow {
					kind: "tool".into(),
					label: "bash".into(),
					text: "running".into(),
					..DesktopRow::default()
				},
			],
			..State::default()
		};
		state.apply(Command::Row(1, DesktopRow {
			kind: "toolResult".into(),
			label: "bash".into(),
			text: "done".into(),
			..DesktopRow::default()
		}));
		assert_eq!(state.rows.len(), 2);
		assert_eq!(state.rows[1].text, "done");
	}

	#[test]
	fn an_empty_session_with_saved_metadata_still_opens_the_draft() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			active_session_id: "saved-draft".into(),
			title: "New session".into(),
			..DesktopWorkspace::default()
		})));
		let mut rt = Runtime::new(state, view, (720.0, 600.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(rt.find("draft").is_some());
		rt.update(|s, _| {
			s.apply(Command::Row(0, DesktopRow {
				kind: "user".into(),
				text: "Start".into(),
				..DesktopRow::default()
			}));
		});
		rt.frame(0.0);
		assert!(rt.find("conversation").is_some());
		assert!(rt.find("composer").is_some());
	}

	#[test]
	fn a_long_tool_argument_does_not_hide_the_tool_name() {
		let state = State {
			rows: vec![DesktopRow {
				kind:    "tool".into(),
				label:   "ask".into(),
				id:      Some("ask-1".into()),
				summary: Some("argument ".repeat(120)),
				text:    "Live output".into(),
			}],
			..State::default()
		};
		let mut rt = Runtime::new(state, view, (720.0, 600.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let label = rt
			.elements()
			.into_iter()
			.find(|e| e.text.as_deref() == Some("ask"))
			.unwrap();
		assert!(!label.text_cut);

		let (x, y) = rt.find("tool-heading").expect("tool disclosure");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|e| e.text.as_deref() == Some("Live output"))
		);
	}

	#[test]
	fn a_720_point_window_opens_the_session_drawer_without_unmounting_the_composer() {
		let mut rt = Runtime::new(
			State { busy: true, ..State::default() },
			view,
			(720.0, 600.0),
			Env::new(true, 1.0),
		);
		rt.frame(0.0);
		let (x, y) = rt.find("sessions-toggle").expect("narrow sessions trigger");
		assert!(rt.find("top-tabs").is_none());
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find("session-drawer").is_some());
		assert!(rt.find("stop").is_some());
		assert!(rt.find("composer").is_some());
		rt.key(KeyEvent { key: Key::Escape, mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(rt.find("session-drawer").is_none());
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.focused && el.key.as_deref() == Some("sessions-toggle"))
		);
	}

	#[test]
	fn questions_accept_keyboard_input_and_return_focus_to_the_composer() {
		let mut state = dialog_state();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			active_session_id: "current".into(),
			..DesktopWorkspace::default()
		})));
		state.navigation.home = true;
		state.navigation.overlay = Some(navigation::Overlay::Drawer);
		state.set_dialog(state.dialog.clone());
		let mut rt = Runtime::new(state, view, (720.0, 700.0), Env::new(true, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.frame(0.0);
		rt.key(KeyEvent { key: Key::Text("main".into()), mods: rune::Mods::default() });
		rt.frame(0.0);
		assert_eq!(rt.state.editor("branch").unwrap().text, "main");
		let (x, y) = rt.find("dialog-cancel").expect("cancel button");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.dialog.is_none());
		assert!(rt.find("composer").is_some());
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.focused && el.key.as_deref() == Some("composer"))
		);
		assert!(rt.find("session-drawer").is_none());
		assert_eq!(rt.state.workspace.active_session_id, "current");
	}

	#[test]
	fn home_search_filters_real_sessions_without_changing_the_active_session() {
		let mut state = State::default();
		let workspace = DesktopWorkspace {
			project_name: "omp".into(),
			project_path: "/work/omp".into(),
			preferences: crate::DesktopPreferences {
				tab_layout: "top".into(),
				..crate::DesktopPreferences::default()
			},
			active_session_id: "active".into(),
			start_on_home: true,
			sessions: vec![
				crate::DesktopSession {
					id:           "active".into(),
					label:        "Investigate startup".into(),
					group:        "Today".into(),
					project_path: "/work/omp".into(),
				},
				crate::DesktopSession {
					id:           "older".into(),
					label:        "Fix tests".into(),
					group:        "Yesterday".into(),
					project_path: "/work/foreign".into(),
				},
			],
			..DesktopWorkspace::default()
		};
		state.apply(Command::Workspace(Box::new(workspace.clone())));
		let mut rt = Runtime::new(state, view, (1280.0, 800.0), Env::new(true, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.frame(0.0);
		assert!(rt.find("home-session:active").is_some());
		assert!(rt.find("home-session:older").is_some());
		rt.key(KeyEvent { key: Key::Text("TEST".into()), mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(rt.find("home-session:active").is_none());
		assert!(rt.find("home-session:older").is_some());
		let (x, y) = rt
			.find("tab:active")
			.expect("active session remains reachable from Home");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		rt.state.apply(Command::Workspace(Box::new(workspace)));
		assert!(!rt.state.navigation.home, "only the first workspace snapshot selects Home");
		assert_eq!(rt.state.workspace.active_session_id, "active");
	}

	#[test]
	fn a_switch_clears_the_draft_only_when_the_worker_commits_it() {
		let mut state = State::default();
		state.composer.replace_text("not yet sent");
		state.new_session("");
		state.apply(Command::Workspace(Box::default()));
		state.apply(Command::Switching(false));
		assert_eq!(state.composer.text, "not yet sent", "cancelling a switch preserves the draft");

		state.new_session("");
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			session_switched: true,
			..DesktopWorkspace::default()
		})));
		assert!(
			state.composer.text.is_empty(),
			"an unsaved session also starts with a clean composer"
		);
	}

	#[test]
	fn settings_keeps_save_feedback_and_returns_to_the_filtered_home() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			start_on_home: true,
			..DesktopWorkspace::default()
		})));
		state.navigation.query.replace_text("Unsent search");
		let mut rt = Runtime::new(state, view, (720.0, 600.0), Env::new(true, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.frame(0.0);
		let (x, y) = rt.find("home-settings").expect("Settings on Home");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find("settings-search").is_some());
		assert!(rt.find(home::SEARCH).is_none());
		assert!(rt.find("settings-layout-top").is_some());
		assert!(rt.find("settings-layout-side").is_some());
		assert!(rt.find("settings-layout-inbox").is_some());

		rt.update(|s, _| {
			s.apply(Command::SettingsStatus("This setting is overridden by project config.".into()));
			s.apply(Command::Status("1 message queued".into()));
		});
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|e| e.text.as_deref() == Some("This setting is overridden by project config."))
		);

		let (x, y) = rt.find("settings-back").expect("Back to app");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find(home::SEARCH).is_some());
		assert_eq!(rt.state.navigation.query.text, "Unsent search");
		assert!(
			rt.elements()
				.iter()
				.any(|e| e.focused && e.key.as_deref() == Some("home-settings"))
		);
	}
}
