//! The session menu shared by Home, the Inbox, the project sidebar and the
//! transcript header, plus its rename dialog and the staged action notice.

use rune::{
	El, FileDialogOptions, Icon, Key, Mods, TextEdit, TextStyle, Tx, col, el, icon, row, spacer,
	text, text_input,
};
use rune_kit::{Kit, Placement, popover};
use rune_theme_opencode::icons;

use super::{State, button};
use crate::{
	DesktopAnswer,
	view::{
		commands,
		style::{UI, UI_MED},
	},
};

pub(super) const BUTTON: &str = "session-actions";
const MENU: &str = "session-menu";
const MENU_POINT: &str = "session-menu-point";
const RENAME: &str = "session-rename-dialog";
const RENAME_INPUT: &str = "session-rename-input";
const RENAME_ERROR: &str = "session-rename-error";
const NOTICE: &str = "session-action-notice";
const NOTICE_TEXT: &str = "session-action-notice-text";
const NOTICE_CLOSE: &str = "session-action-notice-close";
const TITLE: TextStyle = TextStyle::new(16.0, 550.0).lh(24.0);

#[derive(Clone)]
struct Target {
	file:       String,
	title:      String,
	session_id: String,
	project:    String,
	pinned:     bool,
	archived:   bool,
	active:     bool,
}

pub(super) struct Menu {
	target:       Target,
	anchor:       String,
	point:        Option<(f32, f32)>,
	focus_return: String,
	copy:         bool,
}

pub(super) struct Rename {
	target:       Target,
	text:         TextEdit,
	error:        String,
	focus_return: String,
	pending:      bool,
}

/// The transcript header's session menu trigger. Empty for a draft with no
/// saved transcript, so no inert control appears.
pub(super) fn actions(s: &State, kit: &Kit) -> El {
	let file = s.workspace.active_session_id.clone();
	if file.is_empty() || s.is_draft() {
		return el();
	}
	let title = super::session_label(s).to_owned();
	let open = s
		.navigation
		.session_menu
		.as_ref()
		.is_some_and(|menu| menu.target.file == file);
	super::transition_button(
		button(kit, BUTTON)
			.size(28.0, 28.0)
			.center()
			.label_static("Session actions")
			.help("Session actions")
			.has_popup(rune::HasPopup::Menu)
			.controls(MENU)
			.expanded(open)
			.child(
				icon(&icons::OUTLINE_DOTS, 16.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.on_press_tx(move |s: &mut State, tx| {
				let point = tx.press_point().map(|p| (p.window_x, p.window_y));
				open_for(s, tx, &file, &title, BUTTON.to_owned(), point, BUTTON);
			}),
		s,
	)
}

/// Open the menu for a verified saved file. `anchor` is the key of the row or
/// header button the surface follows; `focus_return` receives focus on close.
pub(super) fn open_for(
	s: &mut State,
	tx: &mut Tx,
	file: &str,
	title: &str,
	anchor: String,
	point: Option<(f32, f32)>,
	focus_return: &str,
) {
	if file.is_empty()
		|| s.dialog.is_some()
		|| s.closing
		|| s.switching
		|| s.navigation.rename.is_some()
		|| s.navigation.pending.is_some()
	{
		return;
	}
	let row = s
		.workspace
		.sessions
		.iter()
		.find(|session| session.id == file);
	let active = s.workspace.active_session_id == file;
	let target = Target {
		file:       file.to_owned(),
		title:      title.to_owned(),
		session_id: if active {
			s.workspace.session_id.clone()
		} else {
			row.map_or_else(String::new, |session| session.session_id.clone())
		},
		project:    if active {
			s.workspace.project_path.clone()
		} else {
			row.map_or_else(String::new, |session| session.project_path.clone())
		},
		pinned:     row.is_some_and(|session| session.pinned),
		archived:   row.is_some_and(|session| session.archived),
		active:     active && !s.is_draft(),
	};
	s.navigation.overlay = None;
	s.navigation.session_menu =
		Some(Menu { target, anchor, point, focus_return: focus_return.to_owned(), copy: false });
	tx.focus_when_shown("session-menu-rename", tx.by_keys());
}

pub(super) fn session_action_active(navigation: &super::Navigation) -> bool {
	navigation.session_menu.is_some() || navigation.rename.is_some() || navigation.pending.is_some()
}

pub(super) fn finish(navigation: &mut super::Navigation, message: &str) {
	if navigation
		.rename
		.as_ref()
		.is_some_and(|rename| rename.pending)
	{
		navigation.pending = None;
		if message.is_empty() {
			navigation.rename = None;
			navigation.action_error.clear();
		} else if let Some(rename) = navigation.rename.as_mut() {
			rename.pending = false;
			rename.error.clear();
			rename.error.push_str(message);
		}
		return;
	}
	navigation.pending = None;
	navigation.action_error.clear();
	if !message.is_empty() {
		navigation.action_error.push_str(message);
	}
}

pub(super) fn modal(s: &State, kit: &Kit) -> Option<El> {
	if s.navigation.rename.is_some() {
		return Some(rename_overlay(s, kit));
	}
	s.navigation.session_menu.as_ref()?;
	Some(menu_overlay(s, kit))
}

pub(super) fn notice_overlay(s: &State, kit: &Kit) -> Option<El> {
	notice(s, kit)
}

pub(super) fn file_archive(s: &mut State, file: &str, archived: bool) {
	s.navigation.session_menu = None;
	s.navigation.pending = Some(if archived {
		"Archiving…"
	} else {
		"Restoring…"
	});
	s.emit("session-archive", file, vec![DesktopAnswer {
		id:    "value".to_owned(),
		value: archived.to_string(),
	}]);
}

fn menu_overlay(s: &State, kit: &Kit) -> El {
	let Some(menu) = s.navigation.session_menu.as_ref() else {
		return el();
	};
	let target = &menu.target;
	let panel = col()
		.key(MENU)
		.role("menu")
		.label_static("Session actions")
		.w(208.0)
		.padding(4.0)
		.radius(kit.radius.lg)
		.fill(kit.c.bg_base)
		.border(1.0, kit.c.border_base)
		.focus_group()
		.modal_tx(true, dismiss_menu);
	let panel = if menu.copy {
		copy_panel(panel, kit, target)
	} else {
		let pin_target = target.clone();
		let archive_target = target.clone();
		let export_target = target.clone();
		let pin_focus = menu.focus_return.clone();
		let archive_focus = pin_focus.clone();
		let export_focus = pin_focus.clone();
		panel
			.child(
				item(kit, "session-menu-rename", "Rename…", &icons::PENCIL_LINE, true)
					.on_press_tx(|s: &mut State, tx| start_rename(s, tx)),
			)
			.children((target.active && commands::can_regenerate_title(s)).then(|| {
				let focus = menu.focus_return.clone();
				item(
					kit,
					"session-menu-regenerate-title",
					"Regenerate title",
					&icons::OUTLINE_ROTATE_CLOCKWISE,
					true,
				)
				.on_press_tx(move |s: &mut State, tx| {
					s.navigation.session_menu = None;
					commands::regenerate_title(s);
					tx.focus_when_shown(focus.as_str(), tx.by_keys());
				})
			}))
			.child(
				item(
					kit,
					"session-menu-pin",
					if target.pinned { "Unpin" } else { "Pin" },
					&icons::CHECK,
					true,
				)
				.on_press_tx(move |s: &mut State, tx| {
					let pinned = !pin_target.pinned;
					s.navigation.session_menu = None;
					s.navigation.pending = Some(if pinned { "Pinning…" } else { "Unpinning…" });
					s.emit("session-pin", pin_target.file.clone(), vec![DesktopAnswer {
						id:    "value".to_owned(),
						value: pinned.to_string(),
					}]);
					tx.focus_when_shown(pin_focus.as_str(), tx.by_keys());
				}),
			)
			.child(
				item(
					kit,
					"session-menu-archive",
					if target.archived {
						"Restore"
					} else {
						"Archive"
					},
					if target.archived {
						&icons::OUTLINE_ROTATE_CLOCKWISE
					} else {
						&icons::ARCHIVE
					},
					true,
				)
				.on_press_tx(move |s: &mut State, tx| {
					file_archive(s, &archive_target.file, !archive_target.archived);
					tx.focus_when_shown(archive_focus.as_str(), tx.by_keys());
				}),
			)
			.children(target.active.then(|| {
				col()
					.w_full()
					.child(separator(kit))
					.child(
						item(kit, "session-menu-fork", "Fork session…", &icons::FORK, !s.busy)
							.on_press_tx(|s: &mut State, tx| {
								s.navigation.reveal_session();
								commands::fork_picker(s, tx, BUTTON);
							}),
					)
					.child(
						item(kit, "session-menu-export", "Export HTML…", &icons::DOWNLOAD, true)
							.on_press_tx(move |s: &mut State, tx| {
								let file = export_target.file.clone();
								let options = FileDialogOptions {
									title: "Export session HTML".to_owned(),
									file_name: Some(export_name(&export_target.title)),
									..Default::default()
								};
								s.navigation.session_menu = None;
								let return_focus = export_focus.clone();
								tx.save_file(options, move |s: &mut State, result, tx| match result {
									Ok(Some(path)) => match path.into_os_string().into_string() {
										Ok(path) => {
											s.navigation.pending = Some("Exporting…");
											s.emit("session-export", file.clone(), vec![DesktopAnswer {
												id:    "path".to_owned(),
												value: path,
											}]);
										},
										Err(_) => {
											// No usable native path: the host's
											// absolute-path fallback asks.
											s.navigation.pending = Some("Exporting…");
											s.emit("session-export", file.clone(), Vec::new());
										},
									},
									Ok(None) => tx.focus_when_shown(return_focus, tx.by_keys()),
									Err(_) => {
										// The platform has no Save dialog: the host
										// presents its path field.
										s.navigation.pending = Some("Exporting…");
										s.emit("session-export", file.clone(), Vec::new());
									},
								});
							}),
					)
			}))
			.child(separator(kit))
			.child(
				item(kit, "session-menu-copy", "Copy", &icons::COPY, true)
					.has_popup(rune::HasPopup::Menu)
					.child(
						icon(&icons::CHEVRON_RIGHT, 14.0)
							.a11y_hidden()
							.color(kit.c.icon_muted),
					)
					.on_press_tx(|s: &mut State, tx| set_copy_menu(s, tx, true)),
			)
	};
	let surface = kit.elevate(panel, &kit.elevation.floating);
	match menu.point {
		Some((x, y)) => el()
			.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
			.child(
				el()
					.key(MENU_POINT)
					.absolute(x, y)
					.size(0.0, 0.0)
					.a11y_hidden(),
			)
			.child(popover::anchored(kit, surface, MENU_POINT, Placement::BottomStart, 4.0)),
		None => popover::anchored(kit, surface, menu.anchor.as_str(), Placement::BottomEnd, 4.0),
	}
}

fn set_copy_menu(s: &mut State, tx: &mut Tx, copy: bool) {
	let Some(menu) = s.navigation.session_menu.as_mut() else {
		return;
	};
	menu.copy = copy;
	let focus = if copy {
		"session-menu-copy-back"
	} else {
		"session-menu-copy"
	};
	tx.focus_when_shown(focus, tx.by_keys());
}

fn copy_panel(panel: El, kit: &Kit, target: &Target) -> El {
	let mut panel = panel
		.label_static("Copy session details")
		.child(
			item(kit, "session-menu-copy-back", "Back", &icons::ARROW_LEFT, true)
				.on_press_tx(|s: &mut State, tx| set_copy_menu(s, tx, false)),
		)
		.child(separator(kit));
	for (key, label, value) in [
		("session-menu-copy-id", "Session ID", &target.session_id),
		("session-menu-copy-title", "Session title", &target.title),
		("session-menu-copy-project", "Project folder", &target.project),
	] {
		if !value.is_empty() {
			let value = value.clone();
			panel = panel.child(item(kit, key, label, &icons::COPY, true).on_press_tx(
				move |s: &mut State, tx| {
					tx.copy(value.as_str());
					dismiss_menu(s, tx);
				},
			));
		}
	}
	if let Some(link) = commands::session_link(&target.session_id, None) {
		panel = panel.child(
			item(kit, "session-menu-copy-link", "Session link", &icons::LINK, true).on_press_tx(
				move |s: &mut State, tx| {
					tx.copy(link.as_str());
					dismiss_menu(s, tx);
				},
			),
		);
	}
	panel
}

fn export_name(title: &str) -> String {
	let name: String = title
		.chars()
		.map(|c| match c {
			'/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
			c if c.is_control() => ' ',
			c => c,
		})
		.collect();
	let name = name.trim().trim_matches('.').trim();
	let mut name = name.chars().take(80).collect::<String>();
	if name.is_empty() {
		name.push_str("session");
	}
	name.push_str(".html");
	name
}

fn item(kit: &Kit, key: &'static str, label: &str, glyph: &'static Icon, enabled: bool) -> El {
	let row = button(kit, key)
		.role("menuitem")
		.h(28.0)
		.w_full()
		.px(8.0)
		.gap(8.0)
		.label(label.to_owned())
		.child(icon(glyph, 16.0).color(kit.c.icon_muted).a11y_hidden())
		.child(text(label).font(UI).color(if enabled {
			kit.c.text_base
		} else {
			kit.c.text_faint
		}));
	if enabled {
		row
	} else {
		row.disabled(true).opacity(0.55)
	}
}

fn separator(kit: &Kit) -> El {
	el().h(1.0).w_full().my(3.0).fill(kit.c.border_muted)
}

fn dismiss_menu(s: &mut State, tx: &mut Tx) {
	let Some(menu) = s.navigation.session_menu.take() else {
		return;
	};
	tx.return_focus(menu.focus_return, tx.by_keys());
}

fn start_rename(s: &mut State, tx: &mut Tx) {
	let Some(menu) = s.navigation.session_menu.take() else {
		return;
	};
	s.navigation.overlay = None;
	let title = menu.target.title.clone();
	s.navigation.rename = Some(Rename {
		target:       menu.target,
		text:         TextEdit::new(title),
		error:        String::new(),
		focus_return: menu.focus_return,
		pending:      false,
	});
	tx.focus_when_shown(RENAME_INPUT, tx.by_keys());
}

fn rename_overlay(s: &State, kit: &Kit) -> El {
	let Some(rename) = s.navigation.rename.as_ref() else {
		return el();
	};
	let pending = rename.pending;
	let invalid = !rename.error.is_empty();
	let field = text_input(&rename.text, UI)
		.key(RENAME_INPUT)
		.label_static("Session name")
		.described_by(if invalid { RENAME_ERROR } else { "" })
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
		.on_edit(|s: &mut State| &mut s.navigation.rename.as_mut().expect("rename").text)
		.on_input_change(|s: &mut State, _| {
			if let Some(rename) = s.navigation.rename.as_mut() {
				rename.error.clear();
			}
		})
		.on_input_key(|s: &mut State, event, tx| {
			if event.key != Key::Enter || event.mods != Mods::default() {
				return false;
			}
			submit(s, tx);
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
		.key(RENAME)
		.role("dialog")
		.label_static("Rename session")
		.modal_tx(false, |s: &mut State, tx| dismiss_rename(s, tx))
		.w_full()
		.max_w(432.0)
		.padding(20.0)
		.gap(12.0)
		.radius(kit.radius.lg)
		.fill(kit.c.bg_base)
		.child(
			text("Rename session")
				.role("heading")
				.font(TITLE)
				.color(kit.c.text_base),
		)
		.child(
			col()
				.w_full()
				.gap(6.0)
				.child(
					text("Session name")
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
					text(rename.error.as_str())
						.key(RENAME_ERROR)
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
					text("Saving…")
						.role("status")
						.font(UI)
						.color(kit.c.text_muted)
				}))
				.child(spacer())
				.child(
					control("session-rename-cancel", "Cancel")
						.on_press_tx(|s: &mut State, tx| dismiss_rename(s, tx)),
				)
				.child(
					control("session-rename-save", "Save")
						.fill(kit.c.layer_03)
						.on_press_tx(|s: &mut State, tx| submit(s, tx)),
				),
		);
	el()
		.key("session-rename-layer")
		.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
		.center()
		.px(16.0)
		.fill(kit.c.scrim)
		.child(kit.elevate(panel, &kit.elevation.overlay))
}

fn submit(s: &mut State, tx: &mut Tx) {
	let Some(rename) = s.navigation.rename.as_mut() else {
		return;
	};
	if rename.pending {
		return;
	}
	let title = rename.text.text.trim().to_owned();
	if title.is_empty() {
		rename.error.clear();
		rename.error.push_str("Enter a session name.");
		tx.focus(RENAME_INPUT, tx.by_keys());
		return;
	}
	if title.chars().any(|c| c.is_control()) {
		rename.error.clear();
		rename
			.error
			.push_str("Remove line breaks and other control characters from the name.");
		tx.focus(RENAME_INPUT, tx.by_keys());
		return;
	}
	if title == rename.target.title {
		dismiss_rename(s, tx);
		return;
	}
	let file = rename.target.file.clone();
	rename.pending = true;
	rename.error.clear();
	s.emit("session-rename", file, vec![DesktopAnswer { id: "value".to_owned(), value: title }]);
}

fn dismiss_rename(s: &mut State, tx: &mut Tx) {
	if s
		.navigation
		.rename
		.as_ref()
		.is_some_and(|rename| rename.pending)
	{
		return;
	}
	let focus = s
		.navigation
		.rename
		.as_ref()
		.map(|rename| rename.focus_return.clone())
		.unwrap_or_else(|| BUTTON.to_owned());
	s.navigation.rename = None;
	tx.focus_when_shown(focus, tx.by_keys());
}

fn notice(s: &State, kit: &Kit) -> Option<El> {
	let pending = s.navigation.pending;
	let error = s.navigation.action_error.as_str();
	if pending.is_none() && error.is_empty() {
		return None;
	}
	let card = row()
		.key(NOTICE)
		.w_full()
		.max_w(560.0)
		.padding(10.0)
		.gap(8.0)
		.center_y()
		.radius(kit.radius.md)
		.fill(kit.c.bg_base)
		.border(
			1.0,
			if error.is_empty() {
				kit.c.border_base
			} else {
				kit.c.danger.fg
			},
		)
		.child(
			icon(
				if error.is_empty() {
					&icons::OUTLINE_ROTATE_CLOCKWISE
				} else {
					&icons::CIRCLE_X
				},
				16.0,
			)
			.color(if error.is_empty() {
				kit.c.icon_muted
			} else {
				kit.c.danger.fg
			})
			.a11y_hidden(),
		)
		.child(
			text(if error.is_empty() {
				pending.unwrap_or_default()
			} else {
				error
			})
			.key(NOTICE_TEXT)
			.role(if error.is_empty() { "status" } else { "alert" })
			.font(UI)
			.color(if error.is_empty() {
				kit.c.text_muted
			} else {
				kit.c.danger.fg
			})
			.grow(1.0)
			.min_w(0.0)
			.wrap_anywhere(),
		)
		.child(spacer())
		.children((!error.is_empty()).then(|| {
			button(kit, NOTICE_CLOSE)
				.size(24.0, 24.0)
				.center()
				.label_static("Dismiss")
				.help("Dismiss")
				.child(
					icon(&icons::CLOSE, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(|s: &mut State, _| {
					s.navigation.action_error.clear();
				})
		}));
	Some(
		el()
			.pin(Some(0.0), None, Some(0.0), Some(16.0))
			.w_full()
			.items_center()
			.child(kit.elevate(card, &kit.elevation.floating)),
	)
}

#[cfg(test)]
mod tests {
	use rune::{Env, Runtime};

	use super::*;
	use crate::{DesktopPreferences, DesktopSession, DesktopWorkspace};

	fn state() -> State {
		let mut state = State::default();
		state.apply(rune_test_workspace());
		state.navigation.rename = Some(Rename {
			target:       Target {
				file:       "/sessions/one.jsonl".into(),
				title:      "Original title".into(),
				session_id: "saved-id".into(),
				project:    "/work/omp".into(),
				pinned:     false,
				archived:   false,
				active:     true,
			},
			text:         TextEdit::new("Original title"),
			error:        String::new(),
			focus_return: "session-actions".into(),
			pending:      false,
		});
		state
	}

	fn rune_test_workspace() -> crate::Command {
		crate::Command::Workspace(Box::new(DesktopWorkspace {
			active_session_id: "/sessions/one.jsonl".into(),
			project_name: "omp".into(),
			project_path: "/work/omp".into(),
			preferences: DesktopPreferences { tab_layout: "top".into(), ..Default::default() },
			sessions: vec![DesktopSession {
				id:           "/sessions/one.jsonl".into(),
				session_id:   "saved-id".into(),
				label:        "Original title".into(),
				group:        "Today".into(),
				project_path: "/work/omp".into(),
				pinned:       false,
				archived:     false,
			}],
			..DesktopWorkspace::default()
		}))
	}

	#[test]
	fn rename_rejects_an_empty_title_and_shows_the_worker_error_in_place() {
		let mut rt = Runtime::new(state(), crate::view::view, (1280.0, 800.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(rt.find(RENAME).is_some());
		rt.update(|s, _| {
			s.navigation.rename.as_mut().unwrap().text.replace_text("");
		});
		let (x, y) = rt.find("session-rename-save").expect("save");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find(RENAME_ERROR).is_some());
		assert!(!rt.state.navigation.rename.as_ref().unwrap().pending);

		rt.update(|s, _| {
			s.navigation
				.rename
				.as_mut()
				.unwrap()
				.text
				.replace_text("Renamed");
		});
		let (x, y) = rt.find("session-rename-save").expect("save");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.navigation.rename.as_ref().unwrap().pending);
		rt.update(|s, _| finish(&mut s.navigation, "A session with that name already exists."));
		rt.invalidate();
		rt.frame(0.0);
		assert!(rt.find(RENAME).is_some());
		assert!(rt.find(RENAME_ERROR).is_some());
		assert!(!rt.state.navigation.rename.as_ref().unwrap().pending);
	}

	#[test]
	fn a_successful_rename_closes_the_dialog_and_a_menu_error_stays_visible() {
		let mut rt = Runtime::new(state(), crate::view::view, (1280.0, 800.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.update(|s, _| {
			s.navigation
				.rename
				.as_mut()
				.unwrap()
				.text
				.replace_text("Renamed");
		});
		let (x, y) = rt.find("session-rename-save").expect("save");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		rt.update(|s, _| finish(&mut s.navigation, ""));
		rt.invalidate();
		rt.frame(0.0);
		assert!(rt.find(RENAME).is_none());

		rt.update(|s, _| finish(&mut s.navigation, "Could not pin this session."));
		rt.invalidate();
		rt.frame(0.0);
		assert!(rt.find(NOTICE).is_some());
		let (x, y) = rt.find(NOTICE_CLOSE).expect("dismiss");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find(NOTICE).is_none());
	}

	#[test]
	fn copy_from_history_uses_the_selected_session_id_not_its_file_or_the_active_id() {
		let mut state = State::default();
		state.apply(rune_test_workspace());
		state.workspace.active_session_id = "/sessions/another.jsonl".into();
		state.workspace.session_id = "other-id".into();
		let clipboard = rune::clipboard::memory();
		let mut rt = Runtime::new(state, crate::view::view, (1280.0, 800.0), Env::new(true, 1.0));
		rt.use_clipboard(&clipboard);
		rt.update(|s, tx| {
			open_for(
				s,
				tx,
				"/sessions/one.jsonl",
				"Original title",
				BUTTON.into(),
				Some((100.0, 100.0)),
				BUTTON,
			);
		});
		rt.frame(0.0);
		let (x, y) = rt.find("session-menu-copy").expect("copy submenu");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		let (x, y) = rt.find("session-menu-copy-id").expect("copy session ID");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("saved-id"));
		assert!(rt.find(MENU).is_none());
	}
}
