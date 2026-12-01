//! The native workspace: a session rail, a text-first transcript, a composer,
//! and a modal for questions and approvals. All interaction state lives here;
//! the agent worker only publishes snapshots and receives gestures.

use napi::threadsafe_function::ThreadsafeFunctionCallMode;
use rune::{
	AppSpec, Cx, El, ScrollSpec, TextEdit, col, el, row, spacer, text,
	tok::{self, type_},
};
use rune_kit::{Button, ButtonVariant, Checkbox, ControlSize, Dialog, Kit, TextInput};
use serde_json::json;

use crate::{
	Command, DesktopAction, DesktopAnswer, DesktopChoice, DesktopDialog, DesktopField, DesktopRow,
	Emitter,
};

const RAIL_W: f32 = 240.0;
const CONTENT_W: f32 = 696.0;
const NARROW_W: f32 = 760.0;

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
	pub(crate) title:    String,
	pub(crate) model:    String,
	pub(crate) sessions: Vec<DesktopChoice>,
	pub(crate) models:   Vec<DesktopChoice>,
	pub(crate) rows:     Vec<DesktopRow>,
	pub(crate) busy:     bool,
	pub(crate) dialog:   Option<DesktopDialog>,
	pub(crate) status:   String,
	pub(crate) emitter:  Emitter,
	composer:            TextEdit,
	model_filter:        TextEdit,
	editors:             Vec<FieldEdit>,
	dialog_id:           String,
	dialog_error:        String,
	show_sessions:       bool,
	focused_initial:     bool,
	closing:             bool,
}

impl Default for State {
	fn default() -> Self {
		State {
			title:           String::new(),
			model:           String::new(),
			sessions:        Vec::new(),
			models:          Vec::new(),
			rows:            Vec::new(),
			busy:            false,
			dialog:          None,
			status:          String::new(),
			emitter:         Emitter::default(),
			composer:        TextEdit::new(""),
			model_filter:    TextEdit::new(""),
			editors:         Vec::new(),
			dialog_id:       String::new(),
			dialog_error:    String::new(),
			show_sessions:   false,
			focused_initial: false,
			closing:         false,
		}
	}
}

impl State {
	pub(crate) fn apply(&mut self, command: Command) {
		match command {
			Command::Workspace { title, model, sessions, models } => {
				self.title = title;
				self.model = model;
				self.sessions = sessions;
				self.models = models;
			},
			Command::Rows(rows) => self.rows = rows,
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
			Command::Dialog(dialog) => self.set_dialog(dialog),
			Command::Status(status) => self.status = status,
			Command::RequestClose => self.request_close(),
			// Handled by the update closure, which has the transaction that quits.
			Command::Close => {},
		}
	}

	/// Replace the visible dialog. A new id starts fresh editors; the same id
	/// keeps what the user typed.
	pub(crate) fn set_dialog(&mut self, dialog: Option<DesktopDialog>) {
		match dialog {
			Some(next) => {
				if next.id != self.dialog_id {
					self.dialog_id.clone_from(&next.id);
					self.editors = next.fields.iter().map(FieldEdit::from_field).collect();
					self.dialog_error.clear();
				}
				self.dialog = Some(next);
			},
			None => {
				self.dialog = None;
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
		let prompt = self.composer.text.trim().to_owned();
		if prompt.is_empty() {
			return;
		}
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

	fn select_session(&mut self, id: String) {
		self.show_sessions = false;
		self.emit("resume", id, Vec::new());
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
		poll: Some(focus_composer_once),
		..AppSpec::new("oh-my-pi", (1280.0, 800.0), State::default, view)
	}
}

/// A chat window opens with the caret in its prompt, not on the rail.
fn focus_composer_once(s: &mut State, _now: f64, tx: &mut rune::Tx) -> bool {
	if !s.focused_initial && s.dialog.is_none() {
		s.focused_initial = true;
		tx.focus("composer", true);
	}
	false
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
	let dark = cx.system_dark();
	let kit = Kit::neutral(dark);
	let theme = tok::theme(dark);
	let narrow = cx.window_size().0 < NARROW_W;
	let mut layer = Vec::new();
	let base = if narrow {
		narrow_layout(s, &kit, &theme)
	} else {
		wide_layout(s, &kit, &theme)
	};
	if s.dialog.is_some() {
		dialog_layer(s, &kit, &mut layer);
	}
	rune_kit::root(base, layer).on_key(|_s: &mut State, event, tx: &mut rune::Tx| {
		if event.key == rune::Key::Command('l') {
			tx.focus("composer", true);
			true
		} else {
			false
		}
	})
}

fn wide_layout(s: &State, kit: &Kit, theme: &tok::Theme) -> El {
	row()
		.key("window")
		.w_full()
		.h_full()
		.fill(kit.c.bg_deep)
		.padding(8.0)
		.gap(8.0)
		.child(rail(s, kit, theme))
		.child(main_panel(s, kit, theme))
}

fn narrow_layout(s: &State, kit: &Kit, theme: &tok::Theme) -> El {
	let header = row()
		.key("narrow-header")
		.w_full()
		.h(44.0)
		.padding(12.0)
		.center_y()
		.gap(8.0)
		.child(
			Button::new(if s.show_sessions { "Back" } else { "Sessions" })
				.variant(ButtonVariant::Ghost)
				.on_press(|s: &mut State| s.show_sessions = !s.show_sessions)
				.build(kit)
				.key("sessions-toggle"),
		)
		.child(
			text(display_title(s))
				.font(type_::TITLE)
				.color(theme.text)
				.truncate(),
		)
		.child(spacer())
		.child(
			text(s.model.clone())
				.font(type_::LABEL)
				.color(theme.text_secondary)
				.truncate(),
		);
	let body = if s.show_sessions {
		rail_contents(s, kit, theme)
	} else {
		main_contents(s, kit, theme)
	};
	col()
		.key("window-narrow")
		.w_full()
		.h_full()
		.fill(kit.c.bg_deep)
		.padding(8.0)
		.gap(8.0)
		.child(header)
		.child(
			col()
				.key("narrow-panel")
				.grow(1.0)
				.min_h(0.0)
				.w_full()
				.radius(10.0)
				.fill(kit.c.bg_base)
				.child(body),
		)
}

fn display_title(s: &State) -> String {
	if s.title.trim().is_empty() {
		"oh-my-pi".to_owned()
	} else {
		s.title.clone()
	}
}

fn rail(s: &State, kit: &Kit, theme: &tok::Theme) -> El {
	col()
		.key("rail")
		.w(RAIL_W)
		.h_full()
		.padding(8.0)
		.gap(6.0)
		.child(
			text(display_title(s))
				.font(type_::TITLE)
				.color(theme.text)
				.truncate()
				.key("rail-title"),
		)
		.child(rail_contents(s, kit, theme))
		.child(
			text("omp desktop")
				.font(type_::LABEL)
				.color(theme.text_secondary)
				.key("rail-foot"),
		)
}

fn rail_contents(s: &State, kit: &Kit, theme: &tok::Theme) -> El {
	let mut list = col().key("rail-list").w_full().gap(2.0);
	if s.sessions.is_empty() {
		list = list.child(
			text("No saved sessions yet.")
				.font(type_::BODY)
				.color(theme.text_secondary)
				.wrap()
				.key("sessions-empty"),
		);
	}
	for choice in &s.sessions {
		let id = choice.id.clone();
		list = list.child(nav_row(
			choice.label.clone(),
			choice.label == s.title,
			kit,
			theme,
			format!("session-{}", choice.id),
			std::rc::Rc::new(move |s: &mut State| s.select_session(id.clone())),
		));
	}
	let filter = s.model_filter.text.trim().to_lowercase();
	let mut models = col().key("model-list").w_full().gap(2.0);
	let mut matched = 0usize;
	let mut shown = 0usize;
	for choice in &s.models {
		if !filter.is_empty() && !choice.label.to_lowercase().contains(&filter) {
			continue;
		}
		matched += 1;
		if shown >= 60 {
			continue;
		}
		shown += 1;
		let id = choice.id.clone();
		let selected = choice.label == s.model || choice.id == s.model;
		models = models.child(nav_row(
			choice.label.clone(),
			selected,
			kit,
			theme,
			format!("model-{}", choice.id),
			std::rc::Rc::new(move |s: &mut State| s.select_model(id.clone())),
		));
	}
	if matched == 0 && !s.models.is_empty() {
		models = models.child(
			text("No models match.")
				.font(type_::BODY)
				.color(theme.text_secondary)
				.wrap()
				.key("models-empty"),
		);
	} else if matched > shown {
		models = models.child(
			text(format!("{} more; type to narrow the list.", matched - shown))
				.font(type_::LABEL)
				.color(theme.text_secondary)
				.wrap()
				.key("models-more"),
		);
	}
	let scroll = col()
		.key("rail-scroll")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.gap(4.0)
		.child(
			text("Sessions")
				.font(type_::LABEL)
				.color(theme.text_secondary),
		)
		.child(list)
		.child(text("Model").font(type_::LABEL).color(theme.text_secondary))
		.child(
			TextInput::new(&s.model_filter)
				.placeholder("Filter models")
				.plain()
				.width(None)
				.on_edit(|s: &mut State| &mut s.model_filter)
				.build(kit)
				.key("model-filter"),
		)
		.child(models)
		.scroll(ScrollSpec { stick_bottom: false });
	col()
		.key("rail-contents")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.gap(6.0)
		.child(
			Button::new("New session")
				.variant(ButtonVariant::Submit)
				.control_size(ControlSize::Small)
				.on_press(|s: &mut State| s.emit_simple("new"))
				.build(kit)
				.w_full()
				.key("new-session")
				.on_key(|s: &mut State, event, _| {
					if event.key == rune::Key::Enter {
						s.emit_simple("new");
						true
					} else {
						false
					}
				}),
		)
		.child(scroll)
}

/// A left-aligned rail row: sessions and models are a list, not a row of
/// buttons.
fn nav_row(
	label: String,
	selected: bool,
	kit: &Kit,
	theme: &tok::Theme,
	key: String,
	on_press: std::rc::Rc<dyn Fn(&mut State)>,
) -> El {
	let activate = std::rc::Rc::clone(&on_press);
	let row = row()
		.key(key)
		.role("button")
		.label(label.clone())
		.w_full()
		.h(28.0)
		.px(8.0)
		.center_y()
		.radius(6.0)
		.focusable(true)
		.focus_ring(2.0, 2.0, kit.c.border_focus)
		.hover(kit.c.hover)
		.press(kit.c.pressed)
		.on_press(move |s: &mut State| on_press(s))
		.on_key(move |s: &mut State, event, _| match &event.key {
			rune::Key::Enter => {
				activate(s);
				true
			},
			rune::Key::Text(text) if text == " " => {
				activate(s);
				true
			},
			_ => false,
		})
		.child(
			text(label)
				.font(type_::BODY)
				.color(if selected {
					kit.c.text_accent
				} else {
					theme.text_secondary
				})
				.truncate(),
		);
	if selected {
		row.fill(kit.c.layer_02)
	} else {
		row
	}
}

fn main_panel(s: &State, kit: &Kit, theme: &tok::Theme) -> El {
	col()
		.key("panel")
		.grow(1.0)
		.min_w(0.0)
		.h_full()
		.radius(10.0)
		.fill(kit.c.bg_base)
		.child(main_contents(s, kit, theme))
}

fn main_contents(s: &State, kit: &Kit, theme: &tok::Theme) -> El {
	col()
		.key("main")
		.w_full()
		.h_full()
		.child(header(s, kit, theme))
		.child(transcript(s, theme))
		.child(composer(s, kit, theme))
}

fn header(s: &State, kit: &Kit, theme: &tok::Theme) -> El {
	let detail = if s.busy {
		"Working…".to_owned()
	} else if s.status.trim().is_empty() {
		s.model.clone()
	} else {
		s.status.clone()
	};
	row()
		.key("header")
		.w_full()
		.h(48.0)
		.padding(14.0)
		.center_y()
		.gap(8.0)
		.window_drag()
		.child(
			text(display_title(s))
				.font(type_::TITLE)
				.color(theme.text)
				.max_w(340.0)
				.truncate(),
		)
		.child(spacer())
		.child(
			text(detail)
				.font(type_::LABEL)
				.color(if s.busy {
					kit.c.text_accent
				} else {
					theme.text_secondary
				})
				.max_w(420.0)
				.truncate()
				.key("status"),
		)
		.child(
			Button::new("Close")
				.variant(ButtonVariant::Ghost)
				.control_size(ControlSize::Small)
				.on_press(|s: &mut State| s.request_close())
				.build(kit)
				.key("quit")
				.on_key(|s: &mut State, event, _| {
					if event.key == rune::Key::Enter {
						s.request_close();
						true
					} else {
						false
					}
				}),
		)
}

fn transcript(s: &State, theme: &tok::Theme) -> El {
	let mut rows = col().key("rows").w_full().gap(10.0);
	if s.rows.is_empty() {
		rows = rows.child(
			col()
				.key("empty")
				.w_full()
				.padding(24.0)
				.gap(6.0)
				.child(text("No messages yet").font(type_::TITLE).color(theme.text))
				.child(
					text("Send a prompt below to start this session.")
						.font(type_::BODY)
						.color(theme.text_secondary)
						.wrap(),
				),
		);
	}
	for (index, row) in s.rows.iter().enumerate() {
		rows = rows.child(row_view(index, row, theme));
	}
	row()
		.key("transcript")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.justify_center()
		.child(
			col()
				.key("transcript-scroll")
				.w_full()
				.max_w(CONTENT_W)
				.grow(1.0)
				.min_h(0.0)
				.padding(16.0)
				.scroll(ScrollSpec::stick_bottom())
				.child(rows),
		)
}

fn row_view(index: usize, row: &DesktopRow, theme: &tok::Theme) -> El {
	let (ink, fill) = match row.kind.as_str() {
		"user" => (theme.text, theme.control_track),
		"assistant" => (theme.text, rune::Color::TRANSPARENT),
		"thinking" => (theme.text_secondary, rune::Color::TRANSPARENT),
		"tool" | "toolResult" => (theme.text_secondary, theme.control_track),
		"error" => (theme.text, theme.control_track),
		_ => (theme.text_secondary, rune::Color::TRANSPARENT),
	};
	let label = if row.label.trim().is_empty() {
		match row.kind.as_str() {
			"user" => "You".to_owned(),
			"assistant" => "Assistant".to_owned(),
			"thinking" => "Thinking".to_owned(),
			"tool" => "Tool".to_owned(),
			"toolResult" => "Result".to_owned(),
			"error" => "Error".to_owned(),
			kind => kind.to_owned(),
		}
	} else {
		row.label.clone()
	};
	col()
		.key(format!("row-{index}"))
		.w_full()
		.gap(3.0)
		.padding(10.0)
		.radius(8.0)
		.fill(fill)
		.child(
			text(label)
				.font(type_::LABEL)
				.color(theme.text_secondary)
				.truncate(),
		)
		.child(
			text(row.text.clone())
				.font(type_::BODY)
				.color(ink)
				.wrap()
				.w_full(),
		)
}

fn composer(s: &State, kit: &Kit, theme: &tok::Theme) -> El {
	let input = TextInput::new(&s.composer)
		.placeholder("Ask anything…")
		.plain()
		.width(None)
		.on_edit(|s: &mut State| &mut s.composer)
		.on_submit(|s: &mut State, _| s.send())
		.build(kit)
		.key("composer")
		.grow(1.0);
	let action = if s.busy {
		Button::new("Stop")
			.variant(ButtonVariant::Danger)
			.on_press(|s: &mut State| s.emit_simple("stop"))
			.build(kit)
			.key("stop")
			.on_key(|s: &mut State, event, _| {
				if event.key == rune::Key::Enter {
					s.emit_simple("stop");
					true
				} else {
					false
				}
			})
	} else {
		Button::new("Send")
			.variant(ButtonVariant::Submit)
			.on_press(|s: &mut State| s.send())
			.build(kit)
			.key("send")
			.on_key(|s: &mut State, event, _| {
				if event.key == rune::Key::Enter {
					s.send();
					true
				} else {
					false
				}
			})
	};
	col()
		.key("composer-dock")
		.w_full()
		.padding(12.0)
		.gap(6.0)
		.child(
			row()
				.key("composer-box")
				.w_full()
				.gap(8.0)
				.center_y()
				.padding(8.0)
				.radius(10.0)
				.fill(kit.c.layer_03)
				.border(1.0, kit.c.border_strong)
				.child(input)
				.child(action),
		)
		.child(
			row()
				.w_full()
				.padding(2.0)
				.gap(8.0)
				.center_y()
				.child(
					Button::new("Retry")
						.variant(ButtonVariant::Ghost)
						.control_size(ControlSize::Small)
						.disabled(s.busy)
						.on_press(|s: &mut State| s.emit_simple("retry"))
						.build(kit)
						.key("retry")
						.on_key(|s: &mut State, event, _| {
							if event.key == rune::Key::Enter {
								s.emit_simple("retry");
								true
							} else {
								false
							}
						}),
				)
				.child(spacer())
				.child(
					text(if s.busy {
						"The agent is working."
					} else {
						"Enter sends."
					})
					.font(type_::LABEL)
					.color(theme.text_secondary),
				),
		)
}

fn dialog_layer(s: &State, kit: &Kit, layer: &mut Vec<El>) {
	let Some(dialog) = &s.dialog else {
		return;
	};
	let mut dialog_kit = kit.clone();
	// The neutral theme's layer_01 is the page itself; a dialog needs a raised
	// surface, a darker scrim and more than one title size.
	dialog_kit.c.layer_01 = kit.c.bg_base;
	// Inputs keep their own fill; the dialog panel above needs to differ from
	// it.
	dialog_kit.c.bg_base = kit.c.layer_03;
	dialog_kit.c.scrim = rune::Color::BLACK.alpha(0.55);
	dialog_kit.metrics.dialog = Some(rune_kit::DialogMetrics {
		padding: 16.0,
		radius:  12.0,
		title:   Some(rune::TextStyle::new(16.0, 600.0).lh(22.0)),
	});
	let mut body = col()
		.key("dialog-body")
		.w_full()
		.gap(12.0)
		.px(16.0)
		.pb(16.0);
	for field in &dialog.fields {
		body = body.child(field_view(s, &dialog_kit, field));
	}
	if !s.dialog_error.is_empty() {
		body = body.child(
			text(s.dialog_error.clone())
				.font(type_::BODY)
				.color(kit.c.danger.fg)
				.wrap()
				.key("dialog-error"),
		);
	}
	let actions = row()
		.key("dialog-actions")
		.w_full()
		.justify_end()
		.gap(8.0)
		.padding(0.0)
		.pt(4.0)
		.child(
			Button::new("Cancel")
				.variant(ButtonVariant::Ghost)
				.on_press(|s: &mut State| s.cancel_dialog())
				.build(kit)
				.key("dialog-cancel"),
		)
		.child(
			Button::new("Submit")
				.variant(ButtonVariant::Submit)
				.on_press(|s: &mut State| s.submit_dialog())
				.build(kit)
				.key("dialog-submit"),
		);
	body = body.child(actions).on_key(|s: &mut State, event, _| {
		if event.key == rune::Key::Enter {
			s.submit_dialog();
			true
		} else {
			false
		}
	});
	Dialog::new(format!("dialog-{}", dialog.id), dialog.title.clone())
		.open(true)
		.width(560.0)
		.fit()
		.close_button(false)
		.on_close(|s: &mut State| s.cancel_dialog())
		.child(body)
		.build(&dialog_kit, layer);
}

/// A single-select row reads as a radio, a multi-select row as a checkbox.
fn choice_row(
	label: String,
	checked: bool,
	multi: bool,
	kit: &Kit,
	key: String,
	on_press: std::rc::Rc<dyn Fn(&mut State)>,
) -> El {
	let activate = std::rc::Rc::clone(&on_press);
	let marker = el()
		.size(16.0, 16.0)
		.radius(if multi { 4.0 } else { 8.0 })
		.border(
			1.0,
			if checked {
				kit.c.text_accent
			} else {
				kit.c.border_strong
			},
		)
		.center()
		.child(if checked {
			el()
				.size(8.0, 8.0)
				.radius(if multi { 2.0 } else { 4.0 })
				.fill(kit.c.text_accent)
		} else {
			el()
		});
	row()
		.key(key)
		.role(if multi { "checkbox" } else { "radio" })
		.label(label.clone())
		.checked(checked)
		.w_full()
		.h(28.0)
		.gap(8.0)
		.center_y()
		.padding(4.0)
		.radius(6.0)
		.focusable(true)
		.focus_ring(2.0, 2.0, kit.c.border_focus)
		.on_press(move |s: &mut State| on_press(s))
		.on_key(move |s: &mut State, event, _| match &event.key {
			rune::Key::Enter => {
				activate(s);
				true
			},
			rune::Key::Text(text) if text == " " => {
				activate(s);
				true
			},
			_ => false,
		})
		.child(marker)
		.child(text(label).font(type_::BODY).color(kit.c.text_base))
}

fn field_view(s: &State, kit: &Kit, field: &DesktopField) -> El {
	let label = text(field.label.clone())
		.font(type_::LABEL)
		.color(kit.c.text_base)
		.wrap()
		.w_full();
	let id = field.id.clone();
	let control = match field.kind.as_str() {
		"select" | "multi" => {
			let multi = field.kind == "multi";
			let mut options = col().key("options").w_full().gap(6.0);
			for option in &field.options {
				let option_id = option.id.clone();
				let field_id = id.clone();
				let checked = s.chosen(&id, &option.id);
				options = options.child(choice_row(
					option.label.clone(),
					checked,
					multi,
					kit,
					format!("option-{}-{}", field.id, option.id),
					std::rc::Rc::new(move |s: &mut State| s.toggle_option(&field_id, &option_id)),
				));
			}
			let hint = if multi {
				"Choose any that apply."
			} else {
				"Choose one."
			};
			col()
				.key("choices")
				.w_full()
				.gap(6.0)
				.child(options)
				.child(text(hint).font(type_::LABEL).color(kit.c.text_muted))
		},
		"checkbox" => {
			let checked = s.checked(&id);
			return col()
				.key(format!("field-{}", field.id))
				.w_full()
				.gap(6.0)
				.child(
					Checkbox::new(checked)
						.label(field.label.clone())
						.on_toggle(move |s: &mut State| s.toggle_checkbox(&id))
						.build(kit)
						.key(format!("checkbox-{}", field.id)),
				);
		},
		_ => {
			let edit = s.editor(&id).cloned().unwrap_or_else(|| TextEdit::new(""));
			let mut input = TextInput::new(&edit)
				.placeholder(field.label.clone())
				.width(None)
				.on_edit(move |s: &mut State| s.editor_mut(&id))
				.on_change(|s: &mut State, _| s.emit_edit())
				.on_submit(|s: &mut State, _| s.submit_dialog());
			if field.kind == "password" {
				input = input.secure();
			}
			if field.kind == "number" {
				input = input.input_mode(rune::InputMode::Decimal);
			}
			input.build(kit).key(format!("input-{}", field.id))
		},
	};
	col()
		.key(format!("field-{}", field.id))
		.w_full()
		.gap(6.0)
		.child(label)
		.child(control)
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
			rows: vec![DesktopRow { kind: "user".into(), label: "You".into(), text: "go".into() }],
			..State::default()
		};
		state.apply(Command::Row(1, DesktopRow {
			kind:  "assistant".into(),
			label: "Assistant".into(),
			text:  "ok".into(),
		}));
		assert_eq!(state.rows.len(), 2);
		assert_eq!(state.rows[1].kind, "assistant");
	}

	#[test]
	fn a_tool_row_updates_in_place_instead_of_appending() {
		let mut state = State {
			rows: vec![
				DesktopRow { kind: "user".into(), label: "You".into(), text: "go".into() },
				DesktopRow { kind: "tool".into(), label: "bash".into(), text: "running".into() },
			],
			..State::default()
		};
		state.apply(Command::Row(1, DesktopRow {
			kind:  "toolResult".into(),
			label: "bash".into(),
			text:  "done".into(),
		}));
		assert_eq!(state.rows.len(), 2);
		assert_eq!(state.rows[1].text, "done");
	}

	#[test]
	fn a_narrow_window_exposes_the_session_picker_and_stop() {
		let mut rt = Runtime::new(
			State { busy: true, ..State::default() },
			view,
			(720.0, 600.0),
			Env::new(true, 1.0),
		);
		rt.frame(0.0);
		assert!(rt.find("sessions-toggle").is_some());
		assert!(rt.find("stop").is_some());
		assert!(rt.find("composer").is_some());
	}

	#[test]
	fn the_dialog_renders_and_cancel_is_clickable() {
		let state = dialog_state();
		let mut rt = Runtime::new(state, view, (1000.0, 700.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let (x, y) = rt.find("dialog-cancel").expect("cancel button");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.dialog.is_none());
	}
}
