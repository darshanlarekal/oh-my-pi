use rune::{
	ChromeInsets, Current, El, HasPopup, Icon, TextEdit, Tx, col, el, icon, row, spacer, text,
};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	State, TITLEBAR_H, home,
	style::{UI, UI_MED, avatar},
};

mod project;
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
	pub(super) overlay: Option<Overlay>,
	pub(super) query: TextEdit,
	pub(super) home_project: Option<String>,
	pub(super) projects_expanded: bool,
	project_open: Option<project::ProjectOpen>,
	project_path_input: TextEdit,
	sidebar: sidebar::Projects,
}

impl Navigation {
	pub(super) fn reveal_session(&mut self) {
		self.home = false;
		self.overlay = None;
	}

	pub(super) fn project_dialog_active(&self) -> bool {
		self.project_open.is_some()
	}

	pub(super) fn project_opened(&mut self, path: String) {
		self.project_open = None;
		self.home = true;
		self.overlay = None;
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
}

pub(super) fn open_project(s: &mut State, tx: &mut Tx) {
	project::open(s, tx, None);
}

pub(super) fn open_project_from(s: &mut State, tx: &mut Tx, trigger: &'static str) {
	project::open(s, tx, Some(trigger));
}

pub(super) fn transition_blocked(s: &State) -> bool {
	s.switching || s.closing || s.dialog.is_some() || s.navigation.project_dialog_active()
}

pub(super) fn transition_button(item: El, s: &State) -> El {
	if transition_blocked(s) {
		item.disabled(true).opacity(0.55)
	} else {
		item
	}
}

pub(super) fn search(s: &mut State, tx: &mut Tx) {
	show_home(s);
	tx.focus(home::SEARCH, true);
}

fn show_home(s: &mut State) {
	s.navigation.home = true;
	s.navigation.overlay = None;
	s.picker = None;
}

fn toggle_home(s: &mut State, tx: &mut Tx) {
	if s.navigation.home {
		s.navigation.reveal_session();
		tx.focus("composer", tx.by_keys());
	} else {
		show_home(s);
		tx.focus(home::SEARCH, tx.by_keys());
	}
}

pub(super) fn new_session(s: &mut State, tx: &mut Tx) {
	if transition_blocked(s) {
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

pub(super) fn resume(s: &mut State, tx: &mut Tx, id: &str) {
	if transition_blocked(s) {
		return;
	}
	if let Some(session) = s.workspace.sessions.iter().find(|session| session.id == id) {
		s.navigation.sidebar.reveal(&session.project_path);
	}
	s.select_session(id);
	tx.focus("composer", tx.by_keys());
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
	if side {
		return bar.child(menu_trigger(s, kit));
	}
	let strip_width =
		(width - insets.leading - insets.trailing - 16.0 - 4.0 * ACTION_W - 8.0).max(0.0);
	let cap = (((strip_width + TAB_GAP) / (TAB_MIN + TAB_GAP)).floor() as usize).clamp(1, MAX_TABS);
	let shown = tabs(s, cap).count();
	let tab_width =
		((strip_width - TAB_GAP * shown.saturating_sub(1) as f32) / shown.max(1) as f32).min(TAB_MAX);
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
				.children(tabs(s, cap).map(|tab| tab_view(s, kit, tab).w(tab_width))),
		)
		.child(transition_button(
			icon_button(kit, "new-session", "New session", &icons::PLUS).on_press_tx(new_session),
			s,
		))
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
		}))
		.child(sidebar::items(s, kit, false))
}

fn action(kit: &Kit, key: &str, label: &'static str, glyph: &'static Icon) -> El {
	button(kit, key)
		.h(28.0)
		.w_full()
		.px(8.0)
		.gap(8.0)
		.label_static(label)
		.child(icon(glyph, 16.0).color(kit.c.icon_muted).a11y_hidden())
		.child(text(label).font(UI).color(kit.c.text_muted))
}

struct Tab<'a> {
	id:           &'a str,
	label:        &'a str,
	project_path: &'a str,
}

fn tabs(s: &State, max: usize) -> impl Iterator<Item = Tab<'_>> {
	let id = s.workspace.active_session_id.as_str();
	let root = s.workspace.project_path.as_str();
	let recent = s.workspace.sessions.iter().filter(move |session| {
		(!root.is_empty() && session.project_path == root) || session.id == id
	});
	let separate = id.is_empty() || !recent.clone().take(max).any(|session| session.id == id);
	recent
		.take(max - usize::from(separate))
		.map(move |session| Tab {
			id:           &session.id,
			label:        if session.id == id {
				session_label(s)
			} else {
				&session.label
			},
			project_path: &session.project_path,
		})
		.chain(separate.then(|| Tab { id, label: session_label(s), project_path: root }))
}

fn tab_view(s: &State, kit: &Kit, tab: Tab<'_>) -> El {
	let active = tab.id == s.workspace.active_session_id;
	let selected = !s.navigation.home && active;
	let project = project_label(s, tab.project_path);
	let mark = if active && s.is_draft() {
		icon(&icons::PENCIL_LINE, 16.0)
			.color(kit.c.icon_muted)
			.a11y_hidden()
	} else {
		avatar(kit, project)
	};
	let item = button(kit, format!("tab:{}", tab.id))
		.h(28.0)
		.min_w(0.0)
		.px(8.0)
		.gap(6.0)
		.label(format!("{}, {project}", tab.label))
		.help(if tab.project_path.is_empty() {
			tab.label.to_owned()
		} else {
			format!("{}\n{}", tab.label, tab.project_path)
		})
		.child(mark)
		.child(
			text(tab.label)
				.font(if selected { UI_MED } else { UI })
				.color(if selected {
					kit.c.text_base
				} else {
					kit.c.text_muted
				})
				.min_w(0.0)
				.shrink()
				.truncate()
				.a11y_hidden(),
		);
	let id = tab.id.to_owned();
	transition_button(current(item, selected, kit), s)
		.on_press_tx(move |s: &mut State, tx| resume(s, tx, &id))
}

fn session_label(s: &State) -> &str {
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
	match s.navigation.overlay? {
		Overlay::Menu => Some(menu(s, kit, insets, narrow)),
		Overlay::Drawer => Some(drawer(s, kit, insets, narrow)),
	}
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
		.child(sidebar::items(s, kit, true))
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
