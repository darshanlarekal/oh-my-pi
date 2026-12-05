//! The native workspace. The worker publishes snapshots and receives user
//! gestures; routes, overlays and editor drafts stay in the window.

mod automations;
mod browser;
mod commands;
mod completion;
mod composer;
mod context;
mod dialogs;
mod extensions;
mod home;
mod navigation;
mod picker;
mod search;
mod settings;
mod settings_window;
mod side_questions;
mod style;
mod tabs;
mod terminal;
mod timeline;
mod workspace;

use std::mem;

use napi::threadsafe_function::ThreadsafeFunctionCallMode;
use rune::{
	AppSpec, Chord, ChordKey, ChordMod, ColorScheme, Cx, El, Key, KeyEvent, MagnifyEvent, TextEdit,
	Tx, col, row,
};
use rune_kit::Kit;
use serde_json::json;

use crate::{
	BrowserFrame, Command, DesktopAction, DesktopAnswer, DesktopChatPreview, DesktopContextUsage,
	DesktopDialog, DesktopField, DesktopPairing, DesktopProviderLogin, DesktopRow, DesktopServer,
	DesktopTab, DesktopWorkspace, DesktopWorktrees, Emitter,
};

const PANEL_INSET: f32 = 8.0;
const NARROW_W: f32 = 768.0;
pub(crate) const TITLEBAR_H: f32 = style::TITLEBAR_H;
const JUMP_TO_MESSAGE: Chord = Chord::new(ChordKey::Char('g'))
	.with(ChordMod::Primary)
	.with(ChordMod::Alt);
const NEXT_CHAT_TAB: Chord = Chord::new(ChordKey::Tab).with(ChordMod::Ctrl);
const PREVIOUS_CHAT_TAB: Chord = NEXT_CHAT_TAB.with(ChordMod::Shift);
const REOPEN_CLOSED_CHAT: Chord = Chord::new(ChordKey::Char('t'))
	.with(ChordMod::Primary)
	.with(ChordMod::Shift);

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

struct ChatPreview {
	snapshot: Box<DesktopChatPreview>,
	reading:  timeline::Reading,
}

/// Window state. The first block is the worker-facing snapshot; the rest is
/// local interaction state the worker never sees.
pub(crate) struct State {
	workspace:             DesktopWorkspace,
	pub(crate) tabs:       Vec<DesktopTab>,
	closed_tabs:           Vec<DesktopTab>,
	drafts:                tabs::Drafts,
	pub(crate) rows:       Vec<DesktopRow>,
	row_revisions:         Vec<u64>,
	row_keys_version:      u64,
	timeline_scope:        u64,
	reading:               timeline::Reading,
	pub(crate) busy:       bool,
	pub(crate) dialog:     Option<DesktopDialog>,
	pub(crate) status:     String,
	pub(crate) emitter:    Emitter,
	composer:              TextEdit,
	composer_completion:   completion::Completion,
	attachments:           composer::Attachments,
	composer_pending:      bool,
	picker:                Option<composer::Picker>,
	picker_query:          TextEdit,
	picker_index:          usize,
	picker_reveal:         bool,
	editors:               Vec<FieldEdit>,
	dialog_id:             String,
	dialog_error:          String,
	navigation:            navigation::Navigation,
	automations:           Option<automations::Screen>,
	settings:              Option<settings::Screen>,
	settings_detached:     bool,
	settings_window:       Option<rune::WindowHandle>,
	settings_status:       String,
	provider_login:        Option<DesktopProviderLogin>,
	settings_return_focus: &'static str,
	palette:               Option<commands::Palette>,
	prompt_request:        u64,
	pending_prompt_scroll: Option<String>,
	highlighted_prompt:    Option<String>,
	find:                  search::Find,
	workspace_panel:       workspace::Pane,
	context_usage:         DesktopContextUsage,
	context_panel:         context::Panel,
	context_refresh:       bool,
	side_questions:        side_questions::Pane,
	extensions:            extensions::Menu,
	browser:               browser::Panel,
	pairing:               DesktopPairing,
	pairing_copy:          Option<rune::SecretCopy>,
	worktrees:             DesktopWorktrees,
	server:                DesktopServer,
	settings_refresh:      bool,
	terminal:              terminal::TerminalPane,
	pane_refresh:          bool,
	focused:               bool,
	pinch_zoom:            Option<f32>,
	zoom_override:         Option<u32>,
	switching:             bool,
	resume_cancelable:     bool,
	chat_preview:          Option<ChatPreview>,
	pending_scheme:        Option<ColorScheme>,
	workspace_seen:        bool,
	pending_focus:         Option<&'static str>,
	closing:               bool,
}

impl Default for State {
	fn default() -> Self {
		State {
			workspace:             DesktopWorkspace::default(),
			tabs:                  Vec::new(),
			closed_tabs:           Vec::new(),
			drafts:                tabs::Drafts::default(),
			rows:                  Vec::new(),
			row_revisions:         Vec::new(),
			row_keys_version:      0,
			timeline_scope:        0,
			reading:               timeline::Reading::default(),
			busy:                  false,
			dialog:                None,
			status:                String::new(),
			emitter:               Emitter::default(),
			composer:              TextEdit::new(""),
			composer_completion:   completion::Completion::default(),
			attachments:           composer::Attachments::default(),
			composer_pending:      false,
			picker:                None,
			picker_query:          TextEdit::new(""),
			picker_index:          0,
			picker_reveal:         false,
			editors:               Vec::new(),
			dialog_id:             String::new(),
			dialog_error:          String::new(),
			navigation:            navigation::Navigation::default(),
			automations:           None,
			settings:              None,
			settings_detached:     false,
			settings_window:       None,
			settings_status:       String::new(),
			provider_login:        None,
			settings_return_focus: "composer",
			palette:               None,
			prompt_request:        0,
			pending_prompt_scroll: None,
			highlighted_prompt:    None,
			find:                  search::Find::default(),
			workspace_panel:       workspace::Pane::default(),
			context_usage:         DesktopContextUsage::default(),
			context_panel:         context::Panel::default(),
			context_refresh:       false,
			side_questions:        side_questions::Pane::default(),
			extensions:            extensions::Menu::default(),
			browser:               browser::Panel::default(),
			pairing:               DesktopPairing::default(),
			pairing_copy:          None,
			worktrees:             DesktopWorktrees::default(),
			server:                DesktopServer::default(),
			settings_refresh:      false,
			terminal:              terminal::TerminalPane::default(),
			pane_refresh:          false,
			focused:               true,
			pinch_zoom:            None,
			zoom_override:         None,
			switching:             false,
			resume_cancelable:     false,
			chat_preview:          None,
			pending_scheme:        None,
			workspace_seen:        false,
			pending_focus:         Some("composer"),
			closing:               false,
		}
	}
}

impl State {
	pub(crate) fn apply_update(&mut self, command: Command, tx: &mut Tx) {
		match command {
			Command::Close => tx.quit(),
			Command::RequestClose => self.request_close(),
			cut @ (Command::ActiveChat(_) | Command::ChatPreview(_) | Command::Switching(false)) => {
				let restore = matches!(cut, Command::ActiveChat(_))
					|| (matches!(cut, Command::Switching(false)) && self.chat_preview.is_some());
				tx.instant();
				self.apply(cut);
				if restore {
					timeline::restore_reading_place(self, tx);
				}
			},
			other => self.apply(other),
		}
	}

	pub(crate) fn apply(&mut self, command: Command) {
		let focused_layout = self.composer.focused.then(|| self.is_draft());
		match command {
			Command::Workspace(mut workspace) => {
				let directory_changed = self.workspace.project_path != workspace.project_path;
				let session_switched = workspace.session_switched;
				let tab_navigated = self.workspace_seen
					&& matches!(
						(self.workspace.tab_id.as_deref(), workspace.tab_id.as_deref()),
						(Some(previous), Some(next)) if previous != next
					);
				let next_tab = workspace.tab_id.clone();
				let context_changed = self.workspace.model_id != workspace.model_id
					|| self.workspace.title != workspace.title;
				if self.workspace.preferences.zoom_percent != workspace.preferences.zoom_percent {
					self.pinch_zoom = None;
					self.zoom_override = None;
				}
				if !workspace.preferences.pinch_to_zoom {
					self.pinch_zoom = None;
				}
				if tab_navigated {
					tabs::stash(self);
					self.dialog = None;
					self.dialog_error.clear();
					self.rows.clear();
					self.row_revisions.clear();
					self.row_keys_version = self.row_keys_version.wrapping_add(1);
					self.busy = false;
					self.find = search::Find::default();
					self.composer_completion.clear();
				} else if session_switched {
					tabs::discard(self);
					self.find = search::Find::default();
				}
				if !self.workspace_seen
					&& workspace.start_on_home
					&& self.dialog.is_none()
					&& !self.settings_detached
				{
					self.navigation.home = true;
					self.pending_focus = Some(home::SEARCH);
				}
				if self.workspace.preferences.color_scheme != workspace.preferences.color_scheme {
					self.pending_scheme = Some(color_scheme(&workspace.preferences.color_scheme));
				}
				if !workspace.opened_project.is_empty() {
					browser::hide(self);
					// A project opened from the detached Settings window must reveal
					// its workspace in the main window, not dismiss the page the
					// user is on.
					if !self.settings_detached {
						self.dismiss_settings();
					}
					self
						.navigation
						.project_opened(mem::take(&mut workspace.opened_project));
					if self.dialog.is_some() {
						self.navigation.reveal_session();
					} else if !self.settings_detached {
						self.pending_focus = Some(home::SEARCH);
					}
				}
				self.workspace_seen = true;
				if (directory_changed || session_switched) && !tab_navigated {
					terminal::project_changed(self);
				}
				let active_model = if tab_navigated || directory_changed || session_switched {
					self.picker = None;
					None
				} else if self.picker.is_some_and(composer::Picker::is_model)
					&& self.workspace.models != workspace.models
				{
					picker::active_model(self).map(str::to_owned)
				} else {
					None
				};
				self
					.navigation
					.update_session_order(&self.workspace.sessions, &workspace.sessions);
				self.workspace = *workspace;
				if let Some(id) = active_model {
					picker::keep_active_model(self, &id);
				}
				if tab_navigated && let Some(id) = next_tab {
					tabs::restore(self, &id);
					tabs::prune(self);
				}
				if tab_navigated || directory_changed || session_switched {
					settings::cancel_provider_login(self);
					commands::discard(self);
					self.pending_prompt_scroll = None;
					self.highlighted_prompt = None;
					self.composer_completion.clear();
					self.pane_refresh &= !directory_changed;
					workspace::scope_changed(self);
					self.timeline_scope = self.timeline_scope.wrapping_add(1);
					self.context_usage = DesktopContextUsage::default();
					context::session_changed(self);
					if !self.workspace.preferences.keep_panel_open {
						self.context_panel.hide();
					}
					if self.side_questions.is_open() {
						side_questions::reveal(self);
					}
					self.context_refresh = self.context_panel.is_open();
					settings::scope_changed(self);
					self.reset_extensions();
				}
				if self.context_panel.is_open() && context_changed {
					self.context_refresh = true;
				}
			},
			Command::ActiveChat(chat) => {
				let crate::DesktopActiveChat { workspace, rows, busy, status, usage, dialog, terminal } =
					*chat;
				let preview_reading = self
					.chat_preview
					.as_mut()
					.filter(|p| {
						workspace.remote.is_none() && p.snapshot.session_id == workspace.session_id
					})
					.map(|p| mem::take(&mut p.reading));
				self.apply(Command::Workspace(Box::new(workspace)));
				self.apply(Command::Rows(rows));
				self.busy = busy;
				self.status = status;
				self.apply(Command::ContextUsage(usage));
				self.set_dialog(dialog);
				if let Some(terminal) = terminal {
					self.apply(Command::Terminal(Box::new(terminal)));
				}
				self.apply(Command::Switching(false));
				if let Some(reading) = preview_reading {
					self.reading = reading;
				}
			},
			Command::Tabs(open, closed) => tabs::apply(self, open, closed),
			Command::Rows(rows) => {
				if rows.is_empty() {
					self.reading = timeline::Reading::default();
				}
				self.rows = rows;
				self.row_revisions.clear();
				self.row_keys_version = self.row_keys_version.wrapping_add(1);
				if self.find.visible {
					self.find.refresh(&self.rows);
				}
			},
			Command::Row(index, row) => {
				let index = index as usize;
				if index > self.rows.len() || self.rows.get(index) == Some(&row) {
					return;
				}
				if self.find.visible {
					self.find.update_row(index, &row);
				}
				if let Some(slot) = self.rows.get_mut(index) {
					if slot.id != row.id {
						self.row_keys_version = self.row_keys_version.wrapping_add(1);
					}
					*slot = row;
				} else {
					self.rows.push(row);
				}
				self.row_revisions.resize(self.rows.len(), 0);
				self.row_revisions[index] = self.row_revisions[index].wrapping_add(1);
			},
			Command::PromptHistory(history) => commands::apply_prompt_history(self, history),
			Command::SideQuestions(tab_id, update) => side_questions::apply(self, &tab_id, *update),
			Command::RevealPrompt(id) => {
				if !self.switching && !self.navigation.home && self.settings.is_none() {
					self.pending_prompt_scroll = Some(id);
				}
			},
			Command::Busy(busy) => self.busy = busy,
			Command::ChatPreview(snapshot) => {
				self.chat_preview =
					Some(ChatPreview { snapshot, reading: timeline::Reading::default() });
				self.row_keys_version = self.row_keys_version.wrapping_add(1);
			},
			Command::Switching(true) | Command::ResumePending => {
				self.switching = true;
				self.resume_cancelable = matches!(command, Command::ResumePending);
				self.composer_completion.clear();
				context::session_changed(self);
				self.reset_extensions();
			},
			Command::Switching(false) => {
				self.resume_cancelable = false;
				if mem::replace(&mut self.switching, false) {
					self.context_refresh |= self.context_panel.is_open();
					if self.chat_preview.take().is_some() {
						self.row_keys_version = self.row_keys_version.wrapping_add(1);
						if self.dialog.is_none() {
							self.pending_focus = Some("composer");
						}
					}
				}
			},
			Command::ProjectOpenError(message) => {
				if self.settings.is_some() && !self.navigation.project_dialog_active() {
					self.settings_status = message;
				} else {
					self.navigation.project_open_failed(&message);
				}
			},
			Command::SettingsStatus(message, section) => {
				settings::apply_status(self, message, section.as_deref());
			},
			Command::ProviderLogin(login) => {
				settings::apply_provider_login(self, login.map(|login| *login))
			},
			Command::SessionStatus(message) => {
				navigation::finish_session_action(&mut self.navigation, &message)
			},
			Command::SendResult(tab_id, error) => {
				if tab_id.is_empty() || self.workspace.tab_id.as_deref() == Some(tab_id.as_str()) {
					composer::finish_send(self, &error);
				} else {
					tabs::finish_send(self, &tab_id, &error);
				}
			},
			Command::Pane(panel) if panel.kind == "composer-complete" => {
				completion::apply(&mut self.composer_completion, *panel);
			},
			Command::Pane(panel) => workspace::apply(&mut self.workspace_panel, *panel),
			Command::Terminal(state) => terminal::apply(&mut self.terminal, *state),
			Command::ContextUsage(usage) => {
				if self.context_usage != usage {
					self.context_usage = usage;
					self.context_refresh |= self.context_panel.is_open();
				}
			},
			Command::ContextPage(page) => context::apply_page(&mut self.context_panel, *page),
			Command::ContextBody(body) => context::apply_body(&mut self.context_panel, *body),
			Command::Extensions(menu) if settings::is_extensions_request(&menu.request_id) => {
				settings::apply_extensions(self, *menu);
			},
			Command::Extensions(menu) => extensions::apply(&mut self.extensions, *menu),
			Command::Browser(browser) => browser::apply(self, *browser),
			Command::Pairing(pairing) => {
				if self.pairing.link != pairing.link {
					self.clear_pairing_clipboard();
				}
				self.pairing = *pairing;
			},
			Command::Worktrees(worktrees) => settings::apply_worktrees(self, *worktrees),
			Command::Server(server) => settings::apply_server(self, *server),
			Command::Automations(snapshot) => automations::apply(self, *snapshot),
			Command::SessionSearch(snapshot) => commands::apply_session_search(self, *snapshot),
			Command::TurnFinished(notify) => {
				self.pane_refresh = self.workspace_panel.is_open();
				self.context_refresh |= self.context_panel.is_open();
				if notify && self.workspace.preferences.notifications && !self.focused && !self.closing
				{
					post_response_notification();
				}
			},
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
			&& self.palette.is_none()
			&& !self.find.visible
			&& !self.extensions.is_open()
			&& self.navigation.overlay.is_none()
		{
			self.pending_focus = Some("composer");
		}
	}

	pub(super) fn apply_browser_frame(&mut self, frame: BrowserFrame) -> bool {
		browser::apply_frame(self, &frame.tab, frame.width, frame.height, frame.pixels)
	}

	/// Replace the visible dialog. A new id starts fresh editors; the same id
	/// keeps what the user typed.
	pub(crate) fn set_dialog(&mut self, dialog: Option<DesktopDialog>) {
		match dialog {
			Some(next) => {
				if !self.switching {
					browser::hide(self);
				}
				self.reset_extensions();
				self.composer_completion.clear();
				let restored =
					self.dialog.is_none() && next.id == self.dialog_id && !self.editors.is_empty();
				if !restored && (self.dialog.is_none() || next.id != self.dialog_id) {
					self.dialog_id.clone_from(&next.id);
					self.editors = next
						.fields
						.iter()
						.filter(|field| field.kind != "markdown")
						.map(FieldEdit::from_field)
						.collect();
					self.dialog_error.clear();
					self.pending_focus = Some("dialog-initial");
				}
				self.dismiss_settings();
				self.navigation.reveal_session();
				self.picker = None;
				commands::discard(self);
				self.dialog = Some(next);
			},
			None => {
				if self.dialog.take().is_some() {
					self.pending_focus = Some("composer");
				}
				self.dialog_id.clear();
				self.editors.clear();
				self.dialog_error.clear();
				side_questions::mark_read(self);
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
			let action = DesktopAction {
				kind: kind.to_owned(),
				value: value.into(),
				answers,
				tab_id: self.workspace.tab_id.clone(),
			};
			emitter.call(Ok(action), ThreadsafeFunctionCallMode::NonBlocking);
		}
	}

	fn emit_simple(&self, kind: &str) {
		self.emit(kind, String::new(), Vec::new());
	}

	fn clear_pairing_clipboard(&mut self) {
		if let Some(copy) = self.pairing_copy.take() {
			copy.clear_now();
		}
	}

	fn dismiss_automations(&mut self) -> Option<automations::Screen> {
		let screen = self.automations.take();
		if screen.is_some() {
			self.emit_simple("automations-close");
		}
		screen
	}

	fn content_focus(&self) -> &'static str {
		if self.settings.is_some() {
			settings::FOCUS
		} else if self.automations.is_some() {
			automations::BACK
		} else if self.navigation.home {
			home::SEARCH
		} else {
			"composer"
		}
	}

	fn open_session_reference(&mut self, kind: &str, value: &str) {
		if navigation::switch_blocked(self) {
			return;
		}
		self.dismiss_settings();
		self.dismiss_automations();
		self.navigation.reveal_session();
		self.pending_focus = Some("composer");
		self.emit(kind, value, Vec::new());
	}

	/// Ask the worker to settle the session before the window quits.
	pub(crate) fn request_close(&mut self) {
		if self.closing {
			return;
		}
		self.clear_pairing_clipboard();
		self.closing = true;
		self.composer_completion.clear();
		self.status = "Closing…".to_owned();
		self.emit_simple("quit");
	}

	fn cancel_resume(&mut self) {
		if mem::take(&mut self.resume_cancelable) {
			self.pending_focus = Some("composer");
			self.emit_simple("cancel-resume");
		}
	}

	fn select_tab(&mut self, id: &str) {
		if navigation::tab_selection_blocked(self) {
			return;
		}
		self.dismiss_settings();
		self.dismiss_automations();
		self.navigation.reveal_session();
		self.picker = None;
		commands::discard(self);
		if self.workspace.tab_id.as_deref() == Some(id) && !self.resume_cancelable {
			self.pending_focus = Some("composer");
			return;
		}
		self.switching = true;
		self.resume_cancelable = false;
		self.pending_focus = Some("composer");
		self.emit("select-tab", id, Vec::new());
	}

	fn select_session(&mut self, id: &str) {
		if navigation::switch_blocked(self) {
			return;
		}
		self.dismiss_settings();
		self.dismiss_automations();
		self.navigation.reveal_session();
		self.picker = None;
		if id != self.workspace.active_session_id {
			self.switching = true;
			self.pending_focus = Some("composer");
			self.emit("resume", id, Vec::new());
		}
	}

	fn new_session(&mut self, project: &str) {
		self.begin_new_session(project, None);
	}

	fn begin_new_session(&mut self, project: &str, worktree: Option<bool>) {
		if navigation::switch_blocked(self) {
			return;
		}
		self.dismiss_settings();
		self.dismiss_automations();
		self.navigation.reveal_session();
		self.picker = None;
		self.switching = true;
		self.pending_focus = Some("composer");
		let answers = worktree
			.map(|worktree| DesktopAnswer { id: "worktree".into(), value: worktree.to_string() })
			.into_iter()
			.collect();
		self.emit("new", project, answers);
	}

	fn reset_extensions(&mut self) {
		if self.extensions.is_open() {
			self.extensions.reset();
			self.emit_simple("extensions-close");
		}
	}

	fn open_settings_from(&mut self, source: &'static str, tx: &mut Tx) {
		if navigation::transition_blocked(self) {
			return;
		}
		self.navigation.overlay = None;
		self.picker = None;
		commands::discard(self);
		browser::hide(self);
		self.reset_extensions();
		settings::cancel_provider_login(self);
		self.settings_status.clear();
		self.settings_return_focus = source;
		self.settings = Some(settings::Screen::default());
		tx.focus_when_shown(settings::FOCUS, tx.by_keys());
	}

	fn dismiss_settings(&mut self) {
		if self.settings.is_some() {
			settings::cancel_provider_login(self);
			settings::close_extensions(self);
			self.settings = None;
			if self.picker == Some(composer::Picker::TitleModel) {
				self.picker = None;
			}
			self.settings_refresh = false;
		}
	}

	fn close_settings(&mut self, tx: &mut Tx) {
		self.dismiss_settings();
		tx.focus_when_shown(self.settings_return_focus, tx.by_keys());
	}

	/// Settings' Back control: the main window returns to the chat, while the
	/// detached window hides only itself.
	fn settings_back(&mut self, tx: &mut Tx) {
		if self.settings_detached {
			tx.close_window();
		} else {
			self.close_settings(tx);
		}
	}

	/// Open or focus the detached Settings window. Shared with the command
	/// palette so both entries reach the same window. A Settings page already
	/// showing in this window is dismissed; the chat stays untouched.
	pub(crate) fn open_settings_window(&mut self, tx: &mut Tx) {
		let Some(window) = self.settings_window.clone() else {
			// Headless and unit runs have no native Settings window; keep the
			// page usable in this window.
			if self.settings.is_none() {
				let source = if self.navigation.home {
					home::SEARCH
				} else {
					"composer"
				};
				self.open_settings_from(source, tx);
			}
			return;
		};
		if self.settings.is_some() && !self.settings_detached {
			self.close_settings(tx);
		}
		window.open();
	}

	pub(crate) fn set_settings_window(&mut self, window: rune::WindowHandle) {
		self.settings_window = Some(window);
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

	fn base_zoom(&self) -> u32 {
		self
			.zoom_override
			.unwrap_or(match self.workspace.preferences.zoom_percent {
				0 => 100,
				percent => percent,
			})
	}

	fn set_zoom(&mut self, percent: u32) {
		self.pinch_zoom = None;
		if percent != self.base_zoom() {
			self.zoom_override = Some(percent);
			self.change_setting("zoomPercent", &percent.to_string());
		}
	}

	fn step_zoom(&mut self, delta: i32) {
		let percent = self.base_zoom() as i32;
		self.set_zoom((percent + delta).clamp(80, 150) as u32);
	}

	fn pinch(&mut self, event: MagnifyEvent, tx: &mut Tx) -> bool {
		if self.workspace.preferences.pinch_to_zoom && event.delta != 0.0 {
			let current = self
				.pinch_zoom
				.unwrap_or_else(|| self.base_zoom() as f32 / 100.0);
			self.pinch_zoom = Some((current * (1.0 + event.delta)).clamp(0.8, 1.5));
			tx.instant();
		}
		true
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
			if field.kind == "markdown" {
				continue;
			}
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

/// The Settings window shares this app's event loop and the worker's settings
/// publications, but not the transcript, browser frames or notification path.
pub(crate) fn settings_window_spec(
	emitter: Emitter,
	window: std::sync::Arc<std::sync::Mutex<Option<rune::WindowHandle>>>,
) -> rune::WindowSpec<State> {
	settings_window::spec(emitter, window)
}

/// Settings-scoped extension inventories are request-id tagged, so only the
/// window that asked for one can consume the snapshot.
pub(crate) fn is_settings_extensions_request(request_id: &str) -> bool {
	settings::is_extensions_request(request_id)
}

fn color_scheme(value: &str) -> ColorScheme {
	match value {
		"light" => ColorScheme::Light,
		"dark" => ColorScheme::Dark,
		_ => ColorScheme::System,
	}
}

fn post_response_notification() {
	let _ = std::thread::Builder::new()
		.name("omp-desktop-notify".into())
		.spawn(|| {
			static IDENTITY: std::sync::Once = std::sync::Once::new();
			IDENTITY.call_once(|| {
				let _ = rune_notify::register(&rune_notify::Identity::new(
					"com.oh-my-pi.desktop",
					"oh-my-pi",
				));
			});
			rune_notify::post(
				&rune_notify::Notification::new("response-ready", "Response ready")
					.body("Open oh-my-pi to read it."),
			);
		});
}

fn window_events(root: El) -> El {
	root
		.on_window_focus(|s: &mut State, focused, tx| {
			s.focused = focused;
			if focused && s.side_questions.is_unread() {
				side_questions::mark_read(s);
			} else {
				tx.live_only();
			}
		})
		.on_magnify(State::pinch)
}

fn apply_window_requests(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
	if let Some(key) = s.pending_focus.take() {
		tx.focus_when_shown(key, true);
	}
	if let Some(scheme) = s.pending_scheme.take() {
		tx.set_color_scheme(scheme);
	}
	if mem::take(&mut s.picker_reveal) {
		picker::reveal_active(s, tx);
	}
	if let Some(id) = s.pending_prompt_scroll.take() {
		tx.scroll_center_in(timeline::scroll_key(s), format!("message-{id}"));
		s.highlighted_prompt = Some(id);
		return true;
	}
	if !s.switching {
		if s.settings_refresh {
			s.settings_refresh = false;
			settings::refresh_page(s, tx);
			return true;
		}
		if s.pane_refresh && workspace::refresh_after_turn(s) {
			s.pane_refresh = false;
		}
		if s.context_refresh && context::refresh(s) {
			s.context_refresh = false;
		}
	}
	false
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
	cx.zoom(s.pinch_zoom.unwrap_or_else(|| s.base_zoom() as f32 / 100.0));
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
			.child(settings::view(s, screen, kit, width, height - insets.top - insets.height));
		layer.extend(navigation::overlay(s, kit, insets, width < NARROW_W));
		commands::mount(s, kit, &mut layer);
		picker::mount(s, kit, &mut layer);
		return rune_kit::root(window_events(page), layer);
	}
	let narrow = width < NARROW_W;
	let side =
		s.workspace.preferences.tab_layout != "top" && !narrow && !s.navigation.sidebar_hidden;
	let top_bar = !side || insets.trailing > 0.0;
	let side_width = if side { navigation::SIDE_W } else { 0.0 };
	let horizontal_inset = if narrow { 0.0 } else { PANEL_INSET };
	let top = if top_bar { TITLEBAR_H } else { PANEL_INSET };
	let panel_width = (width - side_width - 2.0 * horizontal_inset).max(0.0);
	let panel_height = (height - insets.top - top - PANEL_INSET).max(0.0);

	let content = if let Some(screen) = &s.automations {
		automations::view(screen, kit, panel_width)
	} else if s.navigation.home {
		home::view(s, kit, panel_width)
	} else {
		workbench(s, kit, &mut layer, panel_width, panel_height)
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
	if s.dialog.is_none() && s.picker.is_none() && s.palette.is_none() {
		layer.extend(navigation::overlay(s, kit, insets, narrow));
	} else if s.dialog.is_some() && s.picker.is_none() && s.palette.is_none() {
		layer.extend(navigation::drawer_overlay(s, kit, insets, narrow));
	}
	extensions::mount(s, kit, width, height, &mut layer);
	commands::mount(s, kit, &mut layer);
	rune_kit::root(window_events(base), layer)
		.on_paste(|s: &mut State, text, tx| terminal::paste(s, text, tx))
}

fn workbench(s: &State, kit: &Kit, layer: &mut Vec<El>, width: f32, height: f32) -> El {
	let draft = s.is_draft();
	let split = width >= 880.0;
	let browser = s.browser.is_open();
	let context = s.context_panel.is_open();
	let side_questions = s.side_questions.is_open();
	let panel_width = if split {
		if browser {
			(width * 0.49).clamp(400.0, 760.0)
		} else if context || side_questions {
			(width * 0.46).clamp(380.0, 660.0)
		} else {
			(width * 0.34).clamp(300.0, 440.0)
		}
	} else {
		width
	};
	let local = s.workspace.remote.is_none();
	let pane =
		if local && s.chat_preview.is_none() && s.dialog.is_none() && (split || !s.find.visible) {
			if browser {
				browser::view(s, kit, panel_width)
			} else if side_questions {
				side_questions::view(s, kit, panel_width)
			} else if context {
				context::view(s, kit, panel_width)
			} else {
				workspace::view(s, kit, panel_width)
			}
		} else {
			None
		};
	let (inline, side) = if split { (None, pane) } else { (pane, None) };
	let side_questions_inline = side_questions && inline.is_some();
	let terminal_height = (height * 0.38).clamp(124.0, 300.0);
	let shell = (local && s.chat_preview.is_none() && s.dialog.is_none())
		.then(|| terminal::view(s, kit, terminal_height))
		.flatten();
	let content_width = if side.is_some() {
		width - panel_width
	} else {
		width
	};
	let content_height = if shell.is_some() {
		height - terminal_height
	} else {
		height
	};
	let header = timeline::header(s, kit, draft);
	let main = if s.chat_preview.is_some() {
		col()
			.key("conversation")
			.w_full()
			.grow(1.0)
			.min_w(0.0)
			.min_h(0.0)
			.child(header)
			.child(timeline::view(s, kit))
			.child(composer::starting(kit))
	} else if draft && inline.is_none() {
		col()
			.key("draft-workbench")
			.grow(1.0)
			.min_h(0.0)
			.min_w(0.0)
			.w_full()
			.child(header)
			.child(composer::draft(s, kit, (content_height - 48.0).max(0.0), content_width, layer))
	} else {
		let dock = (!side_questions_inline).then(|| match dialogs::dock(s, kit) {
			Some(dock) => dock
				.role("dialog")
				.on_escape(|s: &mut State, _| s.cancel_dialog()),
			None => composer::view(s, kit, layer),
		});
		col()
			.key("conversation")
			.w_full()
			.grow(1.0)
			.min_w(0.0)
			.min_h(0.0)
			.child(header)
			.children(search::view(s, kit))
			.child(inline.unwrap_or_else(|| timeline::view(s, kit)))
			.children(dock)
	};
	row()
		.key("workbench")
		.grow(1.0)
		.min_w(0.0)
		.min_h(0.0)
		.w_full()
		.child(
			col()
				.grow(1.0)
				.min_w(0.0)
				.min_h(0.0)
				.child(main)
				.children(shell),
		)
		.children(side.map(|pane| {
			col()
				.w(panel_width)
				.h_full()
				.min_h(0.0)
				.border_sides([0.0, 0.0, 0.0, 1.0], kit.c.border_muted)
				.child(pane)
		}))
}

fn tab_shortcuts_available(s: &State) -> bool {
	!navigation::tab_selection_blocked(s)
		&& s.settings.is_none()
		&& s.picker.is_none()
		&& s.palette.is_none()
		&& !s.extensions.is_open()
		&& s.navigation.overlay.is_none()
}

/// Handle tab chords before focused text fields, terminal input, or Rune's Tab
/// traversal.
pub(crate) fn tab_shortcut(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	if !tab_shortcuts_available(s) {
		return false;
	}
	if s.resume_cancelable && event.key == Key::Escape {
		s.cancel_resume();
		return true;
	}
	let backwards = PREVIOUS_CHAT_TAB.matches_tx(event, tx);
	if backwards || NEXT_CHAT_TAB.matches_tx(event, tx) {
		if !tx.key_repeat() {
			tabs::cycle(s, tx, backwards);
		}
		return true;
	}
	if !s.switching && !s.closed_tabs.is_empty() && REOPEN_CLOSED_CHAT.matches_tx(event, tx) {
		if !tx.key_repeat() {
			tabs::reopen(s, "");
		}
		return true;
	}
	false
}

fn shortcut(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	if event.key == Key::Command('w') && !tx.focus_within(terminal::SCREEN_KEY) {
		s.request_close();
		return true;
	}
	// Tab navigation works while a docked question or a send is pending.
	if let Key::Command(digit) = event.key
		&& let Some(index) = digit.to_digit(10).filter(|index| (1..=9).contains(index))
		&& !event.mods.shift
		&& !event.mods.alt
		&& tab_shortcuts_available(s)
	{
		navigation::select_tab_index(s, tx, index as usize - 1);
		return true;
	}
	if s.dialog.is_some()
		|| s.picker.is_some()
		|| s.navigation.overlay.is_some()
		|| s.palette.is_some()
		|| s.extensions.is_open()
	{
		return false;
	}
	if s.navigation.project_dialog_active() || s.navigation.session_action_active() {
		return false;
	}
	if tx.key_repeat() {
		return false;
	}
	let chat_view =
		!s.switching && s.settings.is_none() && s.automations.is_none() && !s.navigation.home;
	let local_chat = chat_view && s.workspace.remote.is_none();
	if terminal::is_toggle(event) && local_chat {
		terminal::toggle(s, tx);
		return true;
	}
	let primary = match event.key {
		Key::Command(letter) => Some(letter.to_ascii_lowercase()),
		_ => None,
	};
	if JUMP_TO_MESSAGE.matches_tx(event, tx)
		&& !tx.focus_within(terminal::SCREEN_KEY)
		&& commands::jump(s, tx)
	{
		return true;
	}
	match (primary, event.mods.shift) {
		(Some('p'), true) => {
			let source = if s.find.visible && chat_view {
				search::INPUT
			} else {
				s.content_focus()
			};
			commands::open(s, tx, source);
			return true;
		},
		(Some('b'), true) if local_chat => {
			browser::toggle(s, tx);
			return true;
		},
		(Some('e'), true) if local_chat => {
			s.find.visible = false;
			workspace::toggle(s, tx);
			return true;
		},
		(Some('s'), true) if local_chat => return navigation::toggle_archive(s),
		(Some('f'), false) if chat_view => {
			search::open(s, tx);
			return true;
		},
		(Some('+' | '='), _) => s.step_zoom(10),
		(Some('-' | '_'), _) => s.step_zoom(-10),
		(Some('0'), false) => s.set_zoom(100),
		_ => return route_shortcut(s, event, tx),
	}
	true
}

fn route_shortcut(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	match event.key {
		Key::Command(',') => {
			if s.settings.is_some() {
				s.close_settings(tx);
			} else {
				s.open_settings_from(s.content_focus(), tx);
			}
		},
		Key::Escape if s.settings.is_some() && s.provider_login.is_some() => {
			settings::cancel_provider_login(s);
		},
		Key::Escape if s.settings.is_some() => s.close_settings(tx),
		Key::Escape if s.automations.is_some() => automations::close(s, tx),
		Key::Escape if s.browser.is_open() && !s.find.visible && !s.navigation.home => {
			browser::close(s, tx);
		},
		Key::Escape if s.context_panel.is_open() && !s.find.visible && !s.navigation.home => {
			context::close(s, tx);
		},
		Key::Command('o') => navigation::open_project(s, tx),
		Key::Command('l') => {
			s.dismiss_settings();
			s.dismiss_automations();
			s.navigation.reveal_session();
			tx.focus("composer", true);
		},
		Key::Command('k') => {
			s.dismiss_settings();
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
	fn plan_review_requires_a_decision_and_only_submits_that_decision() {
		let mut state = State::default();
		state.set_dialog(Some(DesktopDialog {
			id:     "plan".into(),
			title:  "Review plan: picker".into(),
			fields: vec![
				DesktopField {
					id: "plan".into(),
					label: "local://picker-plan.md".into(),
					kind: "markdown".into(),
					value: "# Picker plan\n\nCheck keyboard focus.".into(),
					..DesktopField::default()
				},
				DesktopField {
					id: "decision".into(),
					label: "Plan decision".into(),
					kind: "select".into(),
					options: vec![
						crate::DesktopChoice { id: "refine".into(), label: "Request changes".into() },
						crate::DesktopChoice {
							id:    "approve".into(),
							label: "Approve and build".into(),
						},
					],
					required: true,
					..DesktopField::default()
				},
			],
		}));
		let mut rt = Runtime::new(state, view, (720.0, 560.0), Env::new(false, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.frame(0.0);
		assert!(rt.state.collect_answers(true).is_err());
		let (x, y) = rt.find("dialog-submit").expect("plan approval button");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		let answers = rt.state.collect_answers(true).expect("approval choice");
		assert_eq!(answers.len(), 1);
		assert_eq!((&*answers[0].id, &*answers[0].value), ("decision", "approve"));
	}

	#[test]
	fn command_reports_show_the_output_and_dismiss_without_an_answer() {
		let mut state = State::default();
		state.set_dialog(Some(DesktopDialog {
			id:     "report".into(),
			title:  "/session".into(),
			fields: vec![DesktopField {
				id: "output".into(),
				kind: "markdown".into(),
				value: "```text\nActive checkout: feature\nSaved turns: 12\n```".into(),
				..DesktopField::default()
			}],
		}));
		let mut rt = Runtime::new(state, view, (720.0, 560.0), Env::new(false, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.frame(0.0);
		assert!(rt.elements().iter().any(|el| {
			el.text
				.as_deref()
				.is_some_and(|text| text.contains("Saved turns: 12"))
		}));
		let (x, y) = rt
			.find("dialog-cancel")
			.expect("a read-only report has a Close button");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.dialog.is_none());
		assert!(rt.find("composer").is_some());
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
	fn transcript_find_reveals_tool_output_and_tracks_new_matches() {
		let mut state = State::default();
		let rows = std::iter::once(DesktopRow {
			kind: "toolResult".into(),
			label: "read".into(),
			id: Some("inspection".into()),
			text: "A PENDING build".into(),
			..DesktopRow::default()
		})
		.chain((1..80).map(|i| DesktopRow {
			kind: "user".into(),
			text: format!("Later prompt {i}"),
			..DesktopRow::default()
		}))
		.collect();
		state.apply(Command::Rows(rows));
		let mut rt = Runtime::new(state, view, (720.0, 600.0), Env::new(true, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.frame(0.0);
		assert!(
			rt.find("message-inspection").is_none(),
			"the oldest row starts outside the viewport"
		);
		let (x, y) = rt
			.find("find-trigger")
			.expect("Find is reachable from the transcript");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		rt.key(KeyEvent { key: Key::Text("pending".into()), mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.text.as_deref() == Some("A PENDING build"))
		);
		rt.update(|s, _| {
			s.apply(Command::Row(80, DesktopRow {
				kind: "assistant".into(),
				text: "Also pending".into(),
				..DesktopRow::default()
			}))
		});
		rt.frame(0.0);
		rt.key(KeyEvent { key: Key::Enter, mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.text.as_deref() == Some("2 of 2"))
		);
		rt.key(KeyEvent { key: Key::Escape, mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(rt.find(search::INPUT).is_none());
		assert!(rt.find("composer").is_some());
	}

	#[test]
	fn command_palette_filters_and_executes_the_selected_command() {
		let mut rt = Runtime::new(State::default(), view, (720.0, 600.0), Env::new(true, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.frame(0.0);
		let (x, y) = rt
			.find("command-trigger")
			.expect("Commands are reachable from a draft");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		rt.key(KeyEvent { key: Key::Text("settings".into()), mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.text.as_deref() == Some("Open Settings"))
		);
		assert!(
			!rt.elements()
				.iter()
				.any(|el| el.text.as_deref() == Some("Zoom in"))
		);
		rt.key(KeyEvent { key: Key::Enter, mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(rt.find("command-palette").is_none());
		assert!(rt.find("settings-search").is_some());
	}

	#[test]
	fn command_palette_opens_an_archived_session_by_its_exact_id() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			sessions: vec![crate::DesktopSession {
				id: "/other/project/chat.jsonl".into(),
				session_id: "018CC34D-7463-71C9-A0BD-F4EEF89FC41C".into(),
				label: "Review from another project".into(),
				archived: true,
				..crate::DesktopSession::default()
			}],
			..DesktopWorkspace::default()
		})));
		let mut rt = Runtime::new(state, view, (840.0, 600.0), Env::new(true, 1.0));
		rt.update(|s, tx| commands::open(s, tx, "composer"));
		rt.frame(0.0);
		rt.key(KeyEvent {
			key:  Key::Text(" 018cc34d-7463-71c9-a0bd-f4eef89fc41c ".into()),
			mods: rune::Mods::default(),
		});
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.text.as_deref() == Some("Review from another project"))
		);
		rt.key(KeyEvent { key: Key::Enter, mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(rt.find("command-palette").is_none());
		assert!(rt.find("switching-status").is_some());
	}

	#[test]
	fn command_palette_shows_local_titles_and_current_remote_matches_beside_commands() {
		let state = State {
			workspace: DesktopWorkspace {
				sessions: vec![crate::DesktopSession {
					id: "/alpha/chat.jsonl".into(),
					label: "Open settings for Alpha".into(),
					project_path: "/alpha".into(),
					..Default::default()
				}],
				..Default::default()
			},
			..Default::default()
		};
		let mut rt = Runtime::new(state, view, (900.0, 680.0), Env::new(true, 1.0));
		rt.update(|s, tx| commands::open(s, tx, "composer"));
		rt.frame(0.0);
		rt.key(KeyEvent { key: Key::Text("open".into()), mods: Default::default() });
		rt.frame(0.0);
		rt.key(KeyEvent { key: Key::Text(" settings".into()), mods: Default::default() });
		rt.frame(0.0);
		rt.update(|s, _| {
			for (request_id, title) in [("2", "Open settings on SSH"), ("1", "Older SSH results")] {
				s.apply(Command::SessionSearch(Box::new(crate::DesktopSessionSearch {
					request_id: request_id.into(),
					matches: vec![crate::DesktopSessionMatch {
						key: request_id.into(),
						title: title.into(),
						server: "dev".into(),
						..Default::default()
					}],
					..Default::default()
				})));
			}
		});
		rt.frame(0.0);
		let elements = rt.elements();
		for title in ["Open Settings", "Open settings for Alpha", "Open settings on SSH"] {
			assert!(elements.iter().any(|el| el.text.as_deref() == Some(title)), "{title}");
		}
		assert!(
			!elements
				.iter()
				.any(|el| el.text.as_deref() == Some("Older SSH results"))
		);
		let (x, y) = rt
			.find("command-2")
			.expect("local result beneath the two matching commands");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find("switching-status").is_some());
	}

	#[test]
	fn jump_to_message_mounts_a_prompt_outside_the_virtual_viewport() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			active_session_id: "/project/chat.jsonl".into(),
			..DesktopWorkspace::default()
		})));
		state.apply(Command::Rows(
			(0..160)
				.map(|index| DesktopRow {
					kind: "user".into(),
					text: format!("Question {index}"),
					id: Some(format!("prompt:p{index}")),
					..DesktopRow::default()
				})
				.collect(),
		));
		let mut rt = Runtime::new(state, view, (720.0, 600.0), Env::new(true, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.on_key = Some(shortcut);
		rt.frame(0.0);
		assert!(rt.find("message-prompt:p15").is_none());
		rt.key(KeyEvent {
			key:  Key::Command('g'),
			mods: rune::Mods { cmd: true, alt: true, ..rune::Mods::default() },
		});
		rt.frame(0.0);
		assert!(rt.find("command-palette").is_some());
		rt.update(|s, _| {
			s.apply(Command::PromptHistory(crate::DesktopPromptHistory {
				request_id: Some("1".into()),
				prompts:    vec![crate::DesktopChoice {
					id:    "p15".into(),
					label: "Question 15".into(),
				}],
			}))
		});
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.text.as_deref() == Some("Question 15"))
		);
		rt.key(KeyEvent { key: Key::Enter, mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(rt.find("command-palette").is_none());
		rt.update(|s, _| s.apply(Command::RevealPrompt("prompt:p15".into())));
		for step in 1..=60 {
			rt.frame(f64::from(step) / 60.0);
		}
		assert!(rt.find("message-prompt:p15").is_some());
	}

	#[test]
	fn tab_chord_keeps_plain_tab_for_focus_and_accepts_linux_primary_control() {
		let mut state = State::default();
		state.workspace.tab_id = Some("a".into());
		state.tabs = vec![DesktopTab { id: "a".into(), ..DesktopTab::default() }, DesktopTab {
			id: "b".into(),
			..DesktopTab::default()
		}];
		state.composer.replace_text("Unsent text");
		let mut rt = Runtime::new(state, view, (900.0, 700.0), Env::new(true, 1.0));
		rt.update(|s, tx| {
			let plain = KeyEvent { key: Key::Tab, mods: rune::Mods::default() };
			assert!(!tab_shortcut(s, &plain, tx));
			assert!(!s.switching);
			let control = KeyEvent {
				key:  Key::Tab,
				mods: rune::Mods {
					ctrl: true,
					cmd: !cfg!(target_os = "macos"),
					..rune::Mods::default()
				},
			};
			assert!(tab_shortcut(s, &control, tx));
			assert!(s.switching);
			assert_eq!(s.composer.text, "Unsent text");
		});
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
	fn a_chat_with_no_models_can_reach_provider_settings_without_a_prompt() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			project_name: "project".into(),
			project_path: "/work/project".into(),
			..DesktopWorkspace::default()
		})));
		let mut rt = Runtime::new(state, view, (900.0, 760.0), Env::new(true, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.frame(0.0);
		let (x, y) = rt.find("composer-model").expect("Connect a provider");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find("settings-provider-search").is_some());
		assert!(rt.state.picker.is_none());
	}

	#[test]
	fn collapsing_the_wide_sidebar_does_not_discard_the_draft() {
		let mut state = State::default();
		state.composer.replace_text("Draft to keep");
		let mut rt = Runtime::new(state, view, (1455.0, 975.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(rt.find("side-tabs").is_some());
		for shown in [false, true] {
			let (x, y) = rt
				.find("sidebar-toggle")
				.expect("Sidebar can always be reopened");
			rt.pointer_down(x, y);
			rt.pointer_up(x, y);
			rt.frame(0.0);
			assert_eq!(rt.find("side-tabs").is_some(), shown);
			assert_eq!(rt.state.composer.text, "Draft to keep");
		}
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
					id: "active".into(),
					label: "Investigate startup".into(),
					group: "Today".into(),
					project_path: "/work/omp".into(),
					..crate::DesktopSession::default()
				},
				crate::DesktopSession {
					id: "older".into(),
					label: "Fix tests".into(),
					group: "Yesterday".into(),
					project_path: "/work/foreign".into(),
					..crate::DesktopSession::default()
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
	fn a_saved_chat_paints_before_its_agent_is_ready_without_relabeling_the_old_transcript() {
		fn message(value: &str) -> DesktopRow {
			DesktopRow { kind: "user".into(), text: value.into(), ..Default::default() }
		}

		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			tab_id: Some("a".into()),
			title: "Current chat".into(),
			..Default::default()
		})));
		state.apply(Command::Rows(vec![message("Current transcript")]));
		state.composer.replace_text("Unsent draft");
		let mut rt = Runtime::new(state, view, (1050.0, 750.0), Env::new(true, 1.0));
		let painted = |rt: &Runtime<State>, value: &str| {
			rt.elements()
				.iter()
				.any(|el| el.text.as_deref() == Some(value))
		};

		rt.update(|s, _| s.apply(Command::ResumePending));
		rt.frame(0.0);
		assert!(painted(&rt, "Current transcript"));

		rt.update(|s, tx| {
			s.apply_update(
				Command::ChatPreview(Box::new(DesktopChatPreview {
					session_id: "saved".into(),
					title:      "Saved chat".into(),
					project:    "Saved worktree".into(),
					rows:       vec![message("Saved transcript")],
				})),
				tx,
			);
		});
		rt.frame(0.0);
		assert!(painted(&rt, "Saved transcript"));
		assert!(painted(&rt, "Saved chat"));
		assert!(!painted(&rt, "Current transcript"));
		assert!(rt.find("composer").is_none(), "no prompt can go to the old chat from the preview");
		assert!(rt.find("cancel-resume").is_some());

		rt.update(|s, tx| {
			assert!(tab_shortcut(s, &KeyEvent { key: Key::Escape, mods: Default::default() }, tx));
			s.apply_update(Command::Switching(false), tx);
			s.apply(Command::Status("Could not resume the session".into()));
		});
		rt.frame(0.0);
		assert!(painted(&rt, "Current transcript"));
		assert!(!painted(&rt, "Saved transcript"));
		assert_eq!(rt.state.composer.text, "Unsent draft");

		rt.update(|s, tx| {
			s.apply(Command::Switching(true));
			s.apply(Command::ChatPreview(Box::new(DesktopChatPreview {
				session_id: "saved".into(),
				title:      "Saved chat".into(),
				project:    "Saved worktree".into(),
				rows:       vec![message("Saved transcript")],
			})));
			s.apply_update(
				Command::ActiveChat(Box::new(crate::DesktopActiveChat {
					workspace: DesktopWorkspace {
						tab_id: Some("b".into()),
						title: "Saved chat".into(),
						session_id: "saved".into(),
						session_switched: true,
						..Default::default()
					},
					rows:      vec![message("Live transcript")],
					busy:      false,
					status:    String::new(),
					usage:     DesktopContextUsage::default(),
					dialog:    None,
					terminal:  None,
				})),
				tx,
			);
		});
		rt.frame(0.0);
		assert!(painted(&rt, "Live transcript"));
		assert!(!painted(&rt, "Saved transcript"));
		assert!(rt.find("composer").is_some());
		assert_eq!(rt.state.composer.text, "", "the old draft stays with its tab");
	}

	#[test]
	fn returning_to_an_open_tab_keeps_the_message_being_read_after_new_output() {
		fn activate(tab: &str, rows: Vec<DesktopRow>) -> Command {
			Command::ActiveChat(Box::new(crate::DesktopActiveChat {
				workspace: DesktopWorkspace {
					tab_id: Some(tab.into()),
					title: tab.into(),
					session_switched: true,
					..Default::default()
				},
				rows,
				busy: false,
				status: String::new(),
				usage: DesktopContextUsage::default(),
				dialog: None,
				terminal: None,
			}))
		}
		let message = |index| {
			if index == 32 {
				return DesktopRow {
					id: Some("turn-32".into()),
					kind: "toolResult".into(),
					label: "Read Alpha".into(),
					text: "Expanded Alpha output".into(),
					..Default::default()
				};
			}
			DesktopRow {
				id: Some(format!("turn-{index}")),
				kind: "user".into(),
				text: format!("Turn {index}"),
				..Default::default()
			}
		};
		let visible = |rt: &Runtime<State>, text: &str| {
			rt.elements()
				.iter()
				.any(|el| !el.exiting && el.visible[3] > 2.0 && el.text.as_deref() == Some(text))
		};
		let mut rt = Runtime::new(State::default(), view, (1050.0, 720.0), Env::new(true, 1.0));
		rt.update(|s, tx| s.apply_update(activate("Alpha", (0..80).map(message).collect()), tx));
		rt.frame(0.0);
		assert!(visible(&rt, "Turn 79"));
		rt.update(|s, tx| {
			tx.scroll_center_in_instant(timeline::scroll_key(s), "message-turn-31");
		});
		rt.frame(0.0);
		assert!(visible(&rt, "Turn 31"));
		let (x, y) = rt
			.find("message-turn-32/tool-heading")
			.expect("the tool result under Turn 31");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(visible(&rt, "Expanded Alpha output"));
		rt.update(|s, tx| s.apply_update(activate("Beta", (100..140).map(message).collect()), tx));
		rt.frame(0.0);
		assert!(visible(&rt, "Turn 139"));
		rt.update(|s, tx| s.apply_update(activate("Alpha", (5..100).map(message).collect()), tx));
		rt.frame(0.0);
		assert!(visible(&rt, "Turn 31"), "use the message id, not an index that changed offscreen");
		assert!(!visible(&rt, "Turn 99"));
		assert!(visible(&rt, "Expanded Alpha output"), "the opened tool stays expanded");
		rt.update(|s, tx| s.apply_update(activate("Beta", (100..145).map(message).collect()), tx));
		rt.frame(0.0);
		assert!(visible(&rt, "Turn 144"), "following the latest in Beta still follows new output");
	}

	#[test]
	fn switching_tabs_keeps_drafts_and_routes_receipts_by_tab() {
		fn tab(id: &str, title: &str, project: &str) -> DesktopTab {
			DesktopTab {
				id: id.into(),
				session_file: format!("saved-{id}"),
				title: title.into(),
				project_path: project.into(),
				..DesktopTab::default()
			}
		}
		fn question(id: &str) -> DesktopDialog {
			DesktopDialog {
				id:     id.into(),
				title:  "Approval".into(),
				fields: vec![DesktopField {
					id: "note".into(),
					label: "Note".into(),
					kind: "text".into(),
					..DesktopField::default()
				}],
			}
		}
		fn workspace(id: &str, title: &str, project: &str) -> DesktopWorkspace {
			DesktopWorkspace {
				tab_id: Some(id.into()),
				active_session_id: format!("saved-{id}"),
				title: title.into(),
				project_path: project.into(),
				session_switched: true,
				..DesktopWorkspace::default()
			}
		}

		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(workspace("a", "Chat A", "/work/a"))));
		state.apply(Command::Tabs(
			vec![tab("a", "Chat A", "/work/a"), tab("b", "Chat B", "/work/b")],
			vec![],
		));
		state.composer.replace_text("draft A");
		state.composer_pending = true;
		state.rows.push(DesktopRow {
			kind: "user".into(),
			text: "A row".into(),
			..DesktopRow::default()
		});
		state.set_dialog(Some(question("q-a")));
		state.editor_mut("note").replace_text("answer A");

		state.apply(Command::Switching(true));
		state.apply(Command::Workspace(Box::new(workspace("b", "Chat B", "/work/b"))));
		assert_eq!(state.composer.text, "", "B starts without A's draft");
		assert!(!state.composer_pending);
		assert!(state.dialog.is_none(), "A's question does not follow B");
		assert!(state.rows.is_empty(), "A's transcript does not follow B");
		assert!(state.drafts.contains_key("a"));
		state.apply(Command::Rows(vec![DesktopRow {
			kind: "user".into(),
			text: "B row".into(),
			..DesktopRow::default()
		}]));
		state.apply(Command::Switching(false));
		state.composer.replace_text("draft B");
		state.composer_pending = true;

		state.apply(Command::SendResult("a".into(), String::new()));
		assert!(state.drafts["a"].composer.text.is_empty(), "A's send was accepted");
		assert!(!state.drafts["a"].pending);
		assert_eq!(state.composer.text, "draft B", "B's visible draft is untouched");
		assert!(state.composer_pending);

		state.apply(Command::Workspace(Box::new(workspace("a", "Chat A", "/work/a"))));
		assert_eq!(state.composer.text, "");
		assert!(!state.composer_pending);
		assert!(state.rows.is_empty(), "B's rows leave when A takes the window");
		state.set_dialog(Some(question("q-a")));
		assert_eq!(state.editor("note").unwrap().text, "answer A");

		state.apply(Command::SendResult("b".into(), "offline".into()));
		assert!(!state.drafts["b"].pending);
		assert_eq!(state.drafts["b"].composer.text, "draft B", "a refused send keeps the draft");
		state.apply(Command::Tabs(vec![tab("a", "Chat A", "/work/a")], vec![]));
		state.apply(Command::Workspace(Box::new(workspace("b", "Chat B", "/work/b"))));
		state.apply(Command::Workspace(Box::new(workspace("a", "Chat A", "/work/a"))));
		assert!(!state.drafts.contains_key("b"), "a closed tab leaves no draft");
	}

	#[test]
	fn close_is_offered_only_for_an_idle_chat_beside_another() {
		let mut state = State::default();
		state.workspace.tab_id = Some("a".into());
		state.tabs = vec![DesktopTab { id: "a".into(), ..DesktopTab::default() }, DesktopTab {
			id: "b".into(),
			..DesktopTab::default()
		}];
		assert!(tabs::can_close_id(&state, "a"));
		state.busy = true;
		assert!(!tabs::can_close_id(&state, "a"), "a running chat is not closed");
		state.busy = false;
		state.set_dialog(Some(dialog_state().dialog.unwrap()));
		assert!(!tabs::can_close_id(&state, "a"), "a waiting chat is not closed");
		state.set_dialog(None);
		state.tabs[1].busy = true;
		assert!(!tabs::can_close_id(&state, "b"));
		state.tabs.pop();
		assert!(!tabs::can_close_id(&state, "a"), "the last chat has no close control");
	}

	#[test]
	fn a_docked_question_does_not_block_side_tab_switching() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			tab_id: Some("a".into()),
			project_name: "alpha".into(),
			project_path: "/work/alpha".into(),
			active_session_id: "saved-a".into(),
			title: "Alpha chat".into(),
			..DesktopWorkspace::default()
		})));
		state.apply(Command::Tabs(
			vec![
				DesktopTab {
					id: "a".into(),
					session_file: "saved-a".into(),
					title: "Alpha chat".into(),
					project_path: "/work/alpha".into(),
					waiting: true,
					..DesktopTab::default()
				},
				DesktopTab {
					id: "b".into(),
					title: "Beta chat".into(),
					project_path: "/work/beta".into(),
					..DesktopTab::default()
				},
			],
			vec![],
		));
		state.set_dialog(Some(dialog_state().dialog.unwrap()));
		let mut rt = Runtime::new(state, view, (1455.0, 975.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let (x, y) = rt
			.find("side-draft:b")
			.expect("the other chat stays reachable");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.switching, "a waiting question does not pin the window");
	}

	#[test]
	fn keyboard_tab_keys_switch_chats_over_a_question() {
		let mut state = State::default();
		state.workspace.tab_id = Some("a".into());
		state.tabs = vec![DesktopTab { id: "a".into(), ..DesktopTab::default() }, DesktopTab {
			id: "b".into(),
			..DesktopTab::default()
		}];
		state.set_dialog(Some(dialog_state().dialog.unwrap()));
		let mut rt = Runtime::new(state, view, (1280.0, 800.0), Env::new(true, 1.0));
		rt.on_key = Some(shortcut);
		rt.frame(0.0);
		rt.key(KeyEvent { key: Key::Command('2'), mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(rt.state.switching, "a docked question does not swallow the tab key");
	}

	#[test]
	fn a_docked_question_keeps_the_sessions_drawer_reachable() {
		let mut state = dialog_state();
		state.workspace.tab_id = Some("a".into());
		let mut rt = Runtime::new(state, view, (720.0, 700.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let (x, y) = rt.find("sessions-toggle").expect("narrow sessions trigger");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.navigation.overlay.is_some(), "trigger opened the drawer");
		assert!(rt.find("session-drawer").is_some(), "navigation stays reachable");
		rt.key(KeyEvent { key: Key::Escape, mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(rt.find("session-drawer").is_none());
		assert!(rt.state.dialog.is_some(), "closing the drawer keeps the question");
		rt.key(KeyEvent { key: Key::Escape, mods: rune::Mods::default() });
		rt.frame(0.0);
		assert!(rt.state.dialog.is_none(), "Escape still dismisses a docked question");
	}

	#[test]
	fn opening_a_worktree_chat_selects_its_history_row_without_moving_it() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			tab_id: Some("a".into()),
			project_name: "alpha".into(),
			project_path: "/work/alpha".into(),
			active_session_id: "saved-a".into(),
			title: "Alpha chat".into(),
			projects: vec![
				crate::DesktopProject { path: "/work/alpha".into(), label: "Alpha".into() },
				crate::DesktopProject { path: "/work/beta".into(), label: "Beta worktree".into() },
			],
			sessions: vec![
				crate::DesktopSession {
					id: "saved-a".into(),
					label: "Alpha chat".into(),
					project_path: "/work/alpha".into(),
					..crate::DesktopSession::default()
				},
				crate::DesktopSession {
					id: "closed".into(),
					label: "Closed chat".into(),
					project_path: "/work/alpha".into(),
					..crate::DesktopSession::default()
				},
				crate::DesktopSession {
					id: "newer-b".into(),
					label: "Newer Beta chat".into(),
					project_path: "/work/beta".into(),
					..crate::DesktopSession::default()
				},
				crate::DesktopSession {
					id: "saved-b".into(),
					label: "Beta chat".into(),
					project_path: "/work/beta".into(),
					..crate::DesktopSession::default()
				},
			],
			..DesktopWorkspace::default()
		})));
		let alpha = DesktopTab {
			id: "a".into(),
			session_file: "saved-a".into(),
			title: "Alpha chat".into(),
			project_path: "/work/alpha".into(),
			busy: true,
			..DesktopTab::default()
		};
		let beta = DesktopTab {
			id: "b".into(),
			session_file: "saved-b".into(),
			title: "New session".into(),
			project_path: "/work/beta".into(),
			waiting: true,
			..DesktopTab::default()
		};
		state.apply(Command::Tabs(vec![alpha.clone()], vec![]));
		let mut rt = Runtime::new(state, view, (1455.0, 975.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let keys = [
			"side-project:/work/alpha",
			"side-session:saved-a",
			"side-project:/work/beta",
			"side-session:newer-b",
			"side-session:saved-b",
		];
		let before = keys.map(|key| rt.find(key).expect(key).1);
		assert!(
			before.windows(2).all(|pair| pair[0] < pair[1]),
			"chats follow their worktree and history order"
		);
		let (x, y) = rt
			.find("side-session:saved-b")
			.expect("the cross-project chat");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.switching, "selecting another tab starts a switch");

		let initial = rt.state.workspace.clone();
		let mut opening = DesktopWorkspace {
			tab_id: Some("b".into()),
			project_path: "/work/beta".into(),
			active_session_id: "saved-b".into(),
			title: "New session".into(),
			..initial.clone()
		};
		// Opening the transcript made its mtime newer than its sibling's.
		opening.sessions.swap(2, 3);
		rt.update(|s, _| {
			s.apply(Command::Workspace(Box::new(opening)));
			s.apply(Command::Tabs(vec![alpha.clone(), beta], vec![]));
			s.apply(Command::Switching(false));
		});
		rt.frame(0.0);
		assert_eq!(keys.map(|key| rt.find(key).expect(key).1), before);
		let label = rt
			.elements()
			.into_iter()
			.find(|element| element.key.as_deref() == Some("side-session:saved-b"))
			.and_then(|element| element.label)
			.expect("in-place live row");
		assert_eq!(
			label, "Beta chat, Needs input",
			"the saved title and live state stay on the same row"
		);

		let (x, y) = rt
			.find("side-session:saved-a")
			.expect("background chat still in place");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.switching);
		rt.update(|s, _| {
			s.apply(Command::Workspace(Box::new(initial)));
			s.apply(Command::Tabs(vec![alpha], vec![]));
			s.apply(Command::Switching(false));
		});
		rt.frame(0.0);
		assert_eq!(
			keys.map(|key| rt.find(key).expect(key).1),
			before,
			"closing the tab does not move its saved chat"
		);
	}

	#[test]
	fn drafts_stay_under_their_worktrees_and_keep_one_row_when_saved() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			tab_id: Some("draft-a".into()),
			project_path: "/work/alpha".into(),
			projects: vec![
				crate::DesktopProject { path: "/work/alpha".into(), label: "Alpha".into() },
				crate::DesktopProject { path: "/work/beta".into(), label: "Beta worktree".into() },
			],
			..DesktopWorkspace::default()
		})));
		state.apply(Command::Tabs(
			vec![
				DesktopTab {
					id: "draft-a".into(),
					title: "New session".into(),
					project_path: "/work/alpha".into(),
					..Default::default()
				},
				DesktopTab {
					id: "draft-b".into(),
					title: "New session".into(),
					project_path: "/work/beta".into(),
					..Default::default()
				},
				DesktopTab {
					id: "remote".into(),
					title: "Remote chat".into(),
					remote_alias: Some("host".into()),
					..Default::default()
				},
			],
			vec![],
		));
		state
			.composer
			.replace_text("Fix checkout scripts\nMore detail");
		let mut rt = Runtime::new(state, view, (1280.0, 850.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let ys = [
			"side-project:/work/alpha",
			"side-draft:draft-a",
			"side-project:/work/beta",
			"side-draft:draft-b",
			"side-project:ssh:host",
			"side-draft:remote",
		]
		.map(|key| rt.find(key).expect(key).1);
		assert!(ys.windows(2).all(|pair| pair[0] < pair[1]));
		assert!(
			rt.elements().iter().any(|element| {
				element.key.as_deref() == Some("side-draft:draft-a")
					&& element.label.as_deref() == Some("Fix checkout scripts")
			}),
			"typing makes an unsent draft recognizable in the sidebar"
		);

		let mut saved = rt.state.workspace.clone();
		saved.active_session_id = "saved-a".into();
		saved.sessions.push(crate::DesktopSession {
			id: "saved-a".into(),
			label: "Fix checkout scripts".into(),
			project_path: "/work/alpha".into(),
			..Default::default()
		});
		// The active workspace can report a new file before the live tab list
		// catches up.
		rt.update(|s, _| s.apply(Command::Workspace(Box::new(saved))));
		rt.frame(0.0);
		assert!(rt.find("side-draft:draft-a").is_none());
		assert_eq!(rt.find("side-session:saved-a").expect("saved session").1, ys[1]);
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
			s.apply(Command::SettingsStatus(
				"This setting is overridden by project config.".into(),
				None,
			));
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

	#[test]
	fn settings_offers_to_move_into_its_own_window() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace::default())));
		state.settings = Some(settings::Screen::default());
		let mut rt = Runtime::new(state, view, (960.0, 720.0), Env::new(false, 1.0));
		rt.frame(0.0);
		assert!(rt.find("settings-open-window").is_some());
		assert!(rt.find("settings-window").is_some());
	}

	#[test]
	fn the_detached_settings_window_hides_the_affordance_and_survives_a_project_open() {
		let mut state = State::default();
		state.settings = Some(settings::Screen::default());
		state.settings_detached = true;
		state.pending_focus = Some(settings::FOCUS);
		let mut rt = Runtime::new(state, view, (960.0, 720.0), Env::new(false, 1.0));
		rt.frame(0.0);
		assert!(rt.find("settings-window").is_some());
		assert!(rt.find("settings-open-window").is_none());
		assert!(rt.find("settings-back").is_some());
		rt.update(|s, _| {
			s.apply(Command::Workspace(Box::new(DesktopWorkspace {
				opened_project: "/tmp/project".into(),
				..DesktopWorkspace::default()
			})));
		});
		assert!(
			rt.state.settings.is_some(),
			"opening a project reveals the main workspace without leaving Settings"
		);
	}

	#[test]
	fn opening_settings_in_a_window_falls_back_to_the_page_without_one() {
		let state = State::default();
		let mut rt = Runtime::new(state, view, (960.0, 720.0), Env::new(false, 1.0));
		rt.update(|s, tx| s.open_settings_window(tx));
		rt.frame(0.0);
		assert!(rt.find("settings-search").is_some());
		assert!(rt.find("settings-open-window").is_some());
	}

	#[test]
	fn searching_for_server_opens_its_page_before_related_extension_results() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::default()));
		let mut rt = Runtime::new(state, view, (520.0, 580.0), Env::new(true, 1.0));
		rt.update(|s, tx| s.open_settings_from("composer", tx));
		rt.frame(0.0);
		let (x, y) = rt
			.find(settings::FOCUS)
			.expect("settings search on a narrow window");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.key(KeyEvent::from(Key::Text("server".into())));
		rt.frame(0.0);
		rt.key(KeyEvent::from(Key::Enter));
		rt.frame(0.0);
		assert!(rt.find("settings-server-page").is_some());
		assert!(rt.find("settings-extensions-page").is_none());
	}
}
