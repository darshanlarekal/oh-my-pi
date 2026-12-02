use std::path::PathBuf;

use rune::{
	El, FileDialogOptions, Key, Mods, TextEdit, Tx, col, el, row, spacer, text, text_input,
};
use rune_kit::Kit;

use super::{State, button, home, transition_blocked};
use crate::view::style::{UI, UI_MED};

const INPUT: &str = "project-path-input";
const ERROR: &str = "project-path-error";
const INSTRUCTIONS: &str = "project-path-instructions";
const TITLE: rune::TextStyle = rune::TextStyle::new(16.0, 550.0).lh(24.0);

#[derive(Clone, Copy)]
enum Phase {
	Choosing,
	Editing,
	Opening { from_editor: bool },
}

pub(super) struct ProjectOpen {
	phase:  Phase,
	error:  String,
	origin: Option<&'static str>,
}

impl ProjectOpen {
	pub(super) fn fail(&mut self, message: &str) -> bool {
		if !matches!(self.phase, Phase::Opening { .. }) {
			return false;
		}
		self.edit_with_error(message);
		true
	}

	fn edit_with_error(&mut self, message: &str) {
		self.phase = Phase::Editing;
		self.error.clear();
		self.error.push_str(message);
	}
}

pub(super) fn open(s: &mut State, tx: &mut Tx, origin: Option<&'static str>) {
	if transition_blocked(s) {
		return;
	}
	let directory = if s.navigation.home {
		s.navigation
			.home_project
			.as_deref()
			.unwrap_or(&s.workspace.project_path)
	} else {
		&s.workspace.project_path
	};
	let options = FileDialogOptions {
		title: "Open project".into(),
		directory: (!directory.is_empty()).then(|| PathBuf::from(directory)),
		..Default::default()
	};
	s.navigation.overlay = None;
	s.picker = None;
	s.navigation.project_path_input = TextEdit::new("");
	s.navigation.project_open =
		Some(ProjectOpen { phase: Phase::Choosing, error: String::new(), origin });
	tx.open_folder(options, |s: &mut State, result, tx| {
		if s.dialog.is_some() || s.closing {
			dismiss(s, tx);
			return;
		}
		let Some(open) = s.navigation.project_open.as_mut() else {
			return;
		};
		match result {
			Ok(Some(path)) => match path.into_os_string().into_string() {
				Ok(path) => {
					s.navigation.project_path_input.replace_text(path);
					request(s, tx, false);
				},
				Err(_) => {
					open.edit_with_error("Choose a folder with a valid Unicode path.");
					tx.focus_when_shown(INPUT, tx.by_keys());
				},
			},
			Ok(None) => dismiss(s, tx),
			Err(_) => {
				open.phase = Phase::Editing;
				tx.focus_when_shown(INPUT, tx.by_keys());
			},
		}
	});
}

fn request(s: &mut State, tx: &mut Tx, from_editor: bool) {
	let Some(open) = s.navigation.project_open.as_mut() else {
		return;
	};
	if !matches!(open.phase, Phase::Choosing | Phase::Editing) || s.dialog.is_some() || s.closing {
		return;
	}
	let path = s.navigation.project_path_input.text.as_str();
	if path.is_empty() || path.chars().any(char::is_control) {
		open.edit_with_error(if path.is_empty() {
			"Enter a local folder path."
		} else {
			"Remove line breaks and other control characters from the path."
		});
		tx.focus(INPUT, tx.by_keys());
		return;
	}
	let path = path.to_owned();
	open.error.clear();
	open.phase = Phase::Opening { from_editor };
	s.emit("project-open", path, Vec::new());
}

fn dismiss(s: &mut State, tx: &mut Tx) {
	let Some(open) = s.navigation.project_open.as_ref() else {
		return;
	};
	if matches!(open.phase, Phase::Opening { .. }) {
		return;
	}
	let origin = open.origin;
	s.navigation.project_open = None;
	if s.dialog.is_none() {
		let target = origin.unwrap_or_else(|| {
			if s.settings.is_some() {
				crate::view::settings::FOCUS
			} else if s.navigation.home {
				home::SEARCH
			} else {
				"composer"
			}
		});
		tx.return_focus(target, tx.by_keys());
	}
}

pub(super) fn overlay(s: &State, kit: &Kit) -> Option<El> {
	let open = s.navigation.project_open.as_ref()?;
	let pending = match open.phase {
		Phase::Choosing | Phase::Opening { from_editor: false } => return None,
		Phase::Editing => false,
		Phase::Opening { from_editor: true } => true,
	};
	let invalid = !open.error.is_empty();
	let field = text_input(&s.navigation.project_path_input, UI)
		.key(INPUT)
		.label_static("Folder path")
		.described_by(if invalid { ERROR } else { INSTRUCTIONS })
		.invalid(invalid)
		.single_line()
		.spellcheck(false)
		.w_full()
		.min_w(0.0)
		.h(24.0)
		.color(kit.c.text_base)
		.caret(kit.c.text_base, kit.selection())
		.disabled(pending)
		.autofocus()
		.on_edit(|s: &mut State| &mut s.navigation.project_path_input)
		.on_input_change(|s: &mut State, _| {
			if let Some(open) = s.navigation.project_open.as_mut() {
				open.error.clear();
			}
		})
		.on_input_key(|s: &mut State, event, tx| {
			if event.key != Key::Enter || event.mods != Mods::default() {
				return false;
			}
			request(s, tx, true);
			true
		});
	let control = |key, label| {
		let item = button(kit, key).h(32.0).px(12.0).label_static(label).child(
			text(label)
				.font(UI_MED)
				.color(kit.c.text_base)
				.a11y_hidden(),
		);
		if pending {
			item.disabled(true).opacity(0.55)
		} else {
			item
		}
	};
	let panel = col()
		.key("open-project-dialog")
		.role("dialog")
		.label_static("Open project")
		.modal_tx(false, dismiss)
		.w_full()
		.max_w(456.0)
		.padding(20.0)
		.gap(12.0)
		.radius(kit.radius.lg)
		.fill(kit.c.bg_base)
		.child(
			text("Open project")
				.role("heading")
				.font(TITLE)
				.color(kit.c.text_base),
		)
		.child(
			text("Enter an absolute folder path or one starting with ~/.")
				.key(INSTRUCTIONS)
				.font(UI)
				.color(kit.c.text_muted)
				.w_full()
				.wrap(),
		)
		.child(
			col()
				.w_full()
				.gap(6.0)
				.child(
					text("Folder path")
						.font(UI_MED)
						.color(kit.c.text_base)
						.a11y_hidden(),
				)
				.child(
					row()
						.w_full()
						.h(36.0)
						.px(9.0)
						.center_y()
						.radius(kit.radius.md)
						.fill(kit.c.layer_01)
						.border(
							1.0,
							if invalid {
								kit.c.danger.fg
							} else {
								kit.c.border_base
							},
						)
						.focus_within_ring(1.0, -1.0, kit.c.border_focus)
						.child(field),
				)
				.children(invalid.then(|| {
					text(open.error.as_str())
						.key(ERROR)
						.role("alert")
						.font(UI)
						.color(kit.c.danger.fg)
						.w_full()
						.wrap_anywhere()
						.max_lines(4)
				})),
		)
		.child(
			row()
				.w_full()
				.center_y()
				.gap(8.0)
				.children(pending.then(|| {
					text("Opening project…")
						.role("status")
						.font(UI)
						.color(kit.c.text_muted)
				}))
				.child(spacer())
				.child(control("project-path-cancel", "Cancel").on_press_tx(dismiss))
				.child(
					control("project-path-open", "Open project")
						.fill(kit.c.layer_03)
						.on_press_tx(|s: &mut State, tx| request(s, tx, true)),
				),
		);
	Some(
		el()
			.key("open-project-layer")
			.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
			.center()
			.px(16.0)
			.fill(kit.c.scrim)
			.child(kit.elevate(panel, &kit.elevation.overlay)),
	)
}

#[cfg(test)]
mod tests {
	use rune::{Env, KeyEvent, Runtime};

	use super::*;
	use crate::Command;

	#[test]
	fn folder_rejected_by_worker_keeps_unicode_path_available_to_edit_or_cancel() {
		let mut state = State::default();
		state.navigation.home = true;
		let mut rt = Runtime::new(state, crate::view::view, (720.0, 560.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let (x, y) = rt.find("home-add-project").expect("Open project button");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		let path = "/tmp/作業-🦀";
		rt.resolve_file_dialog(Some(PathBuf::from(path))).unwrap();
		rt.frame(0.0);

		rt.state
			.apply(Command::ProjectOpenError("That folder cannot be entered.".into()));
		rt.invalidate();
		rt.frame(0.0);
		assert!(rt.find(ERROR).is_some());
		assert_eq!(rt.state.navigation.project_path_input.text, path);
		assert!(
			rt.elements()
				.iter()
				.any(|el| { el.focused && el.key.as_deref() == Some(INPUT) })
		);

		rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
		rt.frame(0.0);
		assert!(rt.find("open-project-dialog").is_none());
		assert!(!rt.state.navigation.project_dialog_active());
		assert!(rt.state.navigation.home_project.is_none());
	}
}
