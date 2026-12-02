use rune::{El, Key, ScrollSpec, TextStyle, col, icon, row, spacer, text, text_input};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	State, navigation,
	style::{UI, UI_MED, avatar},
};
use crate::DesktopSession;

pub(super) const SEARCH: &str = "home-search-input";
const HOME: TextStyle = TextStyle::new(13.0, 440.0).lh(24.0);
const HOME_MED: TextStyle = TextStyle::new(13.0, 530.0).lh(24.0);
const GRID_W: f32 = 1056.0;
const PROJECTS_W: f32 = 256.0;
const GRID_GAP: f32 = 32.0;

pub(super) fn view(s: &State, kit: &Kit, panel_width: f32) -> El {
	let wide = panel_width >= 1008.0;
	let compact = panel_width < 768.0;
	let sessions = sessions_column(s, kit, compact);
	let grid = if wide {
		row()
			.w_full()
			.max_w(GRID_W)
			.px(24.0)
			.gap(GRID_GAP)
			.child(projects(s, kit, false))
			.child(sessions)
	} else {
		col()
			.w_full()
			.max_w(768.0)
			.px(12.0)
			.children((!navigation::project_name(s).is_empty()).then(|| projects(s, kit, true)))
			.child(sessions)
	};
	col()
		.key("home-page")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.scroll(ScrollSpec::default())
		.child(
			col()
				.w_full()
				.items_center()
				.pt(if compact { 20.0 } else { 48.0 })
				.pb(44.0)
				.child(grid),
		)
}

fn projects(s: &State, kit: &Kit, compact: bool) -> El {
	let project = navigation::project_name(s);
	let badge = row()
		.h(32.0)
		.gap(8.0)
		.center_y()
		.min_w(0.0)
		.child(avatar(kit, project))
		.child(text(project).font(HOME).color(kit.c.text_muted).truncate());
	let heading = text("Projects").font(HOME).color(kit.c.text_muted);
	if compact {
		row()
			.key("home-projects")
			.w_full()
			.gap(12.0)
			.px(8.0)
			.mb(12.0)
			.center_y()
			.child(heading)
			.child(badge)
	} else {
		col()
			.key("home-projects")
			.w(PROJECTS_W)
			.pt(60.0)
			.gap(14.0)
			.px(8.0)
			.child(heading)
			.children((!project.is_empty()).then_some(badge))
	}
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
				.placeholder("Search sessions", kit.c.text_faint)
				.caret(kit.c.text_base, kit.selection())
				.on_edit(|s: &mut State| &mut s.navigation.query)
				.on_input_key(|s: &mut State, event, tx| {
					if event.key != Key::Enter || s.navigation.query.text.trim().is_empty() {
						return false;
					}
					let query = s.navigation.query.text.trim().to_lowercase();
					let id = filtered(s, &query).next().map(|session| session.id.clone());
					if let Some(id) = id {
						navigation::resume(s, tx, &id);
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
				tx.focus(SEARCH, tx.by_keys());
			})
	}))
}

fn filtered<'a>(s: &'a State, query: &'a str) -> impl Iterator<Item = &'a DesktopSession> {
	let project_matches =
		query.is_empty() || navigation::project_name(s).to_lowercase().contains(query);
	s.workspace
		.sessions
		.iter()
		.filter(move |session| project_matches || session.label.to_lowercase().contains(query))
}

fn sessions_column(s: &State, kit: &Kit, compact: bool) -> El {
	let query = s.navigation.query.text.trim().to_lowercase();
	let mut matches = filtered(s, &query).peekable();
	let gap = if compact { 10.0 } else { 16.0 };
	let column = col()
		.key("home-sessions")
		.w_full()
		.max_w(720.0)
		.grow(1.0)
		.shrink()
		.min_w(0.0)
		.child(search_field(s, kit));
	let column = column.children((!s.status.is_empty() && s.status != "Starting…").then(|| {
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
	let mut list = col()
		.key("home-session-list")
		.role("list")
		.w_full()
		.mt(if compact { 14.0 } else { 24.0 });
	let new = navigation::button(kit, "home-new")
		.h(28.0)
		.px(8.0)
		.gap(7.0)
		.label_static("New session")
		.child(
			icon(&icons::EDIT, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(text("New session").font(UI).color(kit.c.text_muted))
		.on_press_tx(navigation::new_session);
	let mut head = row().w_full().h(28.0).px(4.0).pl(12.0).center_y();
	if let Some(first) = matches.peek() {
		head = head.child(group_label(&first.group, kit));
	} else {
		head = head.child(group_label("Sessions", kit));
	}
	list = list.child(head.child(spacer()).child(new).mb(gap));
	let mut last_group = None;
	for session in matches {
		if last_group.is_some_and(|group| group != session.group.as_str()) {
			list = list.child(
				row()
					.w_full()
					.h(28.0)
					.pl(12.0)
					.center_y()
					.mt(22.0)
					.mb(gap)
					.child(group_label(&session.group, kit)),
			);
		}
		last_group = Some(session.group.as_str());
		list = list.child(session_row(s, kit, session));
	}
	if last_group.is_none() {
		let empty = if !s.workspace_seen && s.status.starts_with("Startup failed") {
			"Sessions could not be loaded."
		} else if !s.workspace_seen {
			"Loading sessions…"
		} else if query.is_empty() {
			"No saved sessions yet. Start a new session to begin."
		} else {
			"No sessions match your search."
		};
		list = list.child(
			text(empty)
				.font(UI_MED)
				.color(kit.c.text_muted)
				.px(12.0)
				.wrap(),
		);
	}
	column.child(list)
}

fn group_label(label: &str, kit: &Kit) -> El {
	text(label)
		.role("heading")
		.font(HOME)
		.color(kit.c.text_muted)
}

fn session_row(s: &State, kit: &Kit, session: &DesktopSession) -> El {
	let project = navigation::project_name(s);
	let id = session.id.clone();
	navigation::button(kit, format!("home-session:{id}"))
		.h(40.0)
		.w_full()
		.px(12.0)
		.gap(6.0)
		.label(&session.label)
		.help(&session.label)
		.child(avatar(kit, project))
		.child(
			text(session.label.as_str())
				.font(HOME_MED)
				.color(kit.c.text_base)
				.min_w(0.0)
				.shrink()
				.truncate()
				.a11y_hidden(),
		)
		.children((!project.is_empty()).then(|| {
			text(project)
				.font(HOME)
				.color(kit.c.text_muted)
				.max_w(120.0)
				.shrink()
				.truncate()
		}))
		.on_press_tx(move |s: &mut State, tx| navigation::resume(s, tx, &id))
}
