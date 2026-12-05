use std::{borrow::Cow, collections::HashSet, rc::Rc};

use rune::{
	Current, El, GrowthSpec, Key, KeyEvent, Mods, ScrollSpec, TextStyle, Tx, col, icon, row, spacer,
	text, text_input,
};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	State, navigation, settings,
	style::{UI, UI_MED, avatar},
};
use crate::DesktopSession;

pub(super) const SEARCH: &str = "home-search-input";
const PROJECT_PICKER: &str = "home-project-picker";
const PROJECT_OPTIONS: &str = "home-project-options";
const PROJECT_ADD: &str = "home-add-project";
const SESSIONS: &str = "home-session-list";
const HOME: TextStyle = TextStyle::new(13.0, 440.0).lh(24.0);
const HOME_MED: TextStyle = TextStyle::new(13.0, 530.0).lh(24.0);
const GRID_W: f32 = 1056.0;
const PROJECTS_W: f32 = 256.0;
const GRID_GAP: f32 = 32.0;

pub(super) fn view(s: &State, kit: &Kit, panel_width: f32) -> El {
	let wide = panel_width >= 920.0;
	let sessions = sessions_column(s, kit, !wide);
	let grid = if wide {
		row()
			.max_w(GRID_W)
			.px(24.0)
			.gap(GRID_GAP)
			.child(projects(s, kit, true))
			.child(sessions)
	} else {
		col()
			.max_w(768.0)
			.px(12.0)
			.gap(12.0)
			.child(projects(s, kit, false))
			.child(sessions)
	};
	col()
		.key("home-page")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.items_center()
		.pt(if wide { 48.0 } else { 20.0 })
		.pb(12.0)
		.child(grid.w_full().grow(1.0).min_h(0.0))
}

fn projects(s: &State, kit: &Kit, wide: bool) -> El {
	let add = navigation::transition_button(
		navigation::button(kit, PROJECT_ADD)
			.size(32.0, if wide { 28.0 } else { 40.0 })
			.center()
			.label_static("Open project…")
			.help("Open project…")
			.child(
				icon(&icons::FOLDER_ADD_LEFT, 16.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.on_press_tx(|s: &mut State, tx| navigation::open_project_from(s, tx, PROJECT_ADD)),
		s,
	);
	let settings = navigation::button(kit, "home-settings")
		.h(28.0)
		.px(8.0)
		.gap(8.0)
		.label_static("Settings")
		.child(
			icon(&icons::SETTINGS_GEAR, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(
			text("Settings")
				.font(HOME)
				.color(kit.c.text_muted)
				.a11y_hidden(),
		)
		.on_press_tx(|s: &mut State, tx| s.open_settings_from("home-settings", tx));
	let automations = navigation::button(kit, "home-automations")
		.size(32.0, if wide { 28.0 } else { 40.0 })
		.center()
		.label_static("Automations")
		.help("Automations")
		.child(
			icon(&icons::OUTLINE_ROTATE_CLOCKWISE, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.on_press_tx(|s: &mut State, tx| super::automations::open(s, tx, "home-automations"));
	let rail = col()
		.key("home-projects")
		.role("navigation")
		.label_static("Projects")
		.gap(if wide { 12.0 } else { 4.0 });
	if wide {
		rail
			.w(PROJECTS_W)
			.min_h(0.0)
			.pt(48.0)
			.child(
				row()
					.w_full()
					.h(28.0)
					.px(8.0)
					.center_y()
					.child(
						text("Projects")
							.role("heading")
							.font(HOME_MED)
							.color(kit.c.text_muted),
					)
					.child(spacer())
					.child(add),
			)
			.child(project_options(s, kit, true))
			.child(
				row()
					.w_full()
					.center_y()
					.gap(4.0)
					.child(settings.grow(1.0))
					.child(automations)
					.children(settings::pairing_indicator(s, kit)),
			)
	} else {
		let open = s.navigation.projects_expanded;
		let selected = s.navigation.home_project.as_deref();
		let label = selected.map_or("All projects", |path| navigation::project_label(s, path));
		let trigger = navigation::transition_button(
			navigation::button(kit, PROJECT_PICKER)
				.h(40.0)
				.grow(1.0)
				.min_w(0.0)
				.px(8.0)
				.gap(8.0)
				.label(format!("Projects: {label}"))
				.help(selected.unwrap_or("Filter by project"))
				.controls(PROJECT_OPTIONS)
				.expanded(open)
				.child(project_mark(kit, selected.is_some(), label))
				.child(
					text(label)
						.font(HOME_MED)
						.color(kit.c.text_base)
						.grow(1.0)
						.min_w(0.0)
						.truncate()
						.a11y_hidden(),
				)
				.child(
					icon(&icons::CHEVRON_DOWN, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(|s: &mut State, tx| {
					if !navigation::transition_blocked(s) {
						s.navigation.projects_expanded = !s.navigation.projects_expanded;
						if s.navigation.projects_expanded {
							tx.focus("home-all-projects", tx.by_keys());
						}
					}
				}),
			s,
		);
		rail
			.w_full()
			.on_key(|s: &mut State, key, tx| {
				if key.key != Key::Escape || !s.navigation.projects_expanded {
					return false;
				}
				s.navigation.projects_expanded = false;
				tx.return_focus(PROJECT_PICKER, tx.by_keys());
				true
			})
			.child(row().w_full().center_y().gap(4.0).child(trigger).child(add))
			.children(open.then(|| project_options(s, kit, false)))
			.child(
				row()
					.w_full()
					.center_y()
					.gap(4.0)
					.child(settings)
					.child(automations)
					.children(settings::pairing_indicator(s, kit)),
			)
	}
}

fn project_options(s: &State, kit: &Kit, wide: bool) -> El {
	let mut names = HashSet::new();
	let duplicates: HashSet<_> = s
		.workspace
		.projects
		.iter()
		.filter_map(|project| {
			(!names.insert(project.label.as_str())).then_some(project.label.as_str())
		})
		.collect();
	let projects = col()
		.w_full()
		.gap(4.0)
		.child(project_option(s, kit, "All projects", None, false, wide))
		.children(s.workspace.projects.iter().map(|project| {
			project_option(
				s,
				kit,
				&project.label,
				Some(&project.path),
				duplicates.contains(project.label.as_str()),
				wide,
			)
		}))
		.children(s.workspace.projects_loading.then(|| {
			text("Loading projects…")
				.role("status")
				.font(UI)
				.color(kit.c.text_muted)
				.px(8.0)
				.py(6.0)
		}));
	let viewport = col()
		.key(PROJECT_OPTIONS)
		.w_full()
		.min_h(0.0)
		.scroll(ScrollSpec::default())
		.child(projects);
	kit.scroll_bar(if wide {
		viewport.grow(1.0)
	} else {
		viewport.max_h(168.0)
	})
}

fn project_mark(kit: &Kit, directory: bool, label: &str) -> El {
	if directory {
		avatar(kit, label)
	} else {
		icon(&icons::FOLDER, 16.0)
			.color(kit.c.icon_muted)
			.a11y_hidden()
	}
}

fn project_option(
	s: &State,
	kit: &Kit,
	name: &str,
	path: Option<&str>,
	duplicate: bool,
	wide: bool,
) -> El {
	let selected = s.navigation.home_project.as_deref() == path;
	let key = path.map_or_else(|| "home-all-projects".to_owned(), |p| format!("home-project:{p}"));
	let item = navigation::button(kit, key)
		.w_full()
		.h(if duplicate { 42.0 } else { 32.0 })
		.px(8.0)
		.gap(8.0)
		.label(path.map_or_else(|| name.to_owned(), |path| format!("{name}, {path}")))
		.child(project_mark(kit, path.is_some(), name))
		.child(
			col()
				.grow(1.0)
				.min_w(0.0)
				.child(text(name).font(HOME_MED).color(kit.c.text_base).truncate())
				.children(
					path
						.filter(|_| duplicate)
						.map(|path| text(path).font(UI).color(kit.c.text_muted).truncate()),
				)
				.a11y_hidden(),
		);
	let item = if let Some(path) = path {
		item.help(path)
	} else {
		item
	};
	let item = if selected {
		item.fill(kit.c.layer_03).current(Current::Page)
	} else {
		item
	};
	let path = path.map(str::to_owned);
	navigation::transition_button(item, s).on_press_tx(move |s: &mut State, tx| {
		if navigation::transition_blocked(s) {
			return;
		}
		if s.navigation.home_project != path {
			s.navigation.home_project.clone_from(&path);
			tx.scroll_to_instant(SESSIONS, 0.0, 0.0);
		}
		s.navigation.projects_expanded = false;
		if !wide {
			tx.return_focus(PROJECT_PICKER, tx.by_keys());
		}
	})
}

fn search_field(s: &State, kit: &Kit) -> El {
	let editing = s.navigation.query.focused;
	let field = row()
		.key("home-search")
		.role("group")
		.w_full()
		.h(36.0)
		.pl(12.0)
		.pr(6.0)
		.center_y()
		.gap(8.0)
		.radius(kit.radius.md)
		.fill(if editing {
			kit.c.layer_02
		} else {
			kit.c.layer_01
		})
		.focus_within_ring(1.0, -1.0, kit.c.border_focus)
		.child(
			icon(&icons::MAGNIFYING_GLASS, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(
			text_input(&s.navigation.query, HOME)
				.key(SEARCH)
				.role("searchbox")
				.label_static("Search sessions")
				.single_line()
				.spellcheck(false)
				.grow(1.0)
				.min_w(0.0)
				.h(24.0)
				.color(kit.c.text_base)
				.placeholder("Search sessions or paste an ID", kit.c.text_faint)
				.caret(kit.c.text_base, kit.selection())
				.on_edit(|s: &mut State| &mut s.navigation.query)
				.on_input_change(|_: &mut State, tx| tx.scroll_to_instant(SESSIONS, 0.0, 0.0))
				.on_input_key(|s: &mut State, event, tx| {
					if event.mods != Mods::default() || !matches!(event.key, Key::Enter | Key::Down) {
						return false;
					}
					let query = s.navigation.query.text.trim().to_lowercase();
					if event.key == Key::Enter && query.is_empty() {
						return false;
					}
					let id = filtered(s, &query)
						.next()
						.map(|(_, session)| session.id.clone());
					if let Some(id) = id {
						if event.key == Key::Enter {
							navigation::resume(s, tx, &id);
						} else {
							focus_session(tx, &id);
						}
					}
					true
				}),
		);
	field.children((!s.navigation.query.text.is_empty()).then(|| {
		navigation::button(kit, "home-search-clear")
			.size(24.0, 24.0)
			.center()
			.label_static("Clear search")
			.help("Clear search")
			.child(
				icon(&icons::CLOSE, 16.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.on_press_tx(|s: &mut State, tx| {
				s.navigation.query.replace_text("");
				tx.scroll_to_instant(SESSIONS, 0.0, 0.0);
				tx.focus(SEARCH, tx.by_keys());
			})
	}))
}

fn filtered<'a>(s: &'a State, query: &'a str) -> impl Iterator<Item = (usize, &'a DesktopSession)> {
	let exact_id = navigation::saved_session_by_id(s, query);
	let selected = s.navigation.home_project.as_deref();
	let project_matches: HashSet<_> = if query.is_empty() || exact_id.is_some() {
		HashSet::new()
	} else {
		s.workspace
			.projects
			.iter()
			.filter(|project| {
				project.label.to_lowercase().contains(query)
					|| project.path.to_lowercase().contains(query)
			})
			.map(|project| project.path.as_str())
			.collect()
	};
	let unknown_matches = "unknown project".contains(query);
	s.workspace
		.sessions
		.iter()
		.enumerate()
		.filter(move |(index, session)| {
			if let Some(exact) = exact_id {
				return *index == exact;
			}
			let archived = s.navigation.home_archived;
			(if archived {
				session.archived
			} else {
				!query.is_empty() || !session.archived
			}) && selected.is_none_or(|path| path == session.project_path)
				&& (query.is_empty()
					|| project_matches.contains(session.project_path.as_str())
					|| (session.project_path.is_empty() && unknown_matches)
					|| session.label.to_lowercase().contains(query))
		})
}

enum Line {
	Group(usize),
	Session(usize),
}

fn sessions_column(s: &State, kit: &Kit, compact: bool) -> El {
	let query = s.navigation.query.text.trim().to_lowercase();
	let mut lines = Vec::new();
	let mut group = None;
	for (index, session) in filtered(s, &query) {
		if group != Some(session.group.as_str()) {
			group = Some(session.group.as_str());
			lines.push(Line::Group(index));
		}
		lines.push(Line::Session(index));
	}
	let column = col()
		.key("home-sessions")
		.max_w(720.0)
		.w_full()
		.grow(1.0)
		.shrink()
		.min_h(0.0)
		.min_w(0.0)
		.child(
			row()
				.w_full()
				.center_y()
				.gap(8.0)
				.child(search_field(s, kit).grow(1.0).shrink().min_w(0.0))
				.child(
					navigation::button(kit, "home-global-search")
						.size(36.0, 36.0)
						.center()
						.label_static("Search all session servers")
						.help("Search all session servers")
						.child(
							icon(&icons::MAGNIFYING_GLASS, 16.0)
								.color(kit.c.icon_muted)
								.a11y_hidden(),
						)
						.on_press_tx(|s: &mut State, tx| {
							super::commands::open_sessions(s, tx, "home-global-search")
						}),
				)
				.child(navigation::transition_button(
					navigation::button(kit, "home-new")
						.h(36.0)
						.px(8.0)
						.gap(7.0)
						.label_static("New session")
						.child(
							icon(&icons::EDIT, 16.0)
								.color(kit.c.icon_muted)
								.a11y_hidden(),
						)
						.child(
							text("New session")
								.font(UI)
								.color(kit.c.text_muted)
								.a11y_hidden(),
						)
						.on_press_tx(navigation::new_session),
					s,
				))
				.child(
					navigation::button(kit, "home-archive-filter")
						.h(36.0)
						.px(8.0)
						.gap(7.0)
						.label_static("Archived sessions")
						.help(if s.navigation.home_archived {
							"Show active sessions"
						} else {
							"Show archived sessions"
						})
						.checked(s.navigation.home_archived)
						.fill(if s.navigation.home_archived {
							kit.c.layer_01
						} else {
							kit.c.bg_base
						})
						.child(
							icon(&icons::ARCHIVE, 16.0)
								.color(kit.c.icon_muted)
								.a11y_hidden(),
						)
						.child(
							text("Archived")
								.font(UI)
								.color(if s.navigation.home_archived {
									kit.c.text_base
								} else {
									kit.c.text_muted
								})
								.a11y_hidden(),
						)
						.on_press_tx(|s: &mut State, tx| {
							s.navigation.home_archived = !s.navigation.home_archived;
							tx.scroll_to_instant(SESSIONS, 0.0, 0.0);
						}),
				),
		)
		.children((!s.status.is_empty() && s.status != "Starting…").then(|| {
			text(s.status.as_str())
				.key("home-status")
				.role("status")
				.font(UI)
				.color(kit.c.text_muted)
				.w_full()
				.wrap_anywhere()
				.px(12.0)
				.mt(12.0)
		}));
	let list = if lines.is_empty() {
		let empty = if !s.workspace_seen && s.status.starts_with("Startup failed") {
			"Sessions could not be loaded."
		} else if !s.workspace_seen || s.workspace.projects_loading {
			"Loading sessions…"
		} else if !query.is_empty() {
			"No sessions match your search."
		} else if s.navigation.home_archived {
			"No archived sessions in this project."
		} else if s.navigation.home_project.is_some() {
			"No saved sessions in this project. Start a new session to begin."
		} else {
			"No saved sessions yet. Start a new session to begin."
		};
		text(empty)
			.role("status")
			.font(UI_MED)
			.color(kit.c.text_muted)
			.px(12.0)
			.wrap()
	} else {
		let lines = Rc::new(lines);
		let keys = Rc::clone(&lines);
		let kit = kit.clone();
		col()
			.key("home-session-rows")
			.w_full()
			.pb(24.0)
			.growth(GrowthSpec::default())
			.virtual_rows(
				lines.len(),
				40.0,
				move |s: &State, index| {
					Cow::Owned(match keys[index] {
						Line::Group(i) => format!("home-group:{}", s.workspace.sessions[i].group),
						Line::Session(i) => format!("home-row:{}", s.workspace.sessions[i].id),
					})
				},
				move |s: &State, index| match lines[index] {
					Line::Group(i) => row()
						.w_full()
						.h(if index == 0 { 36.0 } else { 48.0 })
						.pl(12.0)
						.center_y()
						.child(group_label(&s.workspace.sessions[i].group, &kit)),
					Line::Session(i) => {
						let lines = Rc::clone(&lines);
						session_row(s, &kit, &s.workspace.sessions[i]).on_key(
							move |s: &mut State, event, tx| session_keypress(s, &lines, index, event, tx),
						)
					},
				},
			)
			.virtual_overscan(0.75, 0.5)
	};
	column.child(
		kit.scroll_bar(
			col()
				.key(SESSIONS)
				.role("list")
				.label_static("Sessions")
				.w_full()
				.grow(1.0)
				.min_h(0.0)
				.mt(if compact { 10.0 } else { 16.0 })
				.scroll(ScrollSpec::default())
				.child(list),
		),
	)
}

fn session_key(id: &str) -> String {
	format!("home-session:{id}")
}

fn focus_session(tx: &mut Tx, id: &str) {
	tx.scroll_into_view(format!("home-row:{id}"));
	tx.focus_when_shown(session_key(id), true);
}

fn session_keypress(
	s: &State,
	lines: &[Line],
	index: usize,
	event: &KeyEvent,
	tx: &mut Tx,
) -> bool {
	if event.mods != Mods::default() || navigation::transition_blocked(s) {
		return false;
	}
	let is_session = |line: &&Line| matches!(line, Line::Session(_));
	let next = match event.key {
		Key::Up => lines[..index].iter().rev().find(is_session),
		Key::Down => lines[index + 1..].iter().find(is_session),
		Key::Home => lines.iter().find(is_session),
		Key::End => lines.iter().rev().find(is_session),
		_ => return false,
	};
	if let Some(Line::Session(i)) = next {
		focus_session(tx, &s.workspace.sessions[*i].id);
	}
	true
}

fn group_label(label: &str, kit: &Kit) -> El {
	text(label)
		.role("heading")
		.font(HOME)
		.color(kit.c.text_muted)
}

fn session_row(s: &State, kit: &Kit, session: &DesktopSession) -> El {
	let project = navigation::project_label(s, &session.project_path);
	let active = s.workspace.active_session_id == session.id;
	let id = session.id.clone();
	let item_key = session_key(&id);
	let meta = if session.pinned {
		if session.archived {
			format!("{project}, pinned, archived")
		} else {
			format!("{project}, pinned")
		}
	} else if session.archived {
		format!("{project}, archived")
	} else {
		project.to_owned()
	};
	let item = navigation::button(kit, item_key.clone())
		.h(40.0)
		.w_full()
		.min_w(0.0)
		.px(12.0)
		.gap(6.0)
		.label(format!("{}, {meta}", session.label))
		.help(if session.project_path.is_empty() {
			format!("{}\n{project}", session.label)
		} else {
			format!("{}\n{}", session.label, session.project_path)
		})
		.child(avatar(kit, project))
		.child(
			text(session.label.as_str())
				.font(if active { HOME_MED } else { HOME })
				.color(if session.archived && !active {
					kit.c.text_muted
				} else {
					kit.c.text_base
				})
				.min_w(0.0)
				.shrink()
				.truncate()
				.a11y_hidden(),
		)
		.child(
			text(meta)
				.font(HOME)
				.color(kit.c.text_muted)
				.max_w(140.0)
				.shrink()
				.truncate()
				.a11y_hidden(),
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
	let press_id = id.clone();
	let press_title = session.label.clone();
	let press_anchor = item_key.clone();
	let press_return = item_key.clone();
	let main = navigation::transition_button(item, s)
		.on_secondary_press(move |s: &mut State, press, tx| {
			navigation::open_session_menu(
				s,
				tx,
				&press_id,
				&press_title,
				press_anchor.clone(),
				Some((press.x, press.y)),
				&press_return,
			);
		})
		.on_press_tx(move |s: &mut State, tx| navigation::resume(s, tx, &id));
	let menu_id = session.id.clone();
	let menu_title = if active && !s.workspace.title.trim().is_empty() {
		s.workspace.title.clone()
	} else {
		session.label.clone()
	};
	let menu_anchor = item_key.clone();
	let menu_return = item_key;
	row()
		.key(format!("home-row:{}", session.id))
		.w_full()
		.h(40.0)
		.gap(2.0)
		.center_y()
		.child(main.grow(1.0).min_w(0.0))
		.child(
			navigation::button(kit, format!("home-session-menu:{}", session.id))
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
					navigation::open_session_menu(
						s,
						tx,
						&menu_id,
						&menu_title,
						menu_anchor.clone(),
						point,
						&menu_return,
					);
				}),
		)
}
