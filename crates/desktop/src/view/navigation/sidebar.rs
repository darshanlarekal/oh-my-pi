use std::{
	borrow::Cow,
	collections::{BTreeMap, HashMap, HashSet},
};

use rune::{El, ScrollSpec, col, icon, row, spacer, text};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	DRAWER_TRIGGER, State, action, button, current, icon_button, new_session, new_session_in,
	open_project_from, project_label, resume, search, selection_button, session_label, session_menu,
	switch_button, tabs, transition_button,
};
use crate::{
	DesktopSession, DesktopTab,
	view::style::{UI, UI_MED, avatar},
};

const PAGE_SIZE: usize = 10;
const OPEN: &str = "side-open-project";

#[derive(Default)]
pub(super) struct Projects {
	collapsed: HashSet<String>,
	limits:    HashMap<String, usize>,
	order:     Vec<usize>,
}

impl Projects {
	fn limit(&self, path: &str) -> usize {
		self.limits.get(path).copied().unwrap_or(PAGE_SIZE)
	}

	pub(super) fn reveal(&mut self, path: &str) {
		self.collapsed.remove(path);
	}

	/// Keep the rows the user has already seen in order, even if resuming a
	/// session updates its last-modified time. New rows keep their incoming
	/// slots.
	pub(super) fn update_order(&mut self, previous: &[DesktopSession], next: &[DesktopSession]) {
		if previous.is_empty() || next.is_empty() {
			self.order.clear();
			return;
		}
		if previous.len() == next.len() && previous.iter().zip(next).all(|(a, b)| a.id == b.id) {
			return;
		}
		let mut introduced: HashMap<_, _> = next
			.iter()
			.enumerate()
			.map(|(index, row)| (row.id.as_str(), index))
			.collect();
		let retained: Vec<_> = self
			.sessions(previous)
			.filter_map(|row| introduced.remove(row.id.as_str()))
			.collect();
		let mut retained = retained.into_iter();
		self.order = next
			.iter()
			.enumerate()
			.map(|(index, row)| {
				if introduced.contains_key(row.id.as_str()) {
					index
				} else {
					retained.next().expect("one slot per retained session")
				}
			})
			.collect();
	}

	fn sessions<'a>(
		&'a self,
		published: &'a [DesktopSession],
	) -> impl Iterator<Item = &'a DesktopSession> {
		(0..published.len())
			.map(move |index| &published[self.order.get(index).copied().unwrap_or(index)])
	}
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Scope<'a> {
	Project(&'a str),
	Remote(&'a str),
}

impl<'a> Scope<'a> {
	fn key(self) -> Cow<'a, str> {
		match self {
			Self::Project(path) => Cow::Borrowed(path),
			Self::Remote(alias) => Cow::Owned(format!("ssh:{alias}")),
		}
	}

	fn location(self) -> &'a str {
		match self {
			Self::Project(path) | Self::Remote(path) => path,
		}
	}
}

enum Chat<'a> {
	Saved(&'a DesktopSession, Option<&'a DesktopTab>),
	Live(&'a DesktopTab),
	Current,
}

#[derive(Default)]
struct Group<'a> {
	count: usize,
	rows:  Vec<Chat<'a>>,
	next:  Option<(usize, &'a str)>,
}

pub(super) fn items(s: &State, kit: &Kit, drawer: bool) -> El {
	let (new_key, search_key, settings_key) = if drawer {
		("drawer-new", "drawer-search", "drawer-settings")
	} else {
		("side-new", "side-search", "side-settings")
	};
	let mut heading = row().w_full().h(30.0).px(8.0).center_y().child(
		text("Sessions")
			.role("heading")
			.font(UI_MED)
			.color(kit.c.text_muted),
	);
	if !drawer {
		heading = heading.child(spacer()).child(transition_button(
			icon_button(kit, OPEN, "Open project…", &icons::PLUS)
				.size(28.0, 28.0)
				.on_press_tx(|s: &mut State, tx| open_project_from(s, tx, OPEN)),
			s,
		));
	}
	col()
		.role("navigation")
		.label_static("Sessions")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.gap(3.0)
		.child(switch_button(
			action(kit, new_key, "New session", &icons::EDIT).on_press_tx(new_session),
			s,
		))
		.child(
			action(kit, search_key, "Search sessions", &icons::MAGNIFYING_GLASS).on_press_tx(search),
		)
		.child(action(kit, settings_key, "Settings", &icons::SETTINGS_GEAR).on_press_tx(
			move |s: &mut State, tx| {
				s.open_settings_from(if drawer { DRAWER_TRIGGER } else { settings_key }, tx);
			},
		))
		.child(
			action(
				kit,
				if drawer {
					"drawer-automations"
				} else {
					"side-automations"
				},
				"Automations",
				&icons::OUTLINE_ROTATE_CLOCKWISE,
			)
			.on_press_tx(move |s: &mut State, tx| {
				crate::view::automations::open(
					s,
					tx,
					if drawer {
						DRAWER_TRIGGER
					} else {
						"side-automations"
					},
				);
			}),
		)
		.children(drawer.then(|| {
			transition_button(
				action(kit, "drawer-open-project", "Open project…", &icons::FOLDER_ADD_LEFT)
					.on_press_tx(|s: &mut State, tx| open_project_from(s, tx, DRAWER_TRIGGER)),
				s,
			)
		}))
		.child(heading.mt(12.0))
		.child(
			kit.scroll_bar(
				col()
					.key(if drawer {
						"drawer-session-list"
					} else {
						"side-session-list"
					})
					.w_full()
					.grow(1.0)
					.min_h(0.0)
					.scroll(ScrollSpec::default())
					.scroll_anchor()
					.child(tree(s, kit, drawer)),
			),
		)
}

fn tab_file<'a>(s: &'a State, tab: &'a DesktopTab) -> &'a str {
	if tabs::is_current(s, tab) {
		&s.workspace.active_session_id
	} else {
		&tab.session_file
	}
}

fn tree(s: &State, kit: &Kit, drawer: bool) -> El {
	let active_file = s.workspace.active_session_id.as_str();
	let mut active_indexed = false;
	let mut groups = BTreeMap::<Scope<'_>, Group<'_>>::new();
	// A live worker changes the row's controls, not its location in the history.
	let mut live_files: HashMap<_, _> = s
		.tabs
		.iter()
		.filter_map(|tab| {
			let file = tab_file(s, tab);
			(tab.remote_alias.is_none() && !file.is_empty()).then_some((file, tab))
		})
		.collect();
	for session in s.navigation.sidebar.sessions(&s.workspace.sessions) {
		let live = live_files.remove(session.id.as_str());
		let active = session.id == active_file;
		if session.archived && live.is_none() && !active {
			continue;
		}
		active_indexed |= active;
		let path = session.project_path.as_str();
		let group = groups.entry(Scope::Project(path)).or_default();
		group.count += 1;
		if s.navigation.sidebar.collapsed.contains(path) {
			continue;
		}
		if group.count <= s.navigation.sidebar.limit(path) || live.is_some() || active {
			group.rows.push(Chat::Saved(session, live));
		} else {
			group.next.get_or_insert((group.count, session.id.as_str()));
		}
	}
	let mut current_tab_present = false;
	for tab in &s.tabs {
		let current = tabs::is_current(s, tab);
		current_tab_present |= current;
		let scope = if let Some(alias) = tab.remote_alias.as_deref() {
			Scope::Remote(alias)
		} else {
			let file = tab_file(s, tab);
			if !file.is_empty() && !live_files.contains_key(file) {
				continue;
			}
			Scope::Project(if current {
				&s.workspace.project_path
			} else {
				&tab.project_path
			})
		};
		let group = groups.entry(scope).or_default();
		group.count += 1;
		group.rows.push(Chat::Live(tab));
	}
	if !active_indexed && !current_tab_present && !s.navigation.home && s.workspace_seen {
		let scope = s
			.workspace
			.remote
			.as_ref()
			.map_or(Scope::Project(&s.workspace.project_path), |remote| Scope::Remote(&remote.alias));
		let group = groups.entry(scope).or_default();
		group.count += 1;
		group.rows.push(Chat::Current);
	}
	let mut list = col().w_full().gap(3.0).pb(8.0);
	for entry in &s.workspace.projects {
		let scope = Scope::Project(&entry.path);
		let group = groups.remove(&scope).unwrap_or_default();
		list = list.child(project(s, kit, scope, &entry.label, group, drawer));
	}
	for (scope, group) in groups {
		let label = match scope {
			Scope::Project(path) => project_label(s, path),
			Scope::Remote(alias) => alias,
		};
		list = list.child(project(s, kit, scope, label, group, drawer));
	}
	if s.workspace.projects_loading {
		list = list.child(
			text("Loading projects…")
				.role("status")
				.font(UI)
				.color(kit.c.text_muted)
				.px(8.0)
				.py(6.0),
		);
	}
	list
}

fn project(
	s: &State,
	kit: &Kit,
	scope: Scope<'_>,
	label: &str,
	group: Group<'_>,
	drawer: bool,
) -> El {
	let key = scope.key();
	let expanded = !s.navigation.sidebar.collapsed.contains(key.as_ref());
	let prefix = if drawer { "drawer" } else { "side" };
	let collapse_key = key.to_string();
	let header = button(kit, format!("{prefix}-project:{key}"))
		.h(30.0)
		.grow(1.0)
		.shrink()
		.min_w(0.0)
		.px(8.0)
		.gap(8.0)
		.label(match scope {
			Scope::Project("") => label.to_owned(),
			Scope::Project(path) => format!("{label}, {path}"),
			Scope::Remote(alias) => format!("Remote sessions on {alias}"),
		})
		.help(if scope.location().is_empty() {
			label
		} else {
			scope.location()
		})
		.expanded(expanded)
		.child(avatar(kit, label))
		.child(
			text(label)
				.font(UI)
				.color(kit.c.text_base)
				.grow(1.0)
				.min_w(0.0)
				.truncate()
				.a11y_hidden(),
		)
		.children((!expanded && group.count > 0).then(|| {
			text(group.count.to_string())
				.font(UI)
				.color(kit.c.text_muted)
				.a11y_hidden()
		}))
		.child(
			icon(
				if expanded {
					&icons::CHEVRON_DOWN
				} else {
					&icons::CHEVRON_RIGHT
				},
				14.0,
			)
			.color(kit.c.icon_muted)
			.a11y_hidden(),
		)
		.on_press(move |s: &mut State| {
			let collapsed = &mut s.navigation.sidebar.collapsed;
			if !collapsed.remove(&collapse_key) {
				collapsed.insert(collapse_key.clone());
			}
		});
	let mut header_row = row().w_full().h(30.0).gap(2.0).center_y().child(header);
	if let Scope::Project(path) = scope
		&& !path.is_empty()
	{
		let new_path = path.to_owned();
		header_row = header_row.child(switch_button(
			button(kit, format!("{prefix}-project-new:{path}"))
				.size(28.0, 28.0)
				.center()
				.label(format!("New session in {label}, {path}"))
				.help(format!("New session in {label}\n{path}"))
				.child(
					icon(&icons::PLUS, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(move |s: &mut State, tx| new_session_in(s, tx, &new_path)),
			s,
		));
	}
	let mut panel = col().w_full().gap(3.0).child(header_row);
	if !expanded {
		return panel;
	}
	let is_empty = group.rows.is_empty();
	for chat in group.rows {
		panel = panel.child(chat_row(s, kit, chat, scope.location(), drawer));
	}
	if let Some((position, file)) = group.next {
		let first = format!("{prefix}-session:{file}");
		let path_owned = key.into_owned();
		panel = panel.child(
			button(kit, format!("{prefix}-show-more:{path_owned}"))
				.w_full()
				.h(30.0)
				.pl(32.0)
				.pr(8.0)
				.label(format!("Show more sessions in {label}"))
				.child(
					text("Show more")
						.font(UI)
						.color(kit.c.text_muted)
						.a11y_hidden(),
				)
				.on_press_tx(move |s: &mut State, tx| {
					let next = s
						.navigation
						.sidebar
						.limit(&path_owned)
						.saturating_add(PAGE_SIZE)
						.max(position);
					s.navigation.sidebar.limits.insert(path_owned.clone(), next);
					if tx.by_keys() {
						tx.scroll_into_view(&first);
						tx.focus_when_shown(first.clone(), true);
					}
				}),
		);
	} else if is_empty {
		panel = panel.child(
			text("No saved sessions")
				.font(UI)
				.color(kit.c.text_muted)
				.pl(32.0)
				.py(4.0),
		);
	}
	panel
}

fn chat_row(s: &State, kit: &Kit, chat: Chat<'_>, location: &str, drawer: bool) -> El {
	let (file, title, tab) = match chat {
		Chat::Saved(session, live) => (session.id.as_str(), session.label.as_str(), live),
		Chat::Live(tab) => (tab_file(s, tab), tabs::title(s, tab), Some(tab)),
		Chat::Current => (
			s.workspace.active_session_id.as_str(),
			if s.workspace.active_session_id.is_empty() {
				"New session"
			} else {
				session_label(s)
			},
			None,
		),
	};
	let selected = !s.navigation.home
		&& s.automations.is_none()
		&& tab.map_or(file == s.workspace.active_session_id, |tab| tabs::is_current(s, tab));
	let status = tab.map_or_else(|| super::local_status(s, selected), |tab| tabs::status(s, tab));
	let draft = tab
		.filter(|tab| file.is_empty() && tab.remote_alias.is_none())
		.and_then(|tab| tabs::draft_text(s, tab))
		.and_then(|text| text.lines().next());
	let title = draft.unwrap_or(title);
	let prefix = if drawer { "drawer" } else { "side" };
	let key = if file.is_empty() {
		format!("{prefix}-draft:{}", tab.map_or("", |tab| tab.id.as_str()))
	} else {
		format!("{prefix}-session:{file}")
	};
	let mut label = title.to_owned();
	if let Some(status) = status {
		label.push_str(", ");
		label.push_str(status.label());
	}
	let help = if location.is_empty() {
		label.clone()
	} else {
		format!("{label}\n{location}")
	};
	let mut item = button(kit, key.clone())
		.h(30.0)
		.grow(1.0)
		.pl(32.0)
		.pr(8.0)
		.gap(6.0)
		.min_w(0.0)
		.label(label)
		.help(help)
		.children(draft.is_some().then(|| {
			icon(&icons::PENCIL_LINE, 13.0)
				.color(kit.c.icon_muted)
				.a11y_hidden()
		}))
		.child(
			text(title)
				.font(if selected { UI_MED } else { UI })
				.color(if selected {
					kit.c.text_base
				} else {
					kit.c.text_muted
				})
				.min_w(0.0)
				.grow(1.0)
				.shrink()
				.truncate()
				.a11y_hidden(),
		)
		.children(status.map(|status| {
			icon(status.icon(), 13.0)
				.color(kit.c.icon_muted)
				.a11y_hidden()
		}));
	if !file.is_empty() {
		let id = file.to_owned();
		let menu_title = title.to_owned();
		let anchor = if drawer {
			DRAWER_TRIGGER.to_owned()
		} else {
			key
		};
		item = item.on_secondary_press(move |s: &mut State, press, tx| {
			session_menu::open_for(
				s,
				tx,
				&id,
				&menu_title,
				anchor.clone(),
				Some((press.x, press.y)),
				&anchor,
			);
		});
	}
	item = if let Some(tab) = tab {
		let id = tab.id.clone();
		item.on_press_tx(move |s: &mut State, tx| super::select_tab(s, tx, &id))
	} else {
		let file = file.to_owned();
		item.on_press_tx(move |s: &mut State, tx| resume(s, tx, &file))
	};
	let mut slot = row()
		.w_full()
		.h(30.0)
		.center_y()
		.gap(2.0)
		.child(selection_button(current(item, selected, kit), s, tab.is_some()));
	if let Some(tab) = tab.filter(|tab| tabs::can_close(s, tab)) {
		let id = tab.id.clone();
		slot = slot.child(switch_button(
			button(kit, format!("{prefix}-close:{id}"))
				.size(24.0, 30.0)
				.center()
				.label(format!("Close chat, {title}"))
				.help("Close chat")
				.child(
					icon(&icons::CLOSE, 13.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(move |s: &mut State, _| tabs::close(s, &id)),
			s,
		));
	}
	slot
}
