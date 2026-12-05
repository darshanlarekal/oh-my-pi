use std::{
	fs::{self, File},
	io::{Read, Write},
	path::{Path, PathBuf},
	sync::atomic::{AtomicU64, Ordering},
};

use rune::{
	ClipboardContent, ClipboardImage, El, Key, Mods, TextEdit, Tx, auto_grow, col, el, icon, row,
	spacer, text, text_input,
};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons;
use serde_json::json;

use super::{
	State, completion, navigation, picker, settings,
	style::{self, BODY, DOCK_W, DRAFT_W, UI},
};
use crate::DesktopAnswer;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Picker {
	AgentMode,
	Model,
	TitleModel,
	Effort,
}

impl Picker {
	pub(super) const fn trigger(self) -> &'static str {
		match self {
			Self::Model => "composer-model",
			Self::TitleModel => "settings-title-model",
			Self::AgentMode => "composer-agent-mode",
			Self::Effort => "composer-effort",
		}
	}

	pub(super) const fn is_model(self) -> bool {
		matches!(self, Self::Model | Self::TitleModel)
	}
}

/// One message can carry at most this many files or images.
const MAX_ATTACHMENTS: usize = 8;
/// A file is refused above this size. The same ceiling applies to a pasted
/// image.
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
/// All attachments of one message together.
const MAX_TOTAL_BYTES: u64 = 40 * 1024 * 1024;
/// Bytes read from the start of a file to tell text from binary and to
/// recognise an image.
const SNIFF_BYTES: usize = 4096;
/// Only names pasted images; the file itself is a private tempfile held by its
/// attachment.
static PASTE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
/// Below this composer width the footer puts the model selector on its own row,
/// so every control, Send included, stays inside the box.
const COMPACT_FOOTER_WIDTH: f32 = 670.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
	Image,
	File,
}

impl Kind {
	const fn wire(self) -> &'static str {
		match self {
			Self::Image => "image",
			Self::File => "file",
		}
	}

	const fn icon(self) -> &'static rune::Icon {
		match self {
			Self::Image => &icons::OUTLINE_PHOTO,
			Self::File => &icons::FILE_DOCUMENT,
		}
	}
}

struct Attachment {
	path:  PathBuf,
	name:  String,
	kind:  Kind,
	bytes: u64,
	/// A clipboard bitmap lives only as long as its chip. Dropping this path
	/// deletes the file.
	temp:  Option<tempfile::TempPath>,
}

/// Attachments belong to the composer, not to a dialog or picker. The cached
/// width lets the footer react to the window a frame after it lays out.
pub(super) struct Attachments {
	items:        Vec<Attachment>,
	path:         TextEdit,
	path_open:    bool,
	drop_hover:   bool,
	notice:       String,
	layout_width: f32,
}

impl Default for Attachments {
	fn default() -> Self {
		Self {
			items:        Vec::new(),
			path:         TextEdit::new(""),
			path_open:    false,
			drop_hover:   false,
			notice:       String::new(),
			layout_width: f32::MAX,
		}
	}
}

impl Attachments {
	pub(super) fn is_empty(&self) -> bool {
		self.items.is_empty()
	}

	/// Whether this exact path is already attached; completion accepts a row
	/// only after the attachment store has taken it.
	pub(super) fn contains(&self, path: &Path) -> bool {
		self.items.iter().any(|item| item.path == path)
	}

	fn total_bytes(&self) -> u64 {
		self.items.iter().map(|item| item.bytes).sum()
	}

	pub(super) fn clear(&mut self) {
		self.items.clear();
		self.path.replace_text("");
		self.path_open = false;
		self.drop_hover = false;
		self.notice.clear();
	}

	pub(super) fn note(&mut self, message: impl Into<String>) {
		self.notice = message.into();
	}

	fn add_paths(&mut self, paths: &[PathBuf]) -> (usize, Option<String>) {
		let mut added = 0;
		let mut error = None;
		for path in paths {
			match self.add_path(path) {
				Ok(()) => added += 1,
				Err(message) => {
					error.get_or_insert(message);
				},
			}
		}
		(added, error)
	}

	pub(super) fn add_path(&mut self, path: &Path) -> Result<(), String> {
		if path.as_os_str().is_empty() {
			return Err("Enter an absolute file path.".to_owned());
		}
		if !path.is_absolute() {
			return Err(format!("Use an absolute path: {}", path.display()));
		}
		if path.to_str().is_none() {
			return Err(format!("{} is not valid UTF-8.", path.display()));
		}
		if self.contains(path) {
			return Err(format!("{} is already attached.", file_name(path)));
		}
		if self.items.len() >= MAX_ATTACHMENTS {
			return Err(format!("Attach up to {MAX_ATTACHMENTS} files per message."));
		}
		let (bytes, kind) = inspect(path)?;
		if self.total_bytes().saturating_add(bytes) > MAX_TOTAL_BYTES {
			return Err(format!(
				"Attachments are limited to {} in total.",
				byte_label(MAX_TOTAL_BYTES)
			));
		}
		self.items.push(Attachment {
			path: path.to_path_buf(),
			name: file_name(path),
			kind,
			bytes,
			temp: None,
		});
		self.notice.clear();
		Ok(())
	}

	fn add_clipboard_image(&mut self, image: &ClipboardImage) -> Result<(), String> {
		if self.items.len() >= MAX_ATTACHMENTS {
			return Err(format!("Attach up to {MAX_ATTACHMENTS} files per message."));
		}
		let bytes = image.png().len() as u64;
		if bytes > MAX_FILE_BYTES {
			return Err(format!("The pasted image is larger than {}.", byte_label(MAX_FILE_BYTES)));
		}
		if self.total_bytes().saturating_add(bytes) > MAX_TOTAL_BYTES {
			return Err(format!(
				"Attachments are limited to {} in total.",
				byte_label(MAX_TOTAL_BYTES)
			));
		}
		let sequence = PASTE_SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1;
		let mut file = tempfile::Builder::new()
			.prefix("omp-desktop-image-")
			.suffix(".png")
			.tempfile()
			.map_err(|error| format!("Could not save the pasted image: {error}."))?;
		file
			.write_all(image.png())
			.map_err(|error| format!("Could not save the pasted image: {error}."))?;
		file
			.flush()
			.map_err(|error| format!("Could not save the pasted image: {error}."))?;
		let path = file.path().to_path_buf();
		let temp = file.into_temp_path();
		self.items.push(Attachment {
			path,
			name: format!("Pasted image {sequence}"),
			kind: Kind::Image,
			bytes,
			temp: Some(temp),
		});
		self.notice.clear();
		Ok(())
	}

	fn remove_path(&mut self, path: &Path) {
		if let Some(index) = self.items.iter().position(|item| item.path == path) {
			self.items.remove(index);
			self.notice.clear();
		}
	}

	/// Files can disappear, grow or change type between attach and send. Recheck
	/// the exact paths the user attached; a failure keeps the draft and
	/// dispatches nothing.
	fn validate(&self) -> Result<(), String> {
		if self.items.len() > MAX_ATTACHMENTS {
			return Err(format!("Attach up to {MAX_ATTACHMENTS} files per message."));
		}
		let mut total = 0_u64;
		for item in &self.items {
			let (bytes, kind) = inspect(&item.path)?;
			if kind != item.kind {
				return Err(format!(
					"{} changed since it was attached. Remove it and attach it again.",
					item.name
				));
			}
			total = total.saturating_add(bytes);
		}
		if total > MAX_TOTAL_BYTES {
			return Err(format!(
				"Attachments are limited to {} in total.",
				byte_label(MAX_TOTAL_BYTES)
			));
		}
		Ok(())
	}

	fn wire(&self) -> String {
		let items: Vec<_> = self
			.items
			.iter()
			.map(|item| {
				let mut entry = json!({
					"path": item.path.to_string_lossy(),
					"name": item.name.clone(),
					"kind": item.kind.wire(),
				});
				if item.temp.is_some() {
					entry["temporary"] = json!(true);
				}
				entry
			})
			.collect();
		json!(items).to_string()
	}
}

pub(super) fn draft(
	s: &State,
	kit: &Kit,
	panel_height: f32,
	available_width: f32,
	layer: &mut Vec<El>,
) -> El {
	picker::mount(s, kit, layer);
	completion::mount(s, kit, layer, available_width);
	col()
		.key("draft")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.items_center()
		.px(24.0)
		.child(el().h((panel_height * 0.25375).max(0.0)).shrink())
		.child(style::wordmark(kit, available_width))
		.child(
			col()
				.mt(32.0)
				.w_full()
				.max_w(DRAFT_W)
				.child(prompt(s, kit))
				.children(location(s, kit))
				.children((!s.status.trim().is_empty()).then(|| {
					text(s.status.as_str())
						.key("status")
						.role("status")
						.font(UI)
						.color(kit.c.text_muted)
						.wrap()
						.mt(4.0)
						.px(14.0)
				})),
		)
}

pub(super) fn view(s: &State, kit: &Kit, layer: &mut Vec<El>) -> El {
	picker::mount(s, kit, layer);
	completion::mount(s, kit, layer, DOCK_W);
	col()
		.key("composer-dock")
		.w_full()
		.items_center()
		.px(12.0)
		.pb(12.0)
		.child(prompt(s, kit).max_w(DOCK_W))
}

pub(super) fn starting(kit: &Kit) -> El {
	row()
		.key("switching-status")
		.role("status")
		.w_full()
		.h(100.0)
		.justify_center()
		.center_y()
		.child(text("Starting session…").font(UI).color(kit.c.text_muted))
}

fn location(s: &State, kit: &Kit) -> Option<El> {
	let w = &s.workspace;
	if w.project_name.is_empty() && w.project_path.is_empty() && w.branch.is_empty() {
		return None;
	}
	let identity_width = (s.attachments.layout_width / 3.0).min(224.0);
	let mut tray = row()
		.key("draft-location")
		.w_full()
		.mt(8.0)
		.px(14.0)
		.h(30.0)
		.center_y()
		.gap(18.0);
	if !w.project_name.is_empty() {
		tray = tray.child(
			row()
				.center_y()
				.gap(6.0)
				.max_w(identity_width)
				.help(w.project_name.as_str())
				.min_w(0.0)
				.child(style::avatar(kit, &w.project_name))
				.child(
					text(w.project_name.clone())
						.font(UI)
						.color(kit.c.text_muted)
						.truncate()
						.shrink()
						.min_w(0.0),
				),
		);
	}
	if !w.project_path.is_empty() || !w.branch.is_empty() {
		let branch = if w.branch.is_empty() {
			"No branch"
		} else {
			&w.branch
		};
		tray = tray.child(
			row()
				.center_y()
				.gap(6.0)
				.max_w(identity_width)
				.help(branch)
				.min_w(0.0)
				.child(
					icon(&icons::BRANCH, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(
					text(branch)
						.font(UI)
						.color(kit.c.text_muted)
						.truncate()
						.shrink()
						.min_w(0.0),
				),
		);
	}
	Some(
		tray
			.child(spacer())
			.children((!w.project_path.is_empty()).then(|| {
				text(w.project_path.as_str())
					.font(UI)
					.color(kit.c.text_faint)
					.help(w.project_path.as_str())
					.truncate()
					.shrink()
					.min_w(0.0)
			})),
	)
}

pub(super) fn ready(s: &State) -> bool {
	!s.workspace.model_id.is_empty() && !s.closing && !s.switching && !s.composer_pending
}

fn has_content(s: &State) -> bool {
	!s.composer.text.trim().is_empty() || !s.attachments.is_empty()
}

fn submit_default(s: &mut State, tx: &mut Tx) {
	submit(s, tx, false);
}

/// `alternate` selects the delivery opposite the persisted follow-up preference
/// for this one send. It never changes the preference itself.
pub(super) fn submit(s: &mut State, _tx: &mut Tx, alternate: bool) {
	match build_send(s, alternate) {
		Ok(Some(wire)) => {
			s.composer_completion.clear();
			s.composer_pending = true;
			s.attachments.notice.clear();
			s.emit("send", wire.text, vec![
				DesktopAnswer { id: "attachments".to_owned(), value: wire.attachments },
				DesktopAnswer { id: "behavior".to_owned(), value: wire.behavior.to_owned() },
			]);
		},
		Ok(None) => {},
		Err(error) => s.attachments.note(format!("Cannot send: {error}")),
	}
}

/// The worker accepted or rejected the pending send. Acceptance is not the
/// prompt completing, so the draft only leaves after this command says it was
/// admitted.
pub(super) fn finish_send(s: &mut State, error: &str) {
	s.composer_pending = false;
	if error.trim().is_empty() {
		s.composer.replace_text("");
		s.attachments.clear();
		s.composer_completion.clear();
	} else {
		s.attachments.note(format!("Message not sent: {error}"));
	}
}

struct SendWire {
	text:        String,
	attachments: String,
	behavior:    &'static str,
}

fn build_send(s: &State, alternate: bool) -> Result<Option<SendWire>, String> {
	if s.composer_pending || !ready(s) || !has_content(s) {
		return Ok(None);
	}
	s.attachments.validate()?;
	Ok(Some(SendWire {
		text:        s.composer.text.trim().to_owned(),
		attachments: s.attachments.wire(),
		behavior:    delivery(s, alternate),
	}))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FollowUp {
	Queue,
	Steer,
}

impl FollowUp {
	fn from_preference(value: &str) -> Self {
		if value.trim().eq_ignore_ascii_case("steer") {
			Self::Steer
		} else {
			Self::Queue
		}
	}

	const fn opposite(self) -> Self {
		match self {
			Self::Queue => Self::Steer,
			Self::Steer => Self::Queue,
		}
	}

	const fn label(self) -> &'static str {
		match self {
			Self::Queue => "Queue",
			Self::Steer => "Steer",
		}
	}

	const fn wire(self) -> &'static str {
		match self {
			Self::Queue => "queue",
			Self::Steer => "steer",
		}
	}
}

fn delivery(s: &State, alternate: bool) -> &'static str {
	let configured = FollowUp::from_preference(&s.workspace.preferences.follow_up_behavior);
	let chosen = if alternate {
		configured.opposite()
	} else {
		configured
	};
	chosen.wire()
}

fn retry_available(s: &State) -> bool {
	ready(s)
		&& !s.busy
		&& s
			.rows
			.iter()
			.rev()
			.find(|r| matches!(r.kind.as_str(), "error" | "assistant" | "user"))
			.is_some_and(|r| r.kind == "error")
		&& s.status != "Nothing to retry."
}

fn retry(s: &mut State, _: &mut Tx) {
	if retry_available(s) {
		s.emit_simple("retry");
	}
}

fn can_stop(s: &State) -> bool {
	s.busy && !s.closing && !s.switching
}

fn stop(s: &mut State, _: &mut Tx) {
	if can_stop(s) {
		s.emit_simple("stop");
	}
}

fn prompt(s: &State, kit: &Kit) -> El {
	let w = &s.workspace;
	let starting = w.project_name.is_empty()
		&& w.project_path.is_empty()
		&& w.models.is_empty()
		&& w.model_id.is_empty();
	let placeholder = if s.composer_pending {
		"Sending…"
	} else if s.switching {
		"Switching sessions…"
	} else if starting {
		if s.status.starts_with("Startup failed") {
			"Session could not start"
		} else {
			"Starting…"
		}
	} else if !ready(s) {
		if w.models.is_empty() {
			"Connect a provider to send a message"
		} else {
			"Select a model to send"
		}
	} else {
		"Ask anything. / for commands, @ for files…"
	};
	let completion_open = s.composer_completion.is_open();
	let mut input = text_input(&s.composer, BODY.lh(20.0))
		.key("composer")
		.label_static("Prompt")
		.color(kit.c.text_base)
		.placeholder(placeholder, kit.c.text_muted)
		.caret(kit.c.text_base, kit.selection())
		.w_full()
		.wrap_anywhere()
		.dir(rune::Direction::Auto)
		.dir_by_paragraph()
		.read_only(s.composer_pending || s.switching)
		.on_edit(|s: &mut State| &mut s.composer)
		.on_input_paste(paste)
		.on_input_change(|s: &mut State, _| completion::sync(s))
		.on_input_selection(|s: &mut State, _| completion::selection(s))
		.on_input_key(|s: &mut State, event, tx| {
			if completion::key(s, event, tx) {
				return true;
			}
			let Some(alternate) = enter_mode(event) else {
				return false;
			};
			if !tx.key_repeat() {
				submit(s, tx, alternate);
			}
			true
		});
	if completion_open {
		input = input.expanded(true).controls(completion::LIST_KEY);
	}
	if let Some(active) = s.composer_completion.active_key() {
		input = input.active_descendant(active);
	}
	let input = auto_grow(input, 1, 7).px(16.0);
	let current_model = if !w.model_label.is_empty() {
		&w.model_label
	} else {
		&w.model_id
	};
	let model_label = if current_model.is_empty() {
		"Select model"
	} else {
		current_model
	};
	let mut model_content = row().min_w(0.0).shrink().center_y().gap(4.0);
	if !w.model_provider.is_empty() {
		model_content = model_content
			.child(
				text(w.model_provider.clone())
					.font(UI)
					.color(kit.c.text_faint)
					.truncate()
					.shrink()
					.min_w(0.0),
			)
			.child(text("/").font(UI).color(kit.c.text_faint));
	}
	model_content = model_content.child(
		text(model_label)
			.font(UI)
			.color(kit.c.text_muted)
			.truncate()
			.shrink()
			.min_w(0.0),
	);
	let model_title = if w.model_provider.is_empty() {
		format!("Model: {model_label}")
	} else {
		format!("Model: {} / {model_label}", w.model_provider)
	};
	let can_choose_model = !s.composer_pending && !s.closing && !s.switching && !starting;
	let remote = w.remote.is_some();
	let model = if remote && current_model.is_empty() && w.models.is_empty() {
		text("No remote model").font(UI).color(kit.c.text_muted)
	} else if can_choose_model && current_model.is_empty() && w.models.is_empty() {
		navigation::button(kit, Picker::Model.trigger())
			.h(28.0)
			.px(8.0)
			.gap(6.0)
			.label_static("Connect a provider")
			.child(
				icon(&icons::PROVIDERS, 14.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.child(text("Connect a provider").font(UI).color(kit.c.text_base))
			.on_press_tx(|s: &mut State, tx| {
				settings::show(s, settings::Page::Providers, Picker::Model.trigger(), tx)
			})
	} else {
		trigger(s, kit, Picker::Model, model_title, model_content, can_choose_model)
	};
	let attach = if remote {
		rune::el()
	} else {
		attach_button(s, kit)
	};
	let agent_mode = (w.plan_available || w.plan_active).then(|| {
		let label = if w.plan_active { "Plan" } else { "Build" };
		trigger(
			s,
			kit,
			Picker::AgentMode,
			format!("Agent mode: {label}"),
			text(label).font(UI).color(kit.c.text_base),
			ready(s) && !s.busy,
		)
	});
	let effort = (!w.efforts.is_empty()).then(|| {
		let effort = w.efforts.iter().find(|e| e.id == w.effort_id);
		let label = effort.map_or("Effort", |e| e.label.as_str());
		let title =
			effort.map_or_else(|| "Select effort".to_owned(), |e| format!("Effort: {}", e.label));
		trigger(s, kit, Picker::Effort, title, text(label).font(UI).color(kit.c.text_muted), ready(s))
	});
	let mut actions = row().center_y().gap(4.0);
	if s.busy {
		actions = actions.child(action_button(kit, "stop", "Stop", &icons::STOP, can_stop(s), stop));
		if has_content(s) || s.composer_pending {
			actions = actions.child(action_button(
				kit,
				"send",
				"Send",
				&icons::ARROW_UP,
				ready(s) && has_content(s),
				submit_default,
			));
		}
	} else {
		actions = actions.child(action_button(
			kit,
			"send",
			"Send",
			&icons::ARROW_UP,
			ready(s) && has_content(s),
			submit_default,
		));
	}
	let hint = delivery_hint(s, kit);
	let retry_button = (!remote && retry_available(s)).then(|| {
		let button = kit
			.interactive(
				row()
					.key("retry")
					.role("button")
					.label_static("Retry")
					.h(28.0)
					.px(8.0)
					.radius(6.0)
					.center_y()
					.focusable(true)
					.focus_ring(1.0, 1.0, kit.c.border_focus)
					.child(text("Retry").font(UI).color(kit.c.text_muted).a11y_hidden()),
			)
			.on_press_tx(retry);
		enter(button, retry)
	});
	let toolbar = if s.attachments.layout_width < COMPACT_FOOTER_WIDTH {
		let mut model_row = row().w_full().center_y().px(8.0).gap(4.0).child(model);
		model_row = model_row.child(spacer());
		if let Some(effort) = effort {
			model_row = model_row.child(effort);
		}
		let mut control_row = row().w_full().center_y().px(8.0).gap(4.0).child(attach);
		if let Some(agent_mode) = agent_mode {
			control_row = control_row.child(agent_mode);
		}
		control_row = control_row.child(spacer());
		if let Some(hint) = hint {
			control_row = control_row.child(hint);
		}
		if let Some(retry_button) = retry_button {
			control_row = control_row.child(retry_button);
		}
		control_row = control_row.child(actions);
		col()
			.key("composer-toolbar")
			.w_full()
			.gap(2.0)
			.child(model_row)
			.child(control_row)
	} else {
		let mut toolbar = row()
			.key("composer-toolbar")
			.w_full()
			.center_y()
			.px(8.0)
			.gap(4.0)
			.child(attach);
		if let Some(agent_mode) = agent_mode {
			toolbar = toolbar.child(agent_mode);
		}
		toolbar = toolbar.child(model);
		if let Some(effort) = effort {
			toolbar = toolbar.child(effort);
		}
		toolbar = toolbar.child(spacer());
		if let Some(hint) = hint {
			toolbar = toolbar.child(hint);
		}
		if let Some(retry_button) = retry_button {
			toolbar = toolbar.child(retry_button);
		}
		toolbar.child(actions)
	};

	let mut body: Vec<El> = Vec::new();
	if let Some(strip) = attachments_strip(s, kit) {
		body.push(strip);
	}
	if s.attachments.path_open {
		body.push(path_row(s, kit));
	}
	if s.attachments.drop_hover && !s.composer_pending {
		body.push(drop_hint(kit));
	}
	body.push(input);
	if s.composer_pending {
		body.push(pending_row(kit));
	}
	if !s.attachments.notice.is_empty() {
		body.push(notice_row(s, kit));
	}
	body.push(toolbar);
	let form = col()
		.key("composer-box")
		.role("form")
		.w_full()
		.min_h(88.0)
		.radius(10.0)
		.fill(style::composer_fill(kit))
		.pt(16.0)
		.pb(8.0)
		.gap(10.0)
		.children(body)
		.on_layout(|s: &mut State, [_, _, width, _]| {
			s.attachments.layout_width = width;
		})
		.on_drop_files(|s: &mut State, paths, tx| drop_paths(s, paths, tx))
		.on_drop_hover(|s: &mut State, over, _| {
			s.attachments.drop_hover = over && !s.composer_pending && s.workspace.remote.is_none();
		});
	let form = if s.attachments.drop_hover {
		form.outline(1.0, 0.0, kit.c.border_focus)
	} else {
		form
	};
	kit.elevate(form, &kit.elevation.raised)
}

fn action_button(
	kit: &Kit,
	key: &'static str,
	title: &'static str,
	glyph: &'static rune::Icon,
	enabled: bool,
	action: fn(&mut State, &mut Tx),
) -> El {
	IconButton::new(glyph)
		.variant(IconButtonVariant::Submit)
		.control_size(ControlSize::Large)
		.help(title)
		.disabled(!enabled)
		.on_press_tx(action)
		.build(kit)
		.key(key)
		.size(28.0, 28.0)
}

fn attach_button(s: &State, kit: &Kit) -> El {
	let enabled = !s.closing && !s.switching && !s.composer_pending;
	let button = IconButton::new(&icons::PLUS)
		.variant(IconButtonVariant::GhostMuted)
		.control_size(ControlSize::Regular)
		.label("Attach files")
		.help("Attach text files or images")
		.disabled(!enabled);
	let button = if enabled {
		button.on_press_tx(pick_attachment)
	} else {
		button
	};
	button.build(kit).key("composer-attach")
}

fn delivery_hint(s: &State, kit: &Kit) -> Option<El> {
	if !s.busy || s.composer_pending || !ready(s) || !has_content(s) {
		return None;
	}
	let configured = FollowUp::from_preference(&s.workspace.preferences.follow_up_behavior);
	let alternate = configured.opposite();
	let label = format!("Enter {}, Ctrl+Enter {}", configured.label(), alternate.label());
	let helper = format!(
		"Follow-up setting: {}. Enter sends with {}. Ctrl+Enter sends with {}. Click to send with \
		 {}.",
		configured.label(),
		configured.label(),
		alternate.label(),
		alternate.label()
	);
	let body = row()
		.shrink()
		.min_w(0.0)
		.gap(4.0)
		.center_y()
		.child(
			text(format!("Enter {}", configured.label()))
				.font(UI)
				.color(kit.c.text_muted)
				.truncate()
				.shrink()
				.min_w(0.0),
		)
		.child(text("·").font(UI).color(kit.c.text_muted))
		.child(
			text(format!("Ctrl+Enter {}", alternate.label()))
				.font(UI)
				.color(kit.c.text_base)
				.truncate()
				.shrink()
				.min_w(0.0),
		);
	let button = row()
		.key("composer-delivery")
		.role("button")
		.label(label)
		.help(helper)
		.h(24.0)
		.px(6.0)
		.radius(4.0)
		.focusable(true)
		.focus_ring(1.0, 1.0, kit.c.border_focus)
		.shrink()
		.min_w(0.0)
		.child(body.a11y_hidden());
	let send_alternate = |s: &mut State, tx: &mut Tx| submit(s, tx, true);
	Some(enter(kit.interactive(button).on_press_tx(send_alternate), send_alternate))
}

fn attachments_strip(s: &State, kit: &Kit) -> Option<El> {
	if s.attachments.items.is_empty() {
		return None;
	}
	let pending = s.composer_pending;
	let mut strip = row()
		.key("composer-attachments")
		.role("group")
		.label("Attachments")
		.w_full()
		.flex_wrap()
		.gap(6.0);
	for (index, item) in s.attachments.items.iter().enumerate() {
		strip = strip.child(chip(index, item, kit, pending));
	}
	Some(strip)
}

fn chip(index: usize, item: &Attachment, kit: &Kit, pending: bool) -> El {
	let remove_path = item.path.clone();
	let name = item.name.clone();
	let remove = IconButton::new(&icons::CLOSE)
		.variant(IconButtonVariant::GhostMuted)
		.control_size(ControlSize::Small)
		.label(format!("Remove {name}"))
		.help(format!("Remove {name}"))
		.disabled(pending)
		.on_press_tx(move |s: &mut State, _| s.attachments.remove_path(&remove_path))
		.build(kit)
		.key(format!("attachment-remove-{index}"));
	let fill = if kit.dark {
		kit.c.layer_02
	} else {
		kit.c.layer_01
	};
	row()
		.key(format!("attachment-{index}"))
		.role("group")
		.label(format!("Attachment: {name}"))
		.h(28.0)
		.px(8.0)
		.gap(6.0)
		.center_y()
		.radius(6.0)
		.fill(fill)
		.border(1.0, kit.c.border_base)
		.opacity(if pending { 0.65 } else { 1.0 })
		.child(
			icon(item.kind.icon(), 14.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(
			text(name)
				.font(UI)
				.color(kit.c.text_muted)
				.truncate()
				.max_w(180.0)
				.a11y_hidden(),
		)
		.child(remove)
}

fn path_row(s: &State, kit: &Kit) -> El {
	let input = text_input(&s.attachments.path, UI.lh(18.0))
		.key("composer-attachment-path")
		.label_static("Attachment path")
		.placeholder("Absolute path to a text file or image", kit.c.text_muted)
		.color(kit.c.text_base)
		.caret(kit.c.text_base, kit.selection())
		.single_line()
		.read_only(s.composer_pending)
		.w_full()
		.min_w(0.0)
		.h(28.0)
		.px(10.0)
		.dir(rune::Direction::Auto)
		.on_edit(|s: &mut State| &mut s.attachments.path)
		.on_input_key(|s: &mut State, event, tx| {
			if event.key == Key::Enter && event.mods == Mods::default() {
				if !tx.key_repeat() {
					attach_typed(s, tx);
				}
				return true;
			}
			if event.key == Key::Escape && event.mods == Mods::default() {
				s.attachments.path_open = false;
				tx.focus("composer", tx.by_keys());
				return true;
			}
			false
		});
	let attach = IconButton::new(&icons::CHECK)
		.variant(IconButtonVariant::GhostMuted)
		.control_size(ControlSize::Small)
		.label("Attach path")
		.help("Attach the typed absolute path")
		.disabled(s.composer_pending)
		.on_press_tx(|s: &mut State, tx: &mut Tx| attach_typed(s, tx))
		.build(kit)
		.key("composer-attachment-confirm");
	let close = IconButton::new(&icons::CLOSE)
		.variant(IconButtonVariant::GhostMuted)
		.control_size(ControlSize::Small)
		.label("Close path entry")
		.help("Close path entry")
		.on_press_tx(|s: &mut State, tx: &mut Tx| {
			s.attachments.path_open = false;
			tx.focus("composer", tx.by_keys());
		})
		.build(kit)
		.key("composer-attachment-path-close");
	row()
		.key("composer-attachment-path-row")
		.w_full()
		.gap(6.0)
		.center_y()
		.child(input)
		.child(attach)
		.child(close)
}

fn drop_hint(kit: &Kit) -> El {
	row()
		.key("composer-drop-hint")
		.role("status")
		.w_full()
		.px(10.0)
		.gap(6.0)
		.center_y()
		.child(
			icon(&icons::PLUS, 14.0)
				.color(kit.c.text_muted)
				.a11y_hidden(),
		)
		.child(
			text("Drop files to attach")
				.font(UI)
				.color(kit.c.text_muted),
		)
}

fn pending_row(kit: &Kit) -> El {
	row()
		.key("composer-pending")
		.role("status")
		.w_full()
		.px(10.0)
		.center_y()
		.child(text("Sending message…").font(UI).color(kit.c.text_muted))
}

fn notice_row(s: &State, kit: &Kit) -> El {
	row()
		.key("composer-notice")
		.role("status")
		.w_full()
		.px(10.0)
		.gap(6.0)
		.items_start()
		.child(
			icon(&icons::WARNING, 14.0)
				.color(kit.c.warning.icon)
				.a11y_hidden(),
		)
		.child(
			text(s.attachments.notice.clone())
				.font(UI)
				.color(kit.c.text_base)
				.wrap()
				.shrink()
				.min_w(0.0),
		)
}

fn paste(s: &mut State, content: &ClipboardContent, _tx: &mut Tx) -> bool {
	if s.composer_pending {
		s.attachments
			.note("Wait for the current message to send before attaching files.");
		return false;
	}
	if !content.files().is_empty() {
		let (_, error) = s.attachments.add_paths(content.files());
		if let Some(error) = error {
			s.attachments.note(error);
		}
		// A file list with no text is consumed; a real text paste still lands in
		// the field.
		return content.text().is_empty();
	}
	if content.text().trim().is_empty()
		&& let Some(image) = content.image()
	{
		if let Err(error) = s.attachments.add_clipboard_image(image) {
			s.attachments.note(error);
		}
		return true;
	}
	false
}

fn pick_attachment(s: &mut State, tx: &mut Tx) {
	if s.closing || s.switching {
		return;
	}
	s.composer_completion.clear();
	if s.composer_pending {
		s.attachments
			.note("Wait for the current message to send before attaching files.");
		return;
	}
	let scope = s.timeline_scope;
	let options = rune::FileDialogOptions { title: "Attach files".into(), ..Default::default() };
	tx.open_files(options, move |s: &mut State, result, tx| {
		if s.closing || s.switching || s.timeline_scope != scope {
			return;
		}
		if s.composer_pending {
			s.attachments
				.note("Wait for the current message to send before attaching files.");
			return;
		}
		match result {
			Ok(Some(paths)) => {
				let (_, error) = s.attachments.add_paths(&paths);
				s.attachments.path_open = false;
				if let Some(error) = error {
					s.attachments.note(error);
				}
				tx.focus_when_shown("composer", tx.by_keys());
			},
			Ok(None) => {},
			Err(error) => {
				s.attachments.path_open = true;
				s.attachments.note(format!(
					"File picker unavailable: {error}. Paste or type an absolute path below."
				));
				tx.focus_when_shown("composer-attachment-path", tx.by_keys());
			},
		}
	});
}

fn attach_typed(s: &mut State, tx: &mut Tx) {
	if s.composer_pending {
		s.attachments
			.note("Wait for the current message to send before attaching files.");
		return;
	}
	let path = s.attachments.path.text.trim().to_owned();
	if path.is_empty() {
		s.attachments.note("Enter an absolute path to attach.");
		tx.focus("composer-attachment-path", true);
		return;
	}
	match s.attachments.add_path(Path::new(&path)) {
		Ok(()) => {
			s.attachments.path.replace_text("");
			s.attachments.path_open = false;
			tx.focus_when_shown("composer", tx.by_keys());
		},
		Err(error) => {
			s.attachments.note(error);
			tx.focus("composer-attachment-path", true);
		},
	}
}

fn drop_paths(s: &mut State, paths: &[PathBuf], tx: &mut Tx) {
	s.attachments.drop_hover = false;
	if s.workspace.remote.is_some() {
		s.attachments
			.note("Local attachments are not available in SSH chats.");
		return;
	}
	if s.composer_pending {
		s.attachments
			.note("Wait for the current message to send before attaching files.");
		return;
	}
	let (added, error) = s.attachments.add_paths(paths);
	if let Some(error) = error {
		s.attachments.note(error);
	}
	if added > 0 {
		tx.focus_when_shown("composer", tx.by_keys());
	}
}

fn enter_mode(event: &rune::KeyEvent) -> Option<bool> {
	if event.key != Key::Enter {
		return None;
	}
	if event.mods == Mods::default() {
		Some(false)
	} else if is_ctrl_enter(event.mods) {
		Some(true)
	} else {
		None
	}
}

fn is_ctrl_enter(mods: Mods) -> bool {
	mods.ctrl && !mods.shift && !mods.alt && !mods.logo
}

fn inspect(path: &Path) -> Result<(u64, Kind), String> {
	let metadata = fs::metadata(path).map_err(|error| metadata_error(path, &error))?;
	if !metadata.is_file() {
		return Err(format!("{} is not a regular file.", file_name(path)));
	}
	if metadata.len() > MAX_FILE_BYTES {
		return Err(format!("{} is larger than {}.", file_name(path), byte_label(MAX_FILE_BYTES)));
	}
	let file = File::open(path).map_err(|error| metadata_error(path, &error))?;
	let mut head = Vec::with_capacity(SNIFF_BYTES);
	file
		.take(SNIFF_BYTES as u64)
		.read_to_end(&mut head)
		.map_err(|error| metadata_error(path, &error))?;
	let extension = path
		.extension()
		.and_then(|extension| extension.to_str())
		.map(str::to_ascii_lowercase);
	let magic = image_magic(&head);
	if let Some(extension) = extension.as_deref() {
		if let Some(expected) = image_extension(extension) {
			if magic != Some(expected) {
				return Err(format!(
					"{} does not contain a valid {} image.",
					file_name(path),
					expected.to_ascii_uppercase()
				));
			}
			return Ok((metadata.len(), Kind::Image));
		}
		if is_image_extension(extension) && magic.is_none() {
			return Err(format!(
				"{} is not a supported image. Attach PNG, JPEG, GIF, WebP, or a text file.",
				file_name(path)
			));
		}
	}
	if magic.is_some() {
		return Ok((metadata.len(), Kind::Image));
	}
	if is_binary(&head) {
		return Err(format!("{} is binary. Attach an image or a text file.", file_name(path)));
	}
	Ok((metadata.len(), Kind::File))
}

fn image_magic(head: &[u8]) -> Option<&'static str> {
	if head.starts_with(b"\x89PNG\r\n\x1a\n") {
		Some("png")
	} else if head.starts_with(&[0xff, 0xd8, 0xff]) {
		Some("jpeg")
	} else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
		Some("gif")
	} else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
		Some("webp")
	} else {
		None
	}
}

fn image_extension(extension: &str) -> Option<&'static str> {
	match extension {
		"png" => Some("png"),
		"jpg" | "jpeg" => Some("jpeg"),
		"gif" => Some("gif"),
		"webp" => Some("webp"),
		_ => None,
	}
}

fn is_image_extension(extension: &str) -> bool {
	matches!(
		extension,
		"png"
			| "jpg"
			| "jpeg"
			| "gif"
			| "webp"
			| "bmp"
			| "tif"
			| "tiff"
			| "avif"
			| "heic"
			| "heif"
			| "ico"
			| "jxl"
	)
}

fn is_binary(head: &[u8]) -> bool {
	if head.is_empty() {
		return false;
	}
	if head.contains(&0) {
		return true;
	}
	let control = head
		.iter()
		.filter(|&&byte| byte < 9 || (13 < byte && byte < 32))
		.count();
	control as f32 / head.len() as f32 > 0.3
}

fn metadata_error(path: &Path, error: &std::io::Error) -> String {
	let name = file_name(path);
	match error.kind() {
		std::io::ErrorKind::NotFound => {
			format!("{name} was not found. Check the path and try again.")
		},
		std::io::ErrorKind::PermissionDenied => {
			format!("{name} cannot be read. Check its permissions.")
		},
		_ => format!("{name} cannot be attached: {error}."),
	}
}

fn file_name(path: &Path) -> String {
	path
		.file_name()
		.filter(|name| !name.is_empty())
		.map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

fn byte_label(bytes: u64) -> String {
	const MB: u64 = 1024 * 1024;
	if bytes.is_multiple_of(MB) {
		format!("{} MB", bytes / MB)
	} else {
		format!("{bytes} bytes")
	}
}

fn trigger(s: &State, kit: &Kit, picker: Picker, label: String, content: El, enabled: bool) -> El {
	let is_open = s.picker == Some(picker);
	let model_help = (picker == Picker::Model).then(|| label.clone());
	let button = row()
		.key(picker.trigger())
		.role("button")
		.label(label)
		.expanded(is_open)
		.h(28.0)
		.px(8.0)
		.gap(4.0)
		.center_y()
		.radius(6.0)
		.child(content.a11y_hidden())
		.child(
			icon(&icons::CHEVRON_DOWN, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		);
	let button = if let Some(help) = model_help {
		button.min_w(0.0).shrink().help(help)
	} else {
		button
	};
	if enabled {
		let open = move |s: &mut State, tx: &mut Tx| {
			s.composer_completion.clear();
			picker::open(s, picker, tx);
		};
		enter(
			kit.interactive(
				button
					.focusable(true)
					.focus_ring(1.0, 1.0, kit.c.border_focus),
			)
			.on_press_tx(open),
			open,
		)
	} else {
		button.disabled(true).opacity(0.6)
	}
}

fn enter(el: El, action: impl Fn(&mut State, &mut Tx) + 'static) -> El {
	el.on_key(move |s: &mut State, event, tx| {
		if event.key != Key::Enter || event.mods != Mods::default() {
			return false;
		}
		if !tx.key_repeat() {
			action(s, tx);
		}
		true
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	struct Fixture(tempfile::TempDir);

	impl Fixture {
		fn new() -> Self {
			Self(tempfile::tempdir().unwrap())
		}

		fn path(&self) -> &Path {
			self.0.path()
		}

		fn file(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
			let path = self.path().join(name);
			fs::write(&path, bytes).unwrap();
			path
		}
	}

	#[test]
	fn text_and_images_are_classified_from_content_and_extension() {
		let dir = Fixture::new();
		let text = dir.file("notes.txt", "plain text\n");
		let image = dir.file("pixel.png", b"\x89PNG\r\n\x1a\n");
		let mut attachments = Attachments::default();
		attachments.add_path(&text).unwrap();
		attachments.add_path(&image).unwrap();
		assert_eq!(attachments.items[0].kind, Kind::File);
		assert_eq!(attachments.items[1].kind, Kind::Image);
		let wire: serde_json::Value = serde_json::from_str(&attachments.wire()).unwrap();
		assert_eq!(wire[0]["kind"].as_str(), Some("file"));
		assert_eq!(wire[1]["kind"].as_str(), Some("image"));
		assert_eq!(wire[1]["name"].as_str(), Some("pixel.png"));
	}

	#[test]
	fn a_rejected_path_leaves_the_typed_draft_untouched() {
		let dir = Fixture::new();
		let mut state = State::default();
		state.composer.replace_text("keep this");
		let missing = dir.path().join("missing.txt");
		let (added, error) = state.attachments.add_paths(&[missing]);
		assert_eq!(added, 0);
		assert!(error.is_some_and(|message| message.contains("was not found")));
		assert_eq!(state.composer.text, "keep this");
		assert!(state.attachments.is_empty());
	}

	#[test]
	fn a_file_picker_started_in_one_session_cannot_attach_to_the_next() {
		use rune::{Env, Runtime};

		use crate::{Command, DesktopWorkspace};

		let fixture = Fixture::new();
		let file = fixture.file("notes.txt", "attachment");
		let mut rt =
			Runtime::new(State::default(), super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let open_picker = |rt: &mut Runtime<State>| {
			let (x, y) = rt.find("composer-attach").expect("Attach files button");
			rt.pointer_down(x, y);
			rt.pointer_up(x, y);
			rt.frame(0.0);
		};
		open_picker(&mut rt);
		rt.update(|s, _| {
			s.apply(Command::Workspace(Box::new(DesktopWorkspace {
				active_session_id: "different-session".to_owned(),
				session_switched: true,
				..DesktopWorkspace::default()
			})));
		});
		rt.resolve_file_dialog_files(Some(vec![file.clone()]))
			.unwrap();
		rt.frame(0.0);
		assert!(rt.state.attachments.is_empty());

		open_picker(&mut rt);
		rt.resolve_file_dialog_files(Some(vec![file.clone()]))
			.unwrap();
		rt.frame(0.0);
		assert_eq!(rt.state.attachments.items[0].path, file);
	}

	#[test]
	fn an_image_extension_without_image_bytes_is_refused() {
		let dir = Fixture::new();
		let fake = dir.file("fake.png", "not an image");
		let mut attachments = Attachments::default();
		assert!(
			attachments
				.add_path(&fake)
				.unwrap_err()
				.contains("valid PNG")
		);
	}

	#[test]
	fn oversized_directories_and_binary_files_are_refused() {
		let dir = Fixture::new();
		let mut attachments = Attachments::default();
		assert!(
			attachments
				.add_path(dir.path())
				.unwrap_err()
				.contains("not a regular file")
		);

		let large = dir.path().join("large.txt");
		fs::write(&large, "").unwrap();
		File::options()
			.write(true)
			.open(&large)
			.unwrap()
			.set_len(MAX_FILE_BYTES + 1)
			.unwrap();
		assert!(
			attachments
				.add_path(&large)
				.unwrap_err()
				.contains("larger than")
		);

		let binary = dir.file("blob.bin", [0_u8, 1, 2, 3]);
		assert!(
			attachments
				.add_path(&binary)
				.unwrap_err()
				.contains("binary")
		);
	}

	#[test]
	fn a_pasted_image_lives_in_a_private_tempfile_until_its_chip_goes() {
		let image = ClipboardImage::from_rgba(1, 1, &[0, 0, 0, 255]).unwrap();
		let mut attachments = Attachments::default();
		attachments.add_clipboard_image(&image).unwrap();
		let path = attachments.items[0].path.clone();
		assert!(path.exists());
		assert!(attachments.wire().contains("\"temporary\":true"));
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
			assert_eq!(mode, 0o600, "a pasted image must stay private");
		}
		attachments.remove_path(&path);
		assert!(!path.exists(), "removing the chip deletes the private copy");
	}

	#[test]
	fn total_attachment_bytes_are_capped() {
		let dir = Fixture::new();
		let mut attachments = Attachments::default();
		let header = [b'a'; SNIFF_BYTES];
		for index in 0..3 {
			let path = dir.path().join(format!("part-{index}.txt"));
			let mut file = File::create_new(&path).unwrap();
			file.write_all(&header).unwrap();
			file.set_len(15 * 1024 * 1024).unwrap();
			drop(file);
			let result = attachments.add_path(&path);
			if index == 2 {
				assert!(result.unwrap_err().contains("in total"));
			} else {
				result.unwrap();
			}
		}
	}

	#[test]
	fn duplicate_paths_and_the_count_cap_are_refused() {
		let dir = Fixture::new();
		let mut attachments = Attachments::default();
		for index in 0..MAX_ATTACHMENTS {
			attachments
				.add_path(&dir.file(&format!("note-{index}.txt"), "text"))
				.unwrap();
		}
		let duplicate = attachments.items[0].path.clone();
		assert!(
			attachments
				.add_path(&duplicate)
				.unwrap_err()
				.contains("already attached")
		);
		let extra = dir.file("extra.txt", "text");
		assert!(
			attachments
				.add_path(&extra)
				.unwrap_err()
				.contains(&format!("up to {MAX_ATTACHMENTS}"))
		);
	}

	#[test]
	fn a_narrow_composer_keeps_every_footer_control_inside_its_box() {
		use rune::{Env, Runtime};

		let mut state = State::default();
		state.workspace.model_id = "model".to_owned();
		state.workspace.model_label = "A model with a deliberately long display name".to_owned();
		state.workspace.model_provider = "Provider With A Long Name".to_owned();
		state.workspace.plan_available = true;
		state.workspace.efforts =
			vec![crate::DesktopChoice { id: "high".to_owned(), label: "High effort".to_owned() }];
		state.workspace.effort_id = "high".to_owned();
		state.composer.replace_text("ready");
		let mut rt = Runtime::new(state, super::super::view, (520.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.frame(0.0);
		let [box_x, _, box_w, _] = rt.presented("composer-box").expect("composer").0;
		for key in
			["composer-attach", "composer-agent-mode", "composer-model", "composer-effort", "send"]
		{
			let [x, _, width, _] = rt.presented(key).unwrap_or_else(|| panic!("{key}")).0;
			assert!(x >= box_x - 0.5, "{key} starts outside the composer");
			assert!(x + width <= box_x + box_w + 0.5, "{key} ends outside the composer");
		}
	}

	#[test]
	fn a_long_model_name_does_not_squeeze_the_effort_label() {
		use rune::{Env, Runtime};

		let mut state = State::default();
		state.workspace.model_id = "model".into();
		state.workspace.model_label = "Compact".into();
		state.workspace.model_provider = "Provider".into();
		state.workspace.plan_available = true;
		state.workspace.efforts =
			vec![crate::DesktopChoice { id: "medium".into(), label: "Medium".into() }];
		state.workspace.effort_id = "medium".into();
		let mut rt = Runtime::new(state, super::super::view, (720.0, 630.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.frame(0.0);
		let effort_width = rt.presented("composer-effort").expect("effort selector").0[2];
		rt.update(|s, _| {
			s.workspace.model_label = "A deliberately long model name ".repeat(6);
			s.workspace.model_provider = "A deliberately long provider name ".repeat(4);
		});
		rt.frame(0.0);
		let resized_width = rt.presented("composer-effort").expect("effort selector").0[2];
		assert!((effort_width - resized_width).abs() < 0.5, "only the model should truncate");
	}

	#[test]
	fn an_attachment_alone_is_a_valid_send() {
		let dir = Fixture::new();
		let path = dir.file("note.txt", "text");
		let mut state = State::default();
		state.workspace.model_id = "model".into();
		state.attachments.add_path(&path).unwrap();
		let wire = build_send(&state, false).unwrap().unwrap();
		assert_eq!(wire.text, "");
		assert_eq!(wire.behavior, "queue");
		let attachments: serde_json::Value = serde_json::from_str(&wire.attachments).unwrap();
		assert_eq!(attachments[0]["path"].as_str(), path.to_str());
		assert_eq!(attachments[0]["kind"].as_str(), Some("file"));
	}

	#[test]
	fn a_file_removed_after_attach_blocks_the_send() {
		let dir = Fixture::new();
		let path = dir.file("gone.txt", "text");
		let mut state = State::default();
		state.workspace.model_id = "model".into();
		state.composer.replace_text("use it");
		state.attachments.add_path(&path).unwrap();
		fs::remove_file(&path).unwrap();
		let error = build_send(&state, false)
			.err()
			.expect("missing attachment is rejected");
		assert!(error.contains("was not found"));
		assert!(!state.composer_pending);
		assert_eq!(state.composer.text, "use it");
		assert_eq!(state.attachments.items.len(), 1);
	}

	#[test]
	fn acceptance_clears_the_draft_and_failure_keeps_it() {
		let dir = Fixture::new();
		let path = dir.file("note.txt", "text");
		let mut state = State::default();
		state.composer.replace_text("draft");
		state.attachments.add_path(&path).unwrap();
		state.composer_pending = true;
		finish_send(&mut state, "network down");
		assert!(!state.composer_pending);
		assert_eq!(state.composer.text, "draft");
		assert_eq!(state.attachments.items.len(), 1);
		assert!(state.attachments.notice.contains("network down"));

		state.composer_pending = true;
		finish_send(&mut state, "");
		assert!(!state.composer_pending);
		assert!(state.composer.text.is_empty());
		assert!(state.attachments.is_empty());
		assert!(state.attachments.notice.is_empty());
	}

	#[test]
	fn the_persisted_preference_chooses_the_default_delivery() {
		let mut state = State::default();
		state.workspace.preferences.follow_up_behavior = "queue".into();
		assert_eq!(delivery(&state, false), "queue");
		assert_eq!(delivery(&state, true), "steer");
		state.workspace.preferences.follow_up_behavior = "steer".into();
		assert_eq!(delivery(&state, false), "steer");
		assert_eq!(delivery(&state, true), "queue");
		state.workspace.preferences.follow_up_behavior.clear();
		assert_eq!(delivery(&state, false), "queue");
	}

	#[test]
	fn enter_selects_the_configured_delivery_and_ctrl_enter_the_other() {
		let plain = rune::KeyEvent { key: Key::Enter, mods: Mods::default() };
		assert_eq!(enter_mode(&plain), Some(false));
		let ctrl = rune::KeyEvent {
			key:  Key::Enter,
			mods: Mods { ctrl: true, cmd: true, ..Mods::default() },
		};
		assert_eq!(enter_mode(&ctrl), Some(true));
		let shift = rune::KeyEvent {
			key:  Key::Enter,
			mods: Mods { ctrl: true, shift: true, cmd: true, ..Mods::default() },
		};
		assert_eq!(enter_mode(&shift), None);
		let command = rune::KeyEvent {
			key:  Key::Enter,
			mods: Mods { cmd: true, logo: true, ..Mods::default() },
		};
		assert_eq!(enter_mode(&command), None);
	}
}
