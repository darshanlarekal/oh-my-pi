use rune::{
	ChromeInsets, Current, El, HasPopup, Icon, TextEdit, Tx, col, el, icon, row, spacer, text,
};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	State, TITLEBAR_H, commands, home,
	style::{UI, UI_MED, avatar},
	tabs,
};
use crate::DesktopSession;

mod inbox;
mod project;
mod session_menu;
mod sidebar;

pub(super) const SIDE_W: f32 = 272.0;
const MAX_TABS: usize = 9;
const TAB_MAX: f32 = 224.0;
const TAB_MIN: f32 = 92.0;
const TAB_GAP: f32 = 4.0;
const ACTION_W: f32 = 36.0;
const APP_MENU: &str = "app-menu";
const DRAWER_TRIGGER: &str = "sessions-toggle";
const DRAWER: &str = "session-drawer";
const MENU: &str = "window-menu";

static HOME_ICON: Icon = Icon {
	name: "sessions-stack",
	view: 16.0,
	body: r#"<path d="M3.5 3.5H12.5M1.5 5.5V12.5H14.5V5.5H1.5Z" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>"#,
};

#[derive(Clone, Copy)]
pub(super) enum Overlay {
	Menu,
	Drawer,
}

#[derive(Default)]
pub(super) struct Navigation {
	pub(super) home: bool,
	pub(super) sidebar_hidden: bool,
	pub(super) overlay: Option<Overlay>,
	pub(super) query: TextEdit,
	pub(super) home_project: Option<String>,
	pub(super) projects_expanded: bool,
	pub(super) home_archived: bool,
	pub(super) inbox_archived_open: bool,
	pub(super) inbox_recent_limit: usize,
	session_menu: Option<session_menu::Menu>,
	rename: Option<session_menu::Rename>,
	pending: Option<&'static str>,
	action_error: String,
	project_open: Option<project::ProjectOpen>,
	project_path_input: TextEdit,
	sidebar: sidebar::Projects,
}

impl Navigation {
	pub(super) fn reveal_session(&mut self) {
		self.home = false;
		self.overlay = None;
		self.session_menu = None;
		self.rename = None;
	}

	pub(super) fn update_session_order(
		&mut self,
		previous: &[DesktopSession],
		next: &[DesktopSession],
	) {
		self.sidebar.update_order(previous, next);
	}

	pub(super) fn project_dialog_active(&self) -> bool {
		self.project_open.is_some()
	}

	pub(super) fn project_opened(&mut self, path: String) {
		self.project_open = None;
		self.home = true;
		self.overlay = None;
		self.session_menu = None;
		self.rename = None;
		self.sidebar.reveal(&path);
		self.home_project = Some(path);
		self.projects_expanded = false;
		self.query.replace_text("");
	}

	pub(super) fn project_open_failed(&mut self, message: &str) {
		if let Some(open) = &mut self.project_open
			&& open.fail(message)
		{
			self.project_path_input.focused = true;
		}
	}

	pub(super) fn session_action_active(&self) -> bool {
		session_menu::session_action_active(self)
	}

	pub(super) fn finish_session_action(&mut self, message: &str) {
		session_menu::finish(self, message);
	}
}

pub(super) fn open_project(s: &mut State, tx: &mut Tx) {
	project::open(s, tx, None);
}

pub(super) fn open_project_from(s: &mut State, tx: &mut Tx, trigger: &'static str) {
	project::open(s, tx, Some(trigger));
}

pub(super) fn transition_blocked(s: &State) -> bool {
	switch_blocked(s) || s.composer_pending || s.dialog.is_some()
}

pub(super) fn switch_blocked(s: &State) -> bool {
	s.switching || tab_selection_blocked(s)
}

pub(super) fn tab_selection_blocked(s: &State) -> bool {
	(s.switching && !s.resume_cancelable)
		|| s.closing
		|| s.navigation.project_dialog_active()
		|| s.navigation.session_action_active()
}

pub(super) fn switch_button(item: El, s: &State) -> El {
	selection_button(item, s, false)
}

fn selection_button(item: El, s: &State, already_open: bool) -> El {
	let blocked = if already_open {
		tab_selection_blocked(s)
	} else {
		switch_blocked(s)
	};
	if blocked {
		item.disabled(true).opacity(0.55)
	} else {
		item
	}
}

pub(super) fn select_tab(s: &mut State, tx: &mut Tx, id: &str) {
	if tab_selection_blocked(s) {
		return;
	}
	if s.workspace.tab_id.as_deref() != Some(id) && !s.tabs.iter().any(|tab| tab.id == id) {
		return;
	}
	s.select_tab(id);
	tx.focus("composer", tx.by_keys());
}

pub(super) fn select_tab_index(s: &mut State, tx: &mut Tx, index: usize) {
	let Some(id) = s.tabs.get(index).map(|tab| tab.id.clone()) else {
		return;
	};
	select_tab(s, tx, &id);
}

/// The transcript header's menu trigger; the host renders it in the header.
pub(super) fn session_actions(s: &State, kit: &Kit) -> El {
	session_menu::actions(s, kit)
}

pub(super) fn active_session_archived(s: &State) -> Option<bool> {
	if s.navigation.home || s.settings.is_some() {
		return None;
	}
	s.workspace
		.sessions
		.iter()
		.find(|session| session.id == s.workspace.active_session_id)
		.map(|session| session.archived)
}

pub(super) fn toggle_archive(s: &mut State) -> bool {
	if transition_blocked(s) {
		return false;
	}
	let Some(archived) = active_session_archived(s) else {
		return false;
	};
	let file = s.workspace.active_session_id.clone();
	session_menu::file_archive(s, &file, !archived);
	true
}

/// The host reports the worker's result for a session gesture. An empty
/// message commits the pending rename; any other text is shown beside it (or
/// as a dismissible notice for pin, archive, fork and export).
pub(super) fn finish_session_action(navigation: &mut Navigation, message: &str) {
	navigation.finish_session_action(message);
}

/// Home rows are siblings of this module; they open the same menu through here.
pub(super) fn open_session_menu(
	s: &mut State,
	tx: &mut Tx,
	file: &str,
	title: &str,
	anchor: String,
	point: Option<(f32, f32)>,
	focus_return: &str,
) {
	session_menu::open_for(s, tx, file, title, anchor, point, focus_return);
}

pub(super) fn transition_button(item: El, s: &State) -> El {
	if transition_blocked(s) {
		item.disabled(true).opacity(0.55)
	} else {
		item
	}
}

pub(super) fn search(s: &mut State, tx: &mut Tx) {
	let source = s.content_focus();
	commands::open_sessions(s, tx, source);
}

pub(super) fn show_home(s: &mut State) {
	super::browser::hide(s);
	s.dismiss_automations();
	s.navigation.home = true;
	s.navigation.overlay = None;
	s.picker = None;
}

fn toggle_home(s: &mut State, tx: &mut Tx) {
	if s.navigation.home && s.automations.is_none() {
		s.navigation.reveal_session();
		tx.focus("composer", tx.by_keys());
	} else {
		show_home(s);
		tx.focus(home::SEARCH, tx.by_keys());
	}
}

pub(super) fn new_session(s: &mut State, tx: &mut Tx) {
	if switch_blocked(s) {
		return;
	}
	let project = if s.navigation.home {
		s.navigation.home_project.clone().unwrap_or_default()
	} else {
		String::new()
	};
	s.navigation.sidebar.reveal(if project.is_empty() {
		&s.workspace.project_path
	} else {
		&project
	});
	s.new_session(&project);
	tx.focus("composer", tx.by_keys());
}

/// Start a session directly in an existing folder; a checked-out group never
/// nests another worktree under it.
pub(super) fn new_session_in(s: &mut State, tx: &mut Tx, project: &str) {
	if switch_blocked(s) {
		return;
	}
	s.navigation.sidebar.reveal(project);
	s.begin_new_session(project, Some(false));
	tx.focus("composer", tx.by_keys());
}

pub(super) fn resume(s: &mut State, tx: &mut Tx, id: &str) {
	if switch_blocked(s) {
		return;
	}
	if let Some(session) = s.workspace.sessions.iter().find(|session| session.id == id) {
		s.navigation.sidebar.reveal(&session.project_path);
	}
	s.select_session(id);
	tx.focus("composer", tx.by_keys());
}

pub(super) fn saved_session_by_id(s: &State, id: &str) -> Option<usize> {
	if id.is_empty() {
		return None;
	}
	s.workspace
		.sessions
		.iter()
		.position(|session| session.session_id.eq_ignore_ascii_case(id))
}

pub(super) fn button(kit: &Kit, key: impl Into<String>) -> El {
	row()
		.key(key)
		.role("button")
		.center_y()
		.radius(kit.radius.md)
		.focusable(true)
		.press_on_return()
		.focus_ring(2.0, -2.0, kit.c.border_focus)
		.hover(kit.c.hover)
		.press(kit.c.pressed)
}

fn icon_button(kit: &Kit, key: &str, label: &'static str, glyph: &'static Icon) -> El {
	button(kit, key)
		.size(ACTION_W, 28.0)
		.center()
		.label_static(label)
		.help(label)
		.child(icon(glyph, 16.0).color(kit.c.icon_muted).a11y_hidden())
}

fn current(item: El, selected: bool, kit: &Kit) -> El {
	if selected {
		item.fill(kit.c.layer_01).current(Current::Page)
	} else {
		item
	}
}

fn menu_trigger(s: &State, kit: &Kit) -> El {
	icon_button(kit, APP_MENU, "Menu", &icons::MENU)
		.has_popup(HasPopup::Menu)
		.controls(MENU)
		.expanded(matches!(s.navigation.overlay, Some(Overlay::Menu)))
		.on_press_tx(|s: &mut State, tx| {
			s.navigation.overlay = Some(Overlay::Menu);
			tx.focus(MENU, tx.by_keys());
		})
}

pub(super) fn titlebar(
	s: &State,
	kit: &Kit,
	insets: ChromeInsets,
	width: f32,
	narrow: bool,
	side: bool,
) -> El {
	let bar = row()
		.key("titlebar")
		.role("banner")
		.w_full()
		.h(TITLEBAR_H)
		.pl(insets.leading + 8.0)
		.pr(insets.trailing + 8.0)
		.gap(2.0)
		.center_y()
		.window_drag();
	if narrow {
		let label = if s.navigation.home {
			"Home"
		} else {
			session_label(s)
		};
		let glyph = if s.navigation.home {
			&HOME_ICON
		} else {
			&icons::NEW_SESSION
		};
		let indicator = if !s.navigation.home && !s.is_draft() {
			avatar(kit, project_name(s))
		} else {
			icon(glyph, 16.0).color(kit.c.icon_base).a11y_hidden()
		};
		return bar.child(
			button(kit, DRAWER_TRIGGER)
				.h(TITLEBAR_H)
				.w_full()
				.min_w(0.0)
				.px(10.0)
				.gap(10.0)
				.label(format!("Sessions, {label}"))
				.has_popup(HasPopup::Dialog)
				.controls(DRAWER)
				.expanded(matches!(s.navigation.overlay, Some(Overlay::Drawer)))
				.on_press_tx(|s: &mut State, tx| {
					s.navigation.overlay = Some(Overlay::Drawer);
					tx.focus("drawer-close", tx.by_keys());
				})
				.child(
					icon(&icons::MENU, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(
					row()
						.pl(12.0)
						.min_w(0.0)
						.gap(9.0)
						.center_y()
						.child(indicator)
						.child(
							text(label)
								.font(UI_MED)
								.color(kit.c.text_base)
								.min_w(0.0)
								.shrink()
								.truncate()
								.a11y_hidden(),
						),
				),
		);
	}
	if s.workspace.preferences.tab_layout != "top" {
		let bar = bar
			.child(menu_trigger(s, kit))
			.child(sidebar_toggle(s, kit));
		return if side {
			bar
		} else {
			bar.child(
				text(if s.navigation.home {
					"Home"
				} else {
					session_label(s)
				})
				.font(UI_MED)
				.color(kit.c.text_base)
				.min_w(0.0)
				.shrink()
				.truncate(),
			)
		};
	}
	let strip_width =
		(width - insets.leading - insets.trailing - 16.0 - 4.0 * ACTION_W - 8.0).max(0.0);
	let cap = (((strip_width + TAB_GAP) / (TAB_MIN + TAB_GAP)).floor() as usize).clamp(1, MAX_TABS);
	let tabs = strip_tabs(s);
	let (visible, hidden) = visible_tabs(&tabs, cap);
	let slots = visible.len() + usize::from(hidden > 0);
	let tab_width =
		((strip_width - TAB_GAP * slots.saturating_sub(1) as f32) / slots.max(1) as f32).min(TAB_MAX);
	bar.child(menu_trigger(s, kit))
		.child(
			current(icon_button(kit, "home", "Home", &HOME_ICON), s.navigation.home, kit)
				.on_press_tx(toggle_home),
		)
		.child(
			icon_button(kit, "search-sessions", "Search sessions", &icons::MAGNIFYING_GLASS)
				.on_press_tx(search),
		)
		.child(
			row()
				.key("top-tabs")
				.role("navigation")
				.label_static("Sessions")
				.shrink()
				.min_w(0.0)
				.gap(TAB_GAP)
				.center_y()
				.clip_soft(0.0)
				.children(
					visible
						.into_iter()
						.map(|index| tab_view(s, kit, &tabs[index]).w(tab_width)),
				)
				.children((hidden > 0).then(|| overflow_button(s, kit, hidden))),
		)
		.child(switch_button(
			icon_button(kit, "new-session", "New session", &icons::PLUS).on_press_tx(new_session),
			s,
		))
}

fn sidebar_toggle(s: &State, kit: &Kit) -> El {
	const TOGGLE: &str = "sidebar-toggle";
	let hidden = s.navigation.sidebar_hidden;
	let label = if hidden {
		"Show sidebar"
	} else {
		"Hide sidebar"
	};
	let glyph = if hidden {
		&icons::SIDEBAR
	} else {
		&icons::SIDEBAR_ACTIVE
	};
	transition_button(
		icon_button(kit, TOGGLE, label, glyph)
			.expanded(!hidden)
			.on_press_tx(|s: &mut State, tx| {
				s.navigation.sidebar_hidden = !s.navigation.sidebar_hidden;
				tx.focus_when_shown(TOGGLE, tx.by_keys());
			}),
		s,
	)
}

pub(super) fn sidebar(s: &State, kit: &Kit, insets: ChromeInsets, top_bar: bool) -> El {
	col()
		.key("side-tabs")
		.w(SIDE_W)
		.h_full()
		.min_h(0.0)
		.px(11.0)
		.pt(10.0)
		.pb(8.0)
		.children((!top_bar).then(|| {
			row()
				.w_full()
				.h(TITLEBAR_H)
				.center_y()
				.pl((insets.leading + 8.0 - 11.0).max(6.0))
				.window_drag()
				.child(menu_trigger(s, kit))
				.child(spacer())
				.child(sidebar_toggle(s, kit))
		}))
		.child(if s.workspace.preferences.tab_layout == "inbox" {
			inbox::items(s, kit, false)
		} else {
			sidebar::items(s, kit, false)
		})
}

fn action(kit: &Kit, key: impl Into<String>, label: &'static str, glyph: &'static Icon) -> El {
	button(kit, key)
		.h(28.0)
		.w_full()
		.px(8.0)
		.gap(8.0)
		.label_static(label)
		.child(icon(glyph, 16.0).color(kit.c.icon_muted).a11y_hidden())
		.child(text(label).font(UI).color(kit.c.text_muted))
}

/// One entry in the top strip. Live coordinator tabs come first; closed saved
/// sessions from the current project keep their previous quick-pick role, and
/// the selected chat is always represented exactly once.
struct StripTab<'a> {
	id:           &'a str,
	session_file: &'a str,
	title:        &'a str,
	project_path: &'a str,
	open:         bool,
	selected:     bool,
	status:       Option<tabs::Status>,
	draft:        bool,
}

fn strip_tabs(s: &State) -> Vec<StripTab<'_>> {
	let mut rows = Vec::with_capacity(s.tabs.len().min(MAX_TABS) + 1);
	for tab in &s.tabs {
		let selected = !s.navigation.home && tabs::is_current(s, tab);
		rows.push(StripTab {
			id: &tab.id,
			session_file: &tab.session_file,
			title: tabs::title(s, tab),
			project_path: &tab.project_path,
			open: true,
			selected,
			status: tabs::status(s, tab),
			draft: selected && s.is_draft(),
		});
	}
	let active = s.workspace.active_session_id.as_str();
	let root = s.workspace.project_path.as_str();
	for session in &s.workspace.sessions {
		if session.archived && session.id != active {
			continue;
		}
		if !root.is_empty() && session.project_path != root && session.id != active {
			continue;
		}
		if s
			.tabs
			.iter()
			.any(|tab| !tab.session_file.is_empty() && tab.session_file == session.id)
		{
			continue;
		}
		let selected = !s.navigation.home && session.id == active;
		rows.push(StripTab {
			id: &session.id,
			session_file: &session.id,
			title: if selected {
				session_label(s)
			} else {
				&session.label
			},
			project_path: &session.project_path,
			open: false,
			selected,
			status: local_status(s, selected),
			draft: selected && s.is_draft(),
		});
	}
	let current_tab = s.workspace.tab_id.as_deref();
	let represented = rows.iter().any(|row| {
		if row.open {
			Some(row.id) == current_tab
		} else if active.is_empty() {
			row.id.is_empty()
		} else {
			row.id == active
		}
	});
	if !represented {
		let selected = !s.navigation.home;
		rows.push(StripTab {
			id: active,
			session_file: "",
			title: session_label(s),
			project_path: root,
			open: false,
			selected,
			status: local_status(s, selected),
			draft: selected && s.is_draft(),
		});
	}
	rows
}

fn local_status(s: &State, selected: bool) -> Option<tabs::Status> {
	if !selected {
		None
	} else if s.dialog.is_some() {
		Some(tabs::Status::NeedsInput)
	} else if s.busy {
		Some(tabs::Status::Running)
	} else {
		None
	}
}

/// Fit the strip, but never drop the selected chat. `hidden` counts rows the
/// overflow control still reaches.
fn visible_tabs(rows: &[StripTab<'_>], cap: usize) -> (Vec<usize>, usize) {
	let cap = cap.clamp(1, MAX_TABS);
	if rows.len() <= cap {
		return ((0..rows.len()).collect(), 0);
	}
	let hidden = rows.len() - cap;
	match rows.iter().position(|row| row.selected) {
		Some(selected) if selected >= cap => ((0..cap - 1).chain([selected]).collect(), hidden),
		_ => ((0..cap).collect(), hidden),
	}
}

fn tab_view(s: &State, kit: &Kit, tab: &StripTab<'_>) -> El {
	let project = project_label(s, tab.project_path);
	let status = tab.status;
	let label = match status {
		Some(status) => format!("{}, {project}, {}", tab.title, status.label()),
		None => format!("{}, {project}", tab.title),
	};
	let mut help = format!("{}\n{project}", tab.title);
	if let Some(status) = status {
		help.push('\n');
		help.push_str(status.label());
	}
	let mark = if tab.draft {
		icon(&icons::PENCIL_LINE, 16.0)
			.color(kit.c.icon_muted)
			.a11y_hidden()
	} else {
		avatar(kit, project)
	};
	let key = format!("tab:{}", tab.id);
	let mut item = button(kit, key.clone())
		.h(28.0)
		.min_w(0.0)
		.px(6.0)
		.gap(6.0)
		.label(label)
		.help(help)
		.child(mark)
		.child(
			text(tab.title)
				.font(if tab.selected { UI_MED } else { UI })
				.color(if tab.selected {
					kit.c.text_base
				} else {
					kit.c.text_muted
				})
				.min_w(0.0)
				.shrink()
				.truncate()
				.a11y_hidden(),
		)
		.children(status.map(|status| {
			icon(status.icon(), 13.0)
				.color(kit.c.icon_muted)
				.help(status.label())
				.a11y_hidden()
		}));
	let id = tab.id.to_owned();
	let press_open = tab.open;
	let menu_file = tab.session_file.to_owned();
	let menu_title = tab.title.to_owned();
	let menu_key = key.clone();
	item = item.on_press_tx(move |s: &mut State, tx| {
		if press_open {
			select_tab(s, tx, &id);
		} else {
			resume(s, tx, &id);
		}
	});
	if !menu_file.is_empty() {
		item = item.on_secondary_press(move |s: &mut State, press, tx| {
			session_menu::open_for(
				s,
				tx,
				&menu_file,
				&menu_title,
				menu_key.clone(),
				Some((press.x, press.y)),
				&menu_key,
			);
		});
	}
	let mut slot = row().h(28.0).w_full().center_y().gap(2.0).child(
		selection_button(current(item, tab.selected, kit), s, tab.open)
			.grow(1.0)
			.min_w(0.0),
	);
	if tab.open && tabs::can_close_id(s, tab.id) {
		let id = tab.id.to_owned();
		let title = tab.title.to_owned();
		slot = slot.child(switch_button(
			button(kit, format!("tab-close:{}", tab.id))
				.size(22.0, 28.0)
				.center()
				.label(format!("Close chat, {title}"))
				.help("Close chat")
				.child(
					icon(&icons::CLOSE, 12.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(move |s: &mut State, _| tabs::close(s, &id)),
			s,
		));
	}
	slot
}

fn overflow_button(s: &State, kit: &Kit, hidden: usize) -> El {
	let label = format!("More chats, {hidden} hidden");
	switch_button(
		button(kit, "top-tabs-overflow")
			.size(ACTION_W, 28.0)
			.center()
			.label(label.clone())
			.help(label)
			.has_popup(HasPopup::Dialog)
			.controls(DRAWER)
			.child(
				icon(&icons::OUTLINE_DOTS, 16.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.on_press_tx(|s: &mut State, tx| {
				s.navigation.overlay = Some(Overlay::Drawer);
				tx.focus("drawer-close", tx.by_keys());
			}),
		s,
	)
}

pub(super) fn session_label(s: &State) -> &str {
	if s.is_draft() || s.workspace.title.trim().is_empty() {
		"Session"
	} else {
		&s.workspace.title
	}
}

pub(super) fn project_name(s: &State) -> &str {
	if s.workspace.project_name.trim().is_empty() {
		std::path::Path::new(&s.workspace.project_path)
			.file_name()
			.and_then(std::ffi::OsStr::to_str)
			.unwrap_or(&s.workspace.project_path)
	} else {
		&s.workspace.project_name
	}
}

pub(super) fn project_label<'a>(s: &'a State, path: &'a str) -> &'a str {
	if path.is_empty() {
		return "Unknown project";
	}
	if let Some(project) = s
		.workspace
		.projects
		.iter()
		.find(|project| project.path == path)
	{
		return &project.label;
	}
	if path == s.workspace.project_path {
		return project_name(s);
	}
	std::path::Path::new(path)
		.file_name()
		.and_then(std::ffi::OsStr::to_str)
		.unwrap_or(path)
}

pub(super) fn overlay(s: &State, kit: &Kit, insets: ChromeInsets, narrow: bool) -> Option<El> {
	if let Some(dialog) = project::overlay(s, kit) {
		return Some(dialog);
	}
	if let Some(action) = session_menu::modal(s, kit) {
		return Some(action);
	}
	if let Some(overlay) = s.navigation.overlay {
		return Some(match overlay {
			Overlay::Menu => menu(s, kit, insets, narrow),
			Overlay::Drawer => drawer(s, kit, insets, narrow),
		});
	}
	session_menu::notice_overlay(s, kit)
}

/// The sessions drawer is navigation, not a session-management modal, so it
/// still mounts above a docked question. Other overlays stay out of that path.
pub(super) fn drawer_overlay(
	s: &State,
	kit: &Kit,
	insets: ChromeInsets,
	narrow: bool,
) -> Option<El> {
	matches!(s.navigation.overlay, Some(Overlay::Drawer)).then(|| drawer(s, kit, insets, narrow))
}

fn dismiss(s: &mut State, tx: &mut Tx, trigger: &'static str) {
	s.navigation.overlay = None;
	tx.return_focus(trigger, tx.focus_visible());
}

fn menu(s: &State, kit: &Kit, insets: ChromeInsets, narrow: bool) -> El {
	let trigger = if narrow { DRAWER_TRIGGER } else { APP_MENU };
	let layout = s.workspace.preferences.tab_layout.as_str();
	let sidebar_header = layout != "top" && !narrow && insets.trailing == 0.0;
	let choose = |value: &'static str, key, label| {
		let selected = layout == value;
		button(kit, key)
			.role("menuitemradio")
			.checked(selected)
			.label_static(label)
			.h(28.0)
			.w_full()
			.px(8.0)
			.gap(8.0)
			.child(
				if selected {
					icon(&icons::CHECK, 16.0).color(kit.c.icon_base)
				} else {
					el().w(16.0)
				}
				.a11y_hidden(),
			)
			.child(text(label).font(UI).color(kit.c.text_base))
			.on_press_tx(move |s: &mut State, tx| {
				s.change_setting("tabLayout", value);
				s.navigation.overlay = None;
				tx.focus_when_shown(trigger, tx.by_keys());
			})
	};
	let menu = col()
		.key(MENU)
		.role("menu")
		.label_static("Window")
		.pin(
			Some(insets.leading + 8.0),
			Some(insets.top + TITLEBAR_H - 2.0 + if sidebar_header { 10.0 } else { 0.0 }),
			None,
			None,
		)
		.w(184.0)
		.padding(4.0)
		.radius(kit.radius.lg)
		.fill(kit.c.bg_base)
		.border(1.0, kit.c.border_base)
		.modal_tx(true, move |s: &mut State, tx| dismiss(s, tx, trigger))
		.child(transition_button(
			action(kit, "menu-open-project", "Open project…", &icons::FOLDER_ADD_LEFT)
				.role("menuitem")
				.on_press_tx(move |s: &mut State, tx| open_project_from(s, tx, trigger)),
			s,
		))
		.child(
			action(kit, "menu-settings", "Settings", &icons::SETTINGS_GEAR)
				.role("menuitem")
				.on_press_tx(move |s: &mut State, tx| s.open_settings_from(trigger, tx)),
		)
		.child(
			action(kit, "menu-automations", "Automations", &icons::OUTLINE_ROTATE_CLOCKWISE)
				.role("menuitem")
				.on_press_tx(move |s: &mut State, tx| {
					dismiss(s, tx, trigger);
					super::automations::open(s, tx, trigger);
				}),
		)
		.child(el().h(1.0).w_full().my(3.0).fill(kit.c.border_muted))
		.child(choose("top", "layout-top", "Top tabs"))
		.child(choose("side", "layout-side", "Side tabs"))
		.child(choose("inbox", "layout-inbox", "Inbox"))
		.child(
			action(kit, "quit", "Close window", &icons::CLOSE)
				.role("menuitem")
				.on_press_tx(move |s: &mut State, tx| {
					dismiss(s, tx, trigger);
					s.request_close();
				}),
		);
	kit.elevate(menu, &kit.elevation.floating)
}

fn drawer(s: &State, kit: &Kit, insets: ChromeInsets, narrow: bool) -> El {
	let trigger = if narrow { DRAWER_TRIGGER } else { APP_MENU };
	let drawer = col()
		.key(DRAWER)
		.role("dialog")
		.label_static("Sessions")
		.pin(Some(8.0), Some(insets.top + TITLEBAR_H + 4.0), None, Some(8.0))
		.w(280.0)
		.padding(8.0)
		.radius(kit.radius.xl)
		.fill(kit.c.bg_base)
		.border(1.0, kit.c.border_base)
		.modal_tx(true, move |s: &mut State, tx| dismiss(s, tx, trigger))
		.child(
			row()
				.w_full()
				.h(36.0)
				.pl(8.0)
				.center_y()
				.child(text("Sessions").font(UI_MED).color(kit.c.text_base))
				.child(spacer())
				.child(
					icon_button(kit, "drawer-close", "Close sessions", &icons::CLOSE)
						.on_press_tx(move |s: &mut State, tx| dismiss(s, tx, trigger)),
				),
		)
		.child(if s.workspace.preferences.tab_layout == "inbox" {
			inbox::items(s, kit, true)
		} else {
			sidebar::items(s, kit, true)
		})
		.child(action(kit, "drawer-quit", "Close window", &icons::CLOSE).on_press_tx(
			move |s: &mut State, tx| {
				dismiss(s, tx, trigger);
				s.request_close();
			},
		));
	el()
		.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
		.child(el().w_full().h_full().fill(kit.c.scrim).a11y_hidden())
		.child(kit.elevate(drawer, &kit.elevation.floating))
}
