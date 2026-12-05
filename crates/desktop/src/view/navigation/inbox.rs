//! Desktop's Inbox layout: open chats, unsent drafts, and saved history.
//! Keep draft previews local to the window, including recently closed chats.

use std::{borrow::Cow, collections::HashSet, rc::Rc};

use rune::{El, GrowthSpec, ScrollSpec, col, el, icon, row, spacer, text};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	DRAWER_TRIGGER, State, action, button, current, project_label, project_name, resume,
	selection_button, session_label, session_menu, switch_button, transition_button,
};
use crate::{
	DesktopTab,
	view::{
		style::{UI, UI_MED, avatar},
		tabs,
	},
};

const RECENT_LIMIT: usize = 10;
const LIST: &str = "inbox-list";
const ARCHIVE: &str = "inbox-archived-toggle";
const MORE: &str = "inbox-more";

#[derive(Clone, Copy)]
enum Header {
	Open,
	Drafts,
	Needs,
	Recent,
	Working,
}

#[derive(Clone, Copy)]
enum Line {
	Header(Header),
	Open(usize),
	Draft,
	ClosedDraft(usize),
	Live(Header),
	Session(usize),
	More { expanded: bool },
	Archive { open: bool, count: usize },
	Empty,
}

pub(super) fn items(s: &State, kit: &Kit, drawer: bool) -> El {
	let prefix = if drawer { "drawer" } else { "inbox" };
	let settings_key = if drawer {
		"drawer-settings"
	} else {
		"inbox-settings"
	};
	let open_project_key = if drawer {
		"drawer-open-project"
	} else {
		"inbox-open-project"
	};
	let automations_key = if drawer {
		"drawer-automations"
	} else {
		"inbox-automations"
	};
	let lines = Rc::new(lines(s));
	let keys = Rc::clone(&lines);
	let rows = Rc::clone(&lines);
	let kit_rows = kit.clone();
	let list = col()
		.key("inbox-rows")
		.w_full()
		.pb(16.0)
		.growth(GrowthSpec::default())
		.virtual_rows(
			lines.len(),
			48.0,
			move |s: &State, index| {
				Cow::Owned(match keys.get(index).copied() {
					Some(Line::Header(header)) => header_key(header).to_owned(),
					Some(Line::Open(index)) => s.tabs.get(index).map_or_else(
						|| format!("inbox-open:{index}"),
						|tab| format!("inbox-open:{}", tab.id),
					),
					Some(Line::Draft) => "inbox-draft".to_owned(),
					Some(Line::ClosedDraft(index)) => s.closed_tabs.get(index).map_or_else(
						|| format!("inbox-closed-draft:{index}"),
						|tab| format!("inbox-closed-draft:{}", tab.id),
					),
					Some(Line::Live(_)) => format!("inbox-session:{}", s.workspace.active_session_id),
					Some(Line::Session(index)) => s.workspace.sessions.get(index).map_or_else(
						|| format!("inbox-row:{index}"),
						|session| format!("inbox-row:{}", session.id),
					),
					Some(Line::More { .. }) => MORE.to_owned(),
					Some(Line::Archive { .. }) => ARCHIVE.to_owned(),
					Some(Line::Empty) => "inbox-empty".to_owned(),
					None => "inbox-missing".to_owned(),
				})
			},
			move |s: &State, index| match rows.get(index).copied() {
				Some(Line::Header(header)) => header_row(header, &kit_rows),
				Some(Line::Open(index)) => s.tabs.get(index).map_or_else(
					|| {
						text("This chat is no longer open.")
							.font(UI)
							.color(kit_rows.c.text_muted)
					},
					|tab| open_row(s, &kit_rows, tab, drawer),
				),
				Some(Line::Draft) => draft_row(s, &kit_rows),
				Some(Line::ClosedDraft(index)) => s
					.closed_tabs
					.get(index)
					.map_or_else(el, |tab| closed_draft_row(s, &kit_rows, tab)),
				Some(Line::Live(header)) => live_row(s, &kit_rows, header, drawer),
				Some(Line::Session(index)) => s.workspace.sessions.get(index).map_or_else(
					|| {
						text("This session is no longer available.")
							.font(UI)
							.color(kit_rows.c.text_muted)
					},
					|session| saved_row(s, &kit_rows, session, drawer),
				),
				Some(Line::More { expanded }) => more_row(expanded, &kit_rows),
				Some(Line::Archive { open, count }) => archive_row(open, count, &kit_rows),
				Some(Line::Empty) => empty_row(s, &kit_rows),
				None => el(),
			},
		)
		.virtual_overscan(0.75, 0.5);
	col()
		.key("inbox-side")
		.role("navigation")
		.label_static("Inbox")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.gap(3.0)
		.child(switch_button(
			action(kit, format!("{prefix}-new"), "New session", &icons::EDIT)
				.on_press_tx(super::new_session),
			s,
		))
		.child(
			action(kit, format!("{prefix}-search"), "Search sessions", &icons::MAGNIFYING_GLASS)
				.on_press_tx(super::search),
		)
		.child(
			action(kit, settings_key, "Settings", &icons::SETTINGS_GEAR)
				.on_press_tx(move |s: &mut State, tx| s.open_settings_from(settings_key, tx)),
		)
		.child(
			action(kit, automations_key, "Automations", &icons::OUTLINE_ROTATE_CLOCKWISE).on_press_tx(
				move |s: &mut State, tx| crate::view::automations::open(s, tx, automations_key),
			),
		)
		.child(transition_button(
			action(kit, open_project_key, "Open project…", &icons::FOLDER_ADD_LEFT).on_press_tx(
				move |s: &mut State, tx| super::open_project_from(s, tx, open_project_key),
			),
			s,
		))
		.child(
			row().w_full().h(30.0).mt(8.0).px(8.0).center_y().child(
				text("Inbox")
					.role("heading")
					.font(UI_MED)
					.color(kit.c.text_muted),
			),
		)
		.child(
			kit.scroll_bar(
				col()
					.key(LIST)
					.role("list")
					.label_static("Inbox")
					.w_full()
					.grow(1.0)
					.min_h(0.0)
					.scroll(ScrollSpec::default())
					.child(list),
			),
		)
}

fn lines(s: &State) -> Vec<Line> {
	let active_id = s.workspace.active_session_id.as_str();
	let tabs_open = !s.tabs.is_empty();
	let draft = !tabs_open
		&& s.is_draft()
		&& (!s.composer.text.trim().is_empty() || !s.attachments.is_empty());
	let live = !active_id.is_empty() && !s.is_draft() && !tabs_open;
	let needs = live && s.dialog.is_some();
	let working = live && s.busy && !needs;
	let shown_live = needs || working;
	let mut out = Vec::new();
	let mut grouped = Vec::new();
	for (index, tab) in s.tabs.iter().enumerate() {
		if open_draft(s, tab).is_some() {
			grouped.push(Line::Open(index));
		} else {
			if out.is_empty() {
				out.push(Line::Header(Header::Open));
			}
			out.push(Line::Open(index));
		}
	}
	grouped.extend(
		s.closed_tabs
			.iter()
			.enumerate()
			.filter_map(|(index, tab)| tabs::draft_text(s, tab).map(|_| Line::ClosedDraft(index))),
	);
	if draft || !grouped.is_empty() {
		out.push(Line::Header(Header::Drafts));
		if draft {
			out.push(Line::Draft);
		}
		out.extend(grouped);
	}
	if needs {
		out.push(Line::Header(Header::Needs));
		out.push(Line::Live(Header::Needs));
	}
	let open_files: HashSet<_> = s
		.tabs
		.iter()
		.map(|tab| tab.session_file.as_str())
		.filter(|id| !id.is_empty())
		.collect();
	let archive_open = s.navigation.inbox_archived_open;
	let limit = s.navigation.inbox_recent_limit.max(RECENT_LIMIT);
	let mut active_index = None;
	let mut pinned = Vec::new();
	let mut visible = Vec::new();
	let mut more_recent = false;
	let mut archived = Vec::new();
	let mut archived_count = 0;
	for (index, session) in s.workspace.sessions.iter().enumerate() {
		let active = session.id == active_id;
		if active {
			active_index = Some(index);
		}
		if open_files.contains(session.id.as_str()) {
			continue;
		}
		if session.archived {
			archived_count += 1;
			if archive_open {
				archived.push(index);
			}
		} else if !active || !shown_live {
			if session.pinned {
				pinned.push(index);
			} else if visible.len() < limit {
				visible.push(index);
			} else {
				more_recent = true;
			}
		}
	}
	let current_missing = live && active_index.is_none() && !shown_live;
	if live
		&& !shown_live
		&& let Some(index) = active_index
		&& !s.workspace.sessions[index].archived
		&& !pinned.contains(&index)
		&& !visible.contains(&index)
	{
		visible.insert(0, index);
	}
	if !pinned.is_empty() || !visible.is_empty() || current_missing {
		out.push(Line::Header(Header::Recent));
		out.extend(pinned.into_iter().map(Line::Session));
		if current_missing {
			out.push(Line::Live(Header::Recent));
		}
		out.extend(visible.into_iter().map(Line::Session));
		if more_recent || limit > RECENT_LIMIT {
			out.push(Line::More { expanded: limit > RECENT_LIMIT });
		}
	}
	if working {
		out.push(Line::Header(Header::Working));
		out.push(Line::Live(Header::Working));
	}
	if archived_count > 0 {
		out.push(Line::Archive { open: archive_open, count: archived_count });
		if archive_open {
			out.extend(archived.into_iter().map(Line::Session));
		} else if let Some(index) = active_index.filter(|index| s.workspace.sessions[*index].archived)
			&& !shown_live
			&& !open_files.contains(active_id)
		{
			out.push(Line::Session(index));
		}
	}
	if out.is_empty() {
		out.push(Line::Empty);
	}
	out
}

fn header_key(header: Header) -> &'static str {
	match header {
		Header::Open => "inbox-group-open",
		Header::Drafts => "inbox-group-drafts",
		Header::Needs => "inbox-group-needs",
		Header::Recent => "inbox-group-recent",
		Header::Working => "inbox-group-working",
	}
}

fn header_row(header: Header, kit: &Kit) -> El {
	let (label, emphasis) = match header {
		Header::Open => ("Open", false),
		Header::Drafts => ("Drafts", false),
		Header::Needs => ("Needs attention", true),
		Header::Recent => ("Recent", false),
		Header::Working => ("Working", true),
	};
	row()
		.key(header_key(header))
		.role("heading")
		.label_static(label)
		.w_full()
		.h(36.0)
		.mt(6.0)
		.px(8.0)
		.center_y()
		.child(
			text(label)
				.font(if emphasis { UI_MED } else { UI })
				.color(if emphasis {
					kit.c.text_base
				} else {
					kit.c.text_muted
				}),
		)
}

fn open_draft<'a>(s: &'a State, tab: &DesktopTab) -> Option<&'a str> {
	match tabs::status(s, tab) {
		Some(tabs::Status::Running | tabs::Status::NeedsInput) => None,
		_ => tabs::draft_text(s, tab),
	}
}

fn draft_title(text: &str) -> String {
	let title: String = text
		.lines()
		.next()
		.unwrap_or_default()
		.chars()
		.take(120)
		.map(|ch| if ch.is_control() { ' ' } else { ch })
		.collect();
	if title.trim().is_empty() {
		"Attachment draft".to_owned()
	} else {
		title
	}
}

fn draft_mark(kit: &Kit) -> El {
	icon(&icons::PENCIL_LINE, 16.0)
		.color(kit.c.icon_muted)
		.a11y_hidden()
}

fn draft_row(s: &State, kit: &Kit) -> El {
	let project = project_name(s);
	let title = draft_title(s.composer.text.trim());
	switch_button(
		button(kit, "inbox-draft")
			.w_full()
			.h(48.0)
			.px(8.0)
			.gap(8.0)
			.label(format!("Draft: {title}, {project}"))
			.child(draft_mark(kit))
			.child(chat_details(&title, project, true, kit)),
		s,
	)
	.on_press_tx(|s: &mut State, tx| {
		s.navigation.reveal_session();
		tx.focus("composer", tx.by_keys());
	})
}

fn closed_draft_row(s: &State, kit: &Kit, tab: &DesktopTab) -> El {
	let Some(draft) = tabs::draft_text(s, tab) else {
		return el();
	};
	let title = draft_title(draft);
	let project = tab
		.remote_alias
		.as_deref()
		.unwrap_or_else(|| project_label(s, &tab.project_path));
	let id = tab.id.clone();
	switch_button(
		button(kit, format!("inbox-closed-draft:{id}"))
			.w_full()
			.h(48.0)
			.px(8.0)
			.gap(8.0)
			.label(format!("Reopen draft: {title}, {project}"))
			.help("Reopen this chat and restore its draft")
			.child(draft_mark(kit))
			.child(chat_details(&title, &format!("{project} · Closed"), false, kit)),
		s,
	)
	.on_press(move |s: &mut State| tabs::reopen(s, &id))
}

fn chat_details(title: &str, meta: &str, selected: bool, kit: &Kit) -> El {
	col()
		.grow(1.0)
		.min_w(0.0)
		.child(
			text(title.to_owned())
				.font(if selected { UI_MED } else { UI })
				.color(if selected {
					kit.c.text_base
				} else {
					kit.c.text_muted
				})
				.truncate()
				.a11y_hidden(),
		)
		.child(
			text(meta.to_owned())
				.font(UI)
				.color(kit.c.text_muted)
				.truncate()
				.a11y_hidden(),
		)
}

/// A live tab appears once, in Open or Drafts, with its actions attached.
fn open_row(s: &State, kit: &Kit, tab: &DesktopTab, drawer: bool) -> El {
	let selected = !s.navigation.home && tabs::is_current(s, tab);
	let chat_title = tabs::title(s, tab);
	let draft = open_draft(s, tab).map(draft_title);
	let title = draft.as_deref().unwrap_or(chat_title);
	let project = tab
		.remote_alias
		.as_deref()
		.unwrap_or_else(|| project_label(s, &tab.project_path));
	let status = tabs::status(s, tab);
	let mut label = format!("{title}, {project}");
	let mut help = format!("{title}\n{project}");
	let meta = if let Some(status) = status {
		label.push_str(", ");
		label.push_str(status.label());
		help.push('\n');
		help.push_str(status.label());
		format!("{project} · {}", status.label())
	} else if draft.is_some() {
		label.push_str(", draft");
		format!("{project} · Draft")
	} else {
		project.to_owned()
	};
	let mark = if draft.is_some() {
		draft_mark(kit)
	} else {
		avatar(kit, project)
	};
	let item = button(kit, format!("inbox-open:{}", tab.id))
		.w_full()
		.h(48.0)
		.px(8.0)
		.gap(8.0)
		.label(label)
		.help(help)
		.child(mark)
		.child(chat_details(title, &meta, selected, kit));
	let id = tab.id.clone();
	let main = selection_button(current(item, selected, kit), s, true)
		.on_press_tx(move |s: &mut State, tx| super::select_tab(s, tx, &id));
	let anchor = if drawer {
		DRAWER_TRIGGER.to_owned()
	} else {
		format!("inbox-open:{}", tab.id)
	};
	let mut actions = row()
		.w_full()
		.h(48.0)
		.center_y()
		.child(main.grow(1.0).min_w(0.0));
	if !tab.session_file.is_empty() {
		let menu_id = tab.session_file.clone();
		let menu_title = chat_title.to_owned();
		let menu_anchor = anchor.clone();
		let return_anchor = anchor.clone();
		actions = actions.child(transition_button(
			button(kit, format!("inbox-open-menu:{}", tab.id))
				.size(28.0, 28.0)
				.center()
				.label_static("Chat actions")
				.help("Chat actions")
				.has_popup(rune::HasPopup::Menu)
				.child(
					icon(&icons::OUTLINE_DOTS, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(move |s: &mut State, tx| {
					let point = tx.press_point().map(|p| (p.window_x, p.window_y));
					session_menu::open_for(
						s,
						tx,
						&menu_id,
						&menu_title,
						menu_anchor.clone(),
						point,
						&return_anchor,
					);
				}),
			s,
		));
	}
	if tabs::can_close(s, tab) {
		let id = tab.id.clone();
		let title = title.to_owned();
		actions = actions.child(switch_button(
			button(kit, format!("inbox-open-close:{}", tab.id))
				.size(28.0, 28.0)
				.center()
				.label(format!("Close chat, {title}"))
				.help("Close chat")
				.child(
					icon(&icons::CLOSE, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(move |s: &mut State, _| tabs::close(s, &id)),
			s,
		));
	}
	actions
}

fn live_row(s: &State, kit: &Kit, header: Header, drawer: bool) -> El {
	let id = s.workspace.active_session_id.as_str();
	let project = project_name(s);
	let label = session_label(s);
	let status = match header {
		Header::Needs => "Waiting for you",
		Header::Working => "Working…",
		_ => "",
	};
	let meta = if status.is_empty() {
		project.to_owned()
	} else {
		format!("{project} · {status}")
	};
	let saved = s.workspace.sessions.iter().find(|session| session.id == id);
	let pinned = saved.is_some_and(|session| session.pinned);
	let archived = saved.is_some_and(|session| session.archived);
	let item = button(kit, format!("inbox-session:{id}"))
		.w_full()
		.h(48.0)
		.px(8.0)
		.gap(8.0)
		.label(if status.is_empty() {
			format!("{label}, {project}")
		} else {
			format!("{label}, {project}, {status}")
		})
		.help(if status.is_empty() {
			format!("{label}\n{project}")
		} else {
			format!("{label}\n{project}\n{status}")
		})
		.child(avatar(kit, project))
		.child(
			col()
				.grow(1.0)
				.min_w(0.0)
				.child(
					text(label)
						.font(UI_MED)
						.color(kit.c.text_base)
						.truncate()
						.a11y_hidden(),
				)
				.child(
					text(meta)
						.font(UI)
						.color(kit.c.text_muted)
						.truncate()
						.a11y_hidden(),
				),
		)
		.children(pinned.then(|| {
			icon(&icons::CHECK, 14.0)
				.color(kit.c.icon_muted)
				.help("Pinned")
				.a11y_hidden()
		}))
		.children(archived.then(|| {
			icon(&icons::ARCHIVE, 14.0)
				.color(kit.c.icon_muted)
				.help("Archived")
				.a11y_hidden()
		}));
	let main = switch_button(current(item, true, kit), s).on_press_tx(|s: &mut State, tx| {
		s.navigation.reveal_session();
		tx.focus("composer", tx.by_keys());
	});
	let menu_id = id.to_owned();
	let menu_title = label.to_owned();
	let anchor = if drawer {
		DRAWER_TRIGGER.to_owned()
	} else {
		format!("inbox-session:{id}")
	};
	let menu_anchor = anchor.clone();
	row()
		.w_full()
		.h(48.0)
		.center_y()
		.child(main.grow(1.0).min_w(0.0))
		.child(
			button(kit, format!("inbox-session-menu:{id}"))
				.size(28.0, 28.0)
				.center()
				.label_static("Session actions")
				.help("Session actions")
				.has_popup(rune::HasPopup::Menu)
				.child(
					icon(&icons::OUTLINE_DOTS, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(move |s: &mut State, tx| {
					let point = tx.press_point().map(|p| (p.window_x, p.window_y));
					session_menu::open_for(
						s,
						tx,
						&menu_id,
						&menu_title,
						menu_anchor.clone(),
						point,
						&anchor,
					);
				}),
		)
}

fn saved_row(s: &State, kit: &Kit, session: &crate::DesktopSession, drawer: bool) -> El {
	let active = !s.navigation.home && s.workspace.active_session_id == session.id;
	let project = project_label(s, &session.project_path);
	let label = if active {
		session_label(s)
	} else {
		session.label.as_str()
	};
	let meta = if session.pinned {
		format!("{project}, pinned")
	} else if session.archived {
		format!("{project}, archived")
	} else {
		project.to_owned()
	};
	let item = button(kit, format!("inbox-session:{}", session.id))
		.w_full()
		.h(48.0)
		.px(8.0)
		.gap(8.0)
		.label(format!("{label}, {meta}"))
		.help(if session.project_path.is_empty() {
			format!("{label}\n{project}")
		} else {
			format!("{label}\n{}", session.project_path)
		})
		.child(avatar(kit, project))
		.child(
			col()
				.grow(1.0)
				.min_w(0.0)
				.child(
					text(label)
						.font(if active { UI_MED } else { UI })
						.color(if active {
							kit.c.text_base
						} else {
							kit.c.text_muted
						})
						.truncate()
						.a11y_hidden(),
				)
				.child(
					text(meta)
						.font(UI)
						.color(kit.c.text_muted)
						.truncate()
						.a11y_hidden(),
				),
		)
		.children(session.pinned.then(|| {
			icon(&icons::CHECK, 14.0)
				.color(kit.c.icon_muted)
				.help("Pinned")
				.a11y_hidden()
		}))
		.children(session.archived.then(|| {
			icon(&icons::ARCHIVE, 14.0)
				.color(kit.c.icon_muted)
				.help("Archived")
				.a11y_hidden()
		}));
	let id = session.id.clone();
	let anchor = if drawer {
		DRAWER_TRIGGER.to_owned()
	} else {
		format!("inbox-session:{id}")
	};
	let press_id = id.clone();
	let press_title = label.to_owned();
	let press_anchor = anchor.clone();
	let press_return = anchor.clone();
	let main = switch_button(current(item, active, kit), s)
		.on_secondary_press(move |s: &mut State, press, tx| {
			session_menu::open_for(
				s,
				tx,
				&press_id,
				&press_title,
				press_anchor.clone(),
				Some((press.x, press.y)),
				&press_return,
			);
		})
		.on_press_tx(move |s: &mut State, tx| resume(s, tx, &id));
	let menu_id = session.id.clone();
	let menu_title = label.to_owned();
	let menu_anchor = anchor.clone();
	row()
		.w_full()
		.h(48.0)
		.center_y()
		.child(main.grow(1.0).min_w(0.0))
		.child(
			button(kit, format!("inbox-session-menu:{}", session.id))
				.size(28.0, 28.0)
				.center()
				.label_static("Session actions")
				.help("Session actions")
				.has_popup(rune::HasPopup::Menu)
				.child(
					icon(&icons::OUTLINE_DOTS, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(move |s: &mut State, tx| {
					let point = tx.press_point().map(|p| (p.window_x, p.window_y));
					session_menu::open_for(
						s,
						tx,
						&menu_id,
						&menu_title,
						menu_anchor.clone(),
						point,
						&anchor,
					);
				}),
		)
}

fn more_row(expanded: bool, kit: &Kit) -> El {
	button(kit, MORE)
		.w_full()
		.h(32.0)
		.pl(40.0)
		.pr(8.0)
		.label_static(if expanded { "Show less" } else { "Show more" })
		.child(
			text(if expanded { "Show less" } else { "Show more" })
				.font(UI)
				.color(kit.c.text_muted)
				.a11y_hidden(),
		)
		.on_press_tx(move |s: &mut State, _| {
			s.navigation.inbox_recent_limit = if expanded {
				RECENT_LIMIT
			} else {
				s.navigation.inbox_recent_limit.max(RECENT_LIMIT) + RECENT_LIMIT
			};
		})
}

fn archive_row(open: bool, count: usize, kit: &Kit) -> El {
	button(kit, ARCHIVE)
		.w_full()
		.h(36.0)
		.mt(6.0)
		.px(8.0)
		.gap(8.0)
		.label(format!("Archived, {count} sessions"))
		.expanded(open)
		.child(
			icon(
				if open {
					&icons::CHEVRON_DOWN
				} else {
					&icons::CHEVRON_RIGHT
				},
				14.0,
			)
			.color(kit.c.icon_muted)
			.a11y_hidden(),
		)
		.child(
			text("Archived")
				.font(UI)
				.color(kit.c.text_base)
				.a11y_hidden(),
		)
		.child(spacer())
		.child(
			text(count.to_string())
				.font(UI)
				.color(kit.c.text_muted)
				.a11y_hidden(),
		)
		.on_press_tx(|s: &mut State, _| {
			s.navigation.inbox_archived_open = !s.navigation.inbox_archived_open;
		})
}

fn empty_row(s: &State, kit: &Kit) -> El {
	let message = if !s.workspace_seen || s.workspace.projects_loading {
		"Loading sessions…"
	} else {
		"No saved sessions yet. Start a new session to begin."
	};
	text(message)
		.role("status")
		.font(UI)
		.color(kit.c.text_muted)
		.px(12.0)
		.py(12.0)
		.w_full()
		.wrap()
}

#[cfg(test)]
mod tests {
	use rune::{Env, Runtime};

	use super::*;
	use crate::{Command, DesktopPreferences, DesktopSession, DesktopWorkspace};

	fn workspace() -> DesktopWorkspace {
		DesktopWorkspace {
			project_name: "omp".into(),
			project_path: "/work/omp".into(),
			active_session_id: "active".into(),
			preferences: DesktopPreferences { tab_layout: "inbox".into(), ..Default::default() },
			sessions: vec![
				DesktopSession {
					id:           "active".into(),
					session_id:   "id-active".into(),
					label:        "Current work".into(),
					group:        "Today".into(),
					project_path: "/work/omp".into(),
					pinned:       false,
					archived:     false,
				},
				DesktopSession {
					id:           "pinned".into(),
					session_id:   "id-pinned".into(),
					label:        "Pinned notes".into(),
					group:        "Today".into(),
					project_path: "/work/omp".into(),
					pinned:       true,
					archived:     false,
				},
				DesktopSession {
					id:           "old".into(),
					session_id:   "id-old".into(),
					label:        "Put away".into(),
					group:        "Older".into(),
					project_path: "/work/omp".into(),
					pinned:       false,
					archived:     true,
				},
			],
			..DesktopWorkspace::default()
		}
	}

	#[test]
	fn inbox_keeps_live_work_separate_and_archive_folded_until_opened() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(workspace())));
		state.busy = true;
		let mut rt = Runtime::new(state, crate::view::view, (1280.0, 800.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(rt.find("inbox-group-recent").is_some());
		assert!(rt.find("inbox-group-working").is_some());
		assert!(rt.find("inbox-session:pinned").is_some());
		assert!(rt.find("inbox-session:old").is_none());
		let (x, y) = rt.find("inbox-archived-toggle").expect("archive fold");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find("inbox-session:old").is_some());
	}

	#[test]
	fn inbox_lists_open_chats_once_and_across_projects() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(workspace())));
		state.apply(Command::Tabs(
			vec![
				DesktopTab {
					id: "active".into(),
					session_file: "active".into(),
					title: "Current work".into(),
					project_path: "/work/omp".into(),
					..DesktopTab::default()
				},
				DesktopTab {
					id: "other".into(),
					title: String::new(),
					project_path: "/work/elsewhere".into(),
					waiting: true,
					..DesktopTab::default()
				},
			],
			vec![],
		));
		let mut rt = Runtime::new(state, crate::view::view, (1280.0, 800.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(rt.find("inbox-group-open").is_some());
		assert!(rt.find("inbox-open:active").is_some());
		assert!(rt.find("inbox-open:other").is_some());
		assert!(rt.find("inbox-session:active").is_none(), "the live chat is not listed twice");
		assert!(rt.find("inbox-session:pinned").is_some());
		rt.update(|s, _| s.apply(Command::ResumePending));
		rt.frame(0.0);
		let (x, y) = rt
			.find("inbox-open:other")
			.expect("an untitled chat from another project");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.switching);
		assert!(
			!rt.state.resume_cancelable,
			"clicking an open tab takes over from the saved-chat restore"
		);
	}

	#[test]
	fn inbox_shows_unsent_text_in_its_project_and_recovers_it_after_closing() {
		let first = DesktopTab {
			id: "working-draft".into(),
			project_path: "/work/elsewhere".into(),
			..DesktopTab::default()
		};
		let second = DesktopTab {
			id: "empty".into(),
			project_path: "/work/omp".into(),
			..DesktopTab::default()
		};
		let mut a = workspace();
		a.tab_id = Some(first.id.clone());
		a.project_path = first.project_path.clone();
		a.project_name = "elsewhere".into();
		a.active_session_id.clear();
		let mut b = workspace();
		b.tab_id = Some(second.id.clone());
		b.active_session_id.clear();
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(a.clone())));
		state.apply(Command::Tabs(vec![first.clone(), second.clone()], vec![]));
		state
			.composer
			.replace_text("Review the release notes\nKeep this second line");
		state.apply(Command::Workspace(Box::new(b)));
		let mut rt = Runtime::new(state, crate::view::view, (1280.0, 800.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(rt.find("inbox-group-drafts").is_some());
		assert!(rt.find("inbox-open:empty").is_some());
		assert!(rt.elements().iter().any(|item| {
			item.label.as_deref().is_some_and(|label| {
				label.contains("Review the release notes, elsewhere, draft")
					&& !label.contains("Keep this")
			})
		}));
		rt.update(|s, _| s.apply(Command::Tabs(vec![second.clone()], vec![first.clone()])));
		rt.frame(0.0);
		assert!(rt.find("inbox-open:working-draft").is_none());
		assert!(rt.find("inbox-closed-draft:working-draft").is_some());
		rt.update(|s, _| {
			s.apply(Command::Workspace(Box::new(a)));
			s.apply(Command::Tabs(vec![second, first], vec![]));
		});
		rt.frame(0.0);
		assert!(rt.find("inbox-closed-draft:working-draft").is_none());
		assert_eq!(rt.state.composer.text, "Review the release notes\nKeep this second line");
	}

	#[test]
	fn home_search_finds_archived_sessions_without_changing_the_default_list() {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(workspace())));
		state.navigation.home = true;
		let mut rt = Runtime::new(state, crate::view::view, (1280.0, 800.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(rt.find("home-session:active").is_some());
		assert!(rt.find("home-session:old").is_none());
		let (x, y) = rt
			.find(super::super::super::home::SEARCH)
			.expect("search field");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.key(rune::KeyEvent {
			key:  rune::Key::Text("Put away".into()),
			mods: rune::Mods::default(),
		});
		rt.frame(0.0);
		assert!(rt.find("home-session:old").is_some());
		assert!(rt.find("home-session:active").is_none());
		let (x, y) = rt.find("home-search-clear").expect("clear search");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find("home-session:old").is_none());
		let (x, y) = rt.find("home-archive-filter").expect("archive filter");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find("home-session:active").is_none());
		assert!(rt.find("home-session:old").is_some());
	}
}
