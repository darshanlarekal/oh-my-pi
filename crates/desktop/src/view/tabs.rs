//! Window tabs: the chats the coordinator keeps open in this window.
//!
//! Only the selected chat receives live publications. Everything the user
//! typed or opened in another chat waits here until that tab is selected, and
//! a receipt that arrives while the user is elsewhere settles the stored
//! draft instead of the visible one.

use std::collections::HashMap;

use rune::{Icon, TextEdit, Tx};
use rune_theme_opencode::icons;

use super::{FieldEdit, State, composer, navigation, side_questions, terminal, timeline};
use crate::DesktopTab;

/// Nothing of a background chat is visible; it waits in its own tab.
pub(super) struct Draft {
	pub(super) composer:       TextEdit,
	pub(super) attachments:    composer::Attachments,
	pub(super) pending:        bool,
	pub(super) dialog_id:      String,
	pub(super) editors:        Vec<FieldEdit>,
	pub(super) terminal:       Option<terminal::TerminalPane>,
	pub(super) side_questions: side_questions::Pane,
	pub(super) reading:        timeline::Reading,
}

pub(super) type Drafts = HashMap<String, Draft>;

/// Put the visible chat's editable state aside before another chat takes the
/// window. A chat that has already left the coordinator's tab list is dropped
/// instead of leaving an unreachable draft behind.
pub(super) fn stash(s: &mut State) {
	let Some(id) = s.workspace.tab_id.clone() else {
		return;
	};
	let draft = Draft {
		composer:       std::mem::replace(&mut s.composer, TextEdit::new("")),
		attachments:    std::mem::take(&mut s.attachments),
		pending:        std::mem::take(&mut s.composer_pending),
		dialog_id:      std::mem::take(&mut s.dialog_id),
		editors:        std::mem::take(&mut s.editors),
		terminal:       Some(std::mem::take(&mut s.terminal)),
		side_questions: std::mem::take(&mut s.side_questions),
		reading:        std::mem::take(&mut s.reading),
	};
	if !s.tabs.is_empty() && !listed(s, &id) {
		return;
	}
	s.drafts.insert(id, draft);
}

/// Bring a chat's draft back after the workspace snapshot selected it.
pub(super) fn restore(s: &mut State, id: &str) {
	let Some(draft) = s.drafts.remove(id) else {
		return;
	};
	s.composer = draft.composer;
	s.attachments = draft.attachments;
	s.composer_pending = draft.pending;
	s.dialog_id = draft.dialog_id;
	s.editors = draft.editors;
	s.terminal = draft.terminal.unwrap_or_default();
	s.side_questions = draft.side_questions;
	s.reading = draft.reading;
	s.dialog_error.clear();
}

/// The coordinator replaced the conversation behind the same tab (a resume in
/// place); nothing typed for the old conversation may bleed into the new one.
pub(super) fn discard(s: &mut State) {
	if let Some(id) = s.workspace.tab_id.clone() {
		let _ = s.drafts.remove(&id);
	}
	s.composer.replace_text("");
	s.attachments = composer::Attachments::default();
	s.composer_pending = false;
	s.dialog_id.clear();
	s.editors.clear();
	s.dialog = None;
	s.dialog_error.clear();
	s.side_questions = side_questions::Pane::default();
	s.reading = timeline::Reading::default();
}

pub(super) fn apply(s: &mut State, open: Vec<DesktopTab>, closed: Vec<DesktopTab>) {
	s.tabs = open;
	s.closed_tabs = closed;
	prune(s);
}

fn listed(s: &State, id: &str) -> bool {
	s.tabs.iter().chain(&s.closed_tabs).any(|tab| tab.id == id)
}

/// A closed chat retains only its recoverable composer, not live shell or
/// dialog state.
pub(super) fn prune(s: &mut State) {
	if s.tabs.is_empty() && s.closed_tabs.is_empty() {
		return;
	}
	let current = s.workspace.tab_id.as_deref();
	let open = &s.tabs;
	let closed = &s.closed_tabs;
	s.drafts.retain(|id, draft| {
		if Some(id.as_str()) == current || open.iter().any(|tab| tab.id == *id) {
			return true;
		}
		if !closed.iter().any(|tab| tab.id == *id)
			|| (draft.composer.text.trim().is_empty() && draft.attachments.is_empty())
		{
			return false;
		}
		draft.pending = false;
		draft.dialog_id.clear();
		draft.editors.clear();
		draft.terminal = None;
		draft.side_questions = side_questions::Pane::default();
		draft.reading = timeline::Reading::default();
		true
	});
}

/// The worker admitted or refused a send that was started in `tab_id`.
pub(super) fn finish_send(s: &mut State, tab_id: &str, error: &str) {
	let Some(draft) = s.drafts.get_mut(tab_id) else {
		return;
	};
	draft.pending = false;
	if error.trim().is_empty() {
		draft.composer.replace_text("");
		draft.attachments.clear();
	} else {
		draft.attachments.note(format!("Message not sent: {error}"));
	}
}

pub(super) fn is_current(s: &State, tab: &DesktopTab) -> bool {
	s.workspace.tab_id.as_deref() == Some(tab.id.as_str())
}

/// Nonempty composer text, or an empty string for an attachment-only draft.
pub(super) fn draft_text<'a>(s: &'a State, tab: &DesktopTab) -> Option<&'a str> {
	let (text, attachments) = if is_current(s, tab) {
		(&s.composer.text, &s.attachments)
	} else {
		let draft = s.drafts.get(&tab.id)?;
		(&draft.composer.text, &draft.attachments)
	};
	let text = text.trim();
	(!text.is_empty() || !attachments.is_empty()).then_some(text)
}

pub(super) fn cycle(s: &mut State, tx: &mut Tx, backwards: bool) {
	let len = s.tabs.len();
	if len < 2 {
		return;
	}
	let current = s.tabs.iter().position(|tab| is_current(s, tab));
	let index = match current {
		Some(index) if backwards => (index + len - 1) % len,
		Some(index) => (index + 1) % len,
		None if backwards => len - 1,
		None => 0,
	};
	navigation::select_tab_index(s, tx, index);
}

pub(super) fn reopen(s: &mut State, id: &str) {
	if !s.closed_tabs.is_empty() && !navigation::switch_blocked(s) {
		s.open_session_reference("reopen-tab", id);
	}
}

/// The title shown for a tab. The selected chat's live snapshot is newer than
/// the coordinator's row, and an unnamed chat still needs a readable name.
pub(super) fn title<'a>(s: &'a State, tab: &'a DesktopTab) -> &'a str {
	let live = is_current(s, tab)
		.then(|| s.workspace.title.as_str())
		.filter(|title| !title.trim().is_empty());
	let saved = (!tab.session_file.is_empty())
		.then(|| {
			s.workspace
				.sessions
				.iter()
				.find(|session| session.id == tab.session_file)
		})
		.flatten()
		.map(|session| session.label.as_str())
		.filter(|label| !label.trim().is_empty());
	live
		.or_else(|| (!tab.title.trim().is_empty()).then(|| tab.title.as_str()))
		.or(saved)
		.unwrap_or("Untitled chat")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
	Running,
	NeedsInput,
	Unread,
}

impl Status {
	pub(super) const fn label(self) -> &'static str {
		match self {
			Self::Running => "Running",
			Self::NeedsInput => "Needs input",
			Self::Unread => "Unread",
		}
	}

	pub(super) const fn icon(self) -> &'static Icon {
		match self {
			Self::Running => &icons::OUTLINE_ROTATE_CLOCKWISE,
			Self::NeedsInput => &icons::CIRCLE_EXCLAMATION,
			Self::Unread => &icons::NOTIFICATIONS,
		}
	}
}

/// Waiting outranks work, and work outranks an unread answer. The selected
/// chat's local state is fresher than the last coordinator row.
pub(super) fn status(s: &State, tab: &DesktopTab) -> Option<Status> {
	let current = is_current(s, tab);
	if tab.waiting || (current && s.dialog.is_some()) {
		Some(Status::NeedsInput)
	} else {
		let side = if current {
			Some(&s.side_questions)
		} else {
			s.drafts.get(&tab.id).map(|draft| &draft.side_questions)
		};
		if tab.busy || (current && s.busy) || side.is_some_and(side_questions::Pane::is_running) {
			Some(Status::Running)
		} else if tab.unread || side.is_some_and(side_questions::Pane::is_unread) {
			Some(Status::Unread)
		} else {
			None
		}
	}
}

/// Closing is offered only for an idle chat with another tab to fall back to.
/// A running chat or a pending question leaves the control out.
pub(super) fn can_close(s: &State, tab: &DesktopTab) -> bool {
	s.tabs.len() > 1
		&& (tab.remote_alias.is_some()
			|| s
				.tabs
				.iter()
				.any(|other| other.id != tab.id && other.remote_alias.is_none()))
		&& !s.closing
		&& !tab.busy
		&& !tab.waiting
		&& !(is_current(s, tab)
			&& (s.busy || s.dialog.is_some() || s.composer_pending || s.switching))
}

pub(super) fn can_close_id(s: &State, id: &str) -> bool {
	s.tabs
		.iter()
		.find(|tab| tab.id == id)
		.is_some_and(|tab| can_close(s, tab))
}

pub(super) fn close(s: &mut State, id: &str) {
	if can_close_id(s, id) && !navigation::switch_blocked(s) {
		s.emit("close-tab", id.to_owned(), Vec::new());
	}
}
