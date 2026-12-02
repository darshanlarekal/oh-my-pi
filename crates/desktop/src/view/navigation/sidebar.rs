use std::collections::{BTreeMap, HashMap, HashSet};

use rune::{El, ScrollSpec, col, icon, row, spacer, text};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	DRAWER_TRIGGER, State, action, button, current, icon_button, new_session, open_project_from,
	project_label, resume, search, session_label, transition_button,
};
use crate::{
	DesktopSession,
	view::style::{UI, UI_MED, avatar},
};

const PAGE_SIZE: usize = 10;
const OPEN: &str = "side-open-project";

#[derive(Default)]
pub(super) struct Projects {
	collapsed: HashSet<String>,
	limits:    HashMap<String, usize>,
}

impl Projects {
	fn limit(&self, path: &str) -> usize {
		self.limits.get(path).copied().unwrap_or(PAGE_SIZE)
	}

	pub(super) fn reveal(&mut self, path: &str) {
		self.collapsed.remove(path);
	}
}

#[derive(Default)]
struct Group<'a> {
	visible_limit: usize,
	count:         usize,
	recent:        Vec<&'a DesktopSession>,
	older_active:  Option<&'a DesktopSession>,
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
		.child(transition_button(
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
					.child(tree(s, kit, drawer)),
			),
		)
}

fn tree(s: &State, kit: &Kit, drawer: bool) -> El {
	let active_id = s.workspace.active_session_id.as_str();
	let mut active_indexed = false;
	let mut groups = BTreeMap::<&str, Group<'_>>::new();
	for session in &s.workspace.sessions {
		let path = session.project_path.as_str();
		let group = groups.entry(path).or_insert_with(|| Group {
			visible_limit: if s.navigation.sidebar.collapsed.contains(path) {
				0
			} else {
				s.navigation.sidebar.limit(path)
			},
			..Group::default()
		});
		let active = session.id == active_id;
		active_indexed |= active;
		group.count += 1;
		if group.count <= group.visible_limit {
			group.recent.push(session);
		} else if active {
			group.older_active = Some(session);
		}
	}
	let mut list = col().w_full().gap(3.0).pb(8.0);
	let active_project = s.workspace.project_path.as_str();
	let unindexed = !active_indexed && !s.navigation.home && s.workspace_seen;
	let unindexed = unindexed.then_some(active_id);
	for entry in &s.workspace.projects {
		let sessions = groups.remove(entry.path.as_str()).unwrap_or_default();
		let current = unindexed.filter(|_| entry.path == active_project);
		list = list.child(project(s, kit, &entry.path, &entry.label, sessions, current, drawer));
	}
	if unindexed.is_some()
		&& !active_project.is_empty()
		&& !s
			.workspace
			.projects
			.iter()
			.any(|project| project.path == active_project)
	{
		groups.entry(active_project).or_default();
	}
	for (path, sessions) in groups {
		let current = unindexed.filter(|_| path == active_project);
		list = list.child(project(s, kit, path, project_label(s, path), sessions, current, drawer));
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
	path: &str,
	label: &str,
	group: Group<'_>,
	unindexed: Option<&str>,
	drawer: bool,
) -> El {
	let expanded = !s.navigation.sidebar.collapsed.contains(path);
	let prefix = if drawer { "drawer" } else { "side" };
	let path_owned = path.to_owned();
	let header = button(kit, format!("{prefix}-project:{path}"))
		.h(30.0)
		.w_full()
		.px(8.0)
		.gap(8.0)
		.label(if path.is_empty() {
			label.to_owned()
		} else {
			format!("{label}, {path}")
		})
		.help(if path.is_empty() { label } else { path })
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
			if !collapsed.remove(&path_owned) {
				collapsed.insert(path_owned.clone());
			}
		});
	let mut panel = col().w_full().gap(3.0).child(header);
	if !expanded {
		return panel;
	}
	for session in group.recent.into_iter().chain(group.older_active) {
		panel = panel.child(chat(s, kit, &session.id, &session.label, path, drawer));
	}
	if let Some(id) = unindexed {
		let title = if id.is_empty() {
			"New session"
		} else {
			session_label(s)
		};
		panel = panel.child(chat(s, kit, id, title, path, drawer));
	}
	let shown = s.navigation.sidebar.limit(path);
	if shown < group.count {
		let path_owned = path.to_owned();
		panel = panel.child(
			button(kit, format!("{prefix}-show-more:{path}"))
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
					let next = s.navigation.sidebar.limit(&path_owned);
					let first = s
						.workspace
						.sessions
						.iter()
						.filter(|session| session.project_path == path_owned)
						.nth(next)
						.map(|session| format!("{prefix}-session:{}", session.id));
					s.navigation
						.sidebar
						.limits
						.insert(path_owned.clone(), next.saturating_add(PAGE_SIZE));
					if tx.by_keys()
						&& let Some(first) = first
					{
						tx.scroll_into_view(&first);
						tx.focus_when_shown(first, true);
					}
				}),
		);
	} else if group.count == 0 && unindexed.is_none() {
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

fn chat(s: &State, kit: &Kit, id: &str, title: &str, path: &str, drawer: bool) -> El {
	let selected = !s.navigation.home && s.workspace.active_session_id == id;
	let prefix = if drawer { "drawer" } else { "side" };
	let id = id.to_owned();
	let item = button(kit, format!("{prefix}-session:{id}"))
		.w_full()
		.h(30.0)
		.pl(32.0)
		.pr(8.0)
		.min_w(0.0)
		.label(title)
		.help(if path.is_empty() {
			title.to_owned()
		} else {
			format!("{title}\n{path}")
		})
		.child(
			text(title)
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
	transition_button(current(item, selected, kit), s)
		.on_press_tx(move |s: &mut State, tx| resume(s, tx, &id))
}
