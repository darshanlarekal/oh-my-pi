use rune::{
	El, GrowthSpec, Key, KeyEvent, Mods, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer, text,
	text_input,
};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	State, automations, browser, context, extensions, navigation, search, settings, side_questions,
	style::UI, terminal, timeline, workspace,
};
use crate::{DesktopAnswer, DesktopChoice, DesktopPromptHistory, DesktopSessionSearch};

const QUERY: &str = "command-search";
const ROWS: &str = "command-options";
const LIST: &str = "command-results";
const BUTTON: &str = "command-trigger";

pub(super) struct Palette {
	query:        TextEdit,
	selected:     usize,
	return_focus: &'static str,
	mode:         Mode,
	request_id:   Option<String>,
	prompts:      Vec<DesktopChoice>,
	remote:       DesktopSessionSearch,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
	Commands,
	Sessions,
	Jump,
	Fork,
}

impl Mode {
	fn title(self) -> &'static str {
		match self {
			Self::Commands => "Commands",
			Self::Sessions => "Search sessions",
			Self::Jump => "Jump to message",
			Self::Fork => "Fork session",
		}
	}

	fn placeholder(self) -> &'static str {
		match self {
			Self::Commands => "Search commands, sessions, or paste a session link",
			Self::Sessions => "Search by title, project, or session link",
			Self::Jump | Self::Fork => "Search earlier prompts",
		}
	}

	fn searches_sessions(self) -> bool {
		matches!(self, Self::Commands | Self::Sessions)
	}
}

impl Palette {
	fn new(mode: Mode, return_focus: &'static str) -> Self {
		Self {
			query: TextEdit::new(""),
			selected: 0,
			return_focus,
			mode,
			request_id: None,
			prompts: Vec::new(),
			remote: DesktopSessionSearch::default(),
		}
	}
}

#[derive(Clone, Copy)]
enum Choice {
	Command(&'static Item),
	Session(usize),
	Tab(usize),
	Remote(usize),
	Link,
	Whole,
	Prompt(usize),
}

#[derive(Clone, Copy)]
enum Action {
	New,
	CycleTab(bool),
	ReopenTab,
	NewWorktree,
	OpenProject,
	Sessions,
	Home,
	Find,
	Jump,
	Latest,
	Fork,
	RegenerateTitle,
	SideQuestion,
	Files,
	Terminal,
	Browser,
	Context,
	Extensions,
	Automations,
	Archive(bool),
	Copy,
	CopySessionLink,
	Settings,
	SettingsWindow,
	SettingsPage(settings::Page),
	ZoomIn,
	ZoomOut,
	ZoomReset,
}

struct Item(Action, &'static str, &'static str);

const ITEMS: &[Item] = &[
	Item(Action::New, "New session", "N"),
	Item(Action::NewWorktree, "New session in a worktree", ""),
	Item(Action::CycleTab(false), "Next chat tab", ""),
	Item(Action::CycleTab(true), "Previous chat tab", ""),
	Item(Action::ReopenTab, "Reopen closed chat", "Shift+T"),
	Item(Action::OpenProject, "Open project folder", "O"),
	Item(Action::Sessions, "Search sessions", "K"),
	Item(Action::Home, "Browse local sessions and projects", ""),
	Item(Action::Find, "Find in session", "F"),
	Item(Action::Jump, "Jump to message", "Alt+G"),
	Item(Action::Latest, "Jump to latest", ""),
	Item(Action::Fork, "Fork session…", ""),
	Item(Action::RegenerateTitle, "Regenerate session title", ""),
	Item(Action::SideQuestion, "Ask a side question", ""),
	Item(Action::Files, "Toggle project files and changes", "Shift+E"),
	Item(Action::Terminal, "Toggle terminal", "J"),
	Item(Action::Browser, "Toggle browser", "Shift+B"),
	Item(Action::Context, "Toggle session context", ""),
	Item(Action::Extensions, "Open extensions", ""),
	Item(Action::Automations, "Automations", ""),
	Item(Action::Archive(true), "Archive session", "Shift+S"),
	Item(Action::Archive(false), "Restore archived session", "Shift+S"),
	Item(Action::Copy, "Copy last response", ""),
	Item(Action::CopySessionLink, "Copy session link", ""),
	Item(Action::Settings, "Open Settings", ","),
	Item(Action::SettingsWindow, "Open Settings in New Window", ""),
	Item(Action::SettingsPage(settings::Page::Providers), "Provider settings", ""),
	Item(Action::SettingsPage(settings::Page::Models), "Model settings", ""),
	Item(Action::SettingsPage(settings::Page::Extensions), "Manage extensions", ""),
	Item(Action::SettingsPage(settings::Page::Worktrees), "Manage worktrees", ""),
	Item(Action::SettingsPage(settings::Page::Server), "Local server settings", ""),
	Item(Action::SettingsPage(settings::Page::Pairing), "Pair a device", ""),
	Item(Action::SettingsPage(settings::Page::Browser), "Browser settings", ""),
	Item(Action::ZoomIn, "Zoom in", "+"),
	Item(Action::ZoomOut, "Zoom out", "-"),
	Item(Action::ZoomReset, "Reset zoom", "0"),
];

impl Action {
	fn available(self, s: &State) -> bool {
		let chat = s.settings.is_none() && s.automations.is_none() && !s.navigation.home;
		match self {
			Self::CycleTab(_) => s.tabs.len() > 1,
			Self::ReopenTab => !s.closed_tabs.is_empty(),
			Self::Find => chat && !s.rows.is_empty(),
			Self::Jump => history_available(s),
			Self::Latest => history_available(s) && s.highlighted_prompt.is_some(),
			Self::Fork => fork_available(s),
			Self::RegenerateTitle => chat && can_regenerate_title(s),
			Self::SideQuestion => chat && s.workspace.remote.is_none(),
			Self::Files | Self::Terminal => chat && !s.workspace.project_path.is_empty(),
			Self::Context | Self::Extensions | Self::Browser => chat && s.workspace.remote.is_none(),
			Self::Archive(archive) => navigation::active_session_archived(s) == Some(!archive),
			Self::Copy => chat && last_response(s).is_some(),
			Self::CopySessionLink => chat && active_session_link(s).is_some(),
			Self::Settings => s.settings.is_none(),
			_ => true,
		}
	}

	fn run(self, s: &mut State, tx: &mut Tx, source: &'static str) {
		match self {
			Self::New => navigation::new_session(s, tx),
			Self::CycleTab(backwards) => super::tabs::cycle(s, tx, backwards),
			Self::ReopenTab => super::tabs::reopen(s, ""),
			Self::NewWorktree => {
				let project = s
					.navigation
					.home
					.then(|| s.navigation.home_project.clone())
					.flatten()
					.unwrap_or_default();
				s.begin_new_session(&project, Some(true));
				tx.focus_when_shown("composer", tx.by_keys());
			},
			Self::OpenProject => navigation::open_project(s, tx),
			Self::Sessions => {
				s.dismiss_settings();
				navigation::search(s, tx);
			},
			Self::Home => {
				s.dismiss_settings();
				navigation::show_home(s);
				tx.focus_when_shown(super::home::SEARCH, tx.by_keys());
			},
			Self::Find => search::open(s, tx),
			Self::Jump => {
				open_history(s, tx, Mode::Jump, source);
			},
			Self::Latest => {
				s.highlighted_prompt = None;
				tx.scroll_to_bottom(timeline::scroll_key(s));
			},
			Self::Fork => fork_picker(s, tx, source),
			Self::RegenerateTitle => regenerate_title(s),
			Self::SideQuestion => side_questions::open(s, tx),
			Self::Files => workspace::toggle(s, tx),
			Self::Terminal => terminal::toggle(s, tx),
			Self::Browser => browser::toggle(s, tx),
			Self::Context => context::toggle(s, tx),
			Self::Extensions => extensions::toggle(s, tx),
			Self::Automations => automations::open(s, tx, source),
			Self::Archive(_) => {
				navigation::toggle_archive(s);
			},
			Self::Copy => {
				if let Some(response) = last_response(s) {
					tx.copy(response);
				}
			},
			Self::CopySessionLink => {
				if let Some(link) = active_session_link(s) {
					tx.copy(link.as_str());
				}
			},
			Self::Settings => s.open_settings_from(source, tx),
			Self::SettingsWindow => s.open_settings_window(tx),
			Self::SettingsPage(page) => settings::show(s, page, source, tx),
			Self::ZoomIn => s.step_zoom(10),
			Self::ZoomOut => s.step_zoom(-10),
			Self::ZoomReset => s.set_zoom(100),
		}
	}
}

pub(super) fn can_regenerate_title(s: &State) -> bool {
	s.workspace.remote.is_none()
		&& !s.workspace.active_session_id.is_empty()
		&& s.rows.iter().any(|row| row.kind == "user")
}

pub(super) fn regenerate_title(s: &mut State) {
	if !navigation::transition_blocked(s) && can_regenerate_title(s) {
		s.emit("session-regenerate-title", &s.workspace.session_id, Vec::new());
	}
}

fn last_response(s: &State) -> Option<&str> {
	s.rows
		.iter()
		.rev()
		.find(|r| r.kind == "assistant" && !r.text.trim().is_empty())
		.map(|r| r.text.as_str())
}

pub(super) fn session_link(id: &str, server: Option<&str>) -> Option<String> {
	if id.len() > 128
		|| !id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
		|| !id
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
	{
		return None;
	}
	Some(if let Some(server) = server {
		format!("omp://session/{id}?server={server}")
	} else {
		format!("omp://session/{id}")
	})
}

pub(super) fn active_session_link(s: &State) -> Option<String> {
	let workspace = &s.workspace;
	if workspace.active_session_id.is_empty() && workspace.remote.is_none() {
		return None;
	}
	session_link(
		&workspace.session_id,
		workspace
			.remote
			.as_ref()
			.map(|remote| remote.alias.as_str()),
	)
}

pub(super) fn is_session_link(query: &str) -> bool {
	query
		.get(..6)
		.is_some_and(|prefix| prefix.eq_ignore_ascii_case("omp://"))
}

pub(super) fn open(s: &mut State, tx: &mut Tx, source: &'static str) {
	if navigation::transition_blocked(s) || s.picker.is_some() {
		return;
	}
	s.navigation.overlay = None;
	discard(s);
	s.palette = Some(Palette::new(Mode::Commands, source));
	tx.focus_when_shown(QUERY, tx.by_keys());
}

pub(super) fn open_sessions(s: &mut State, tx: &mut Tx, source: &'static str) {
	if navigation::switch_blocked(s) || s.picker.is_some() {
		return;
	}
	s.navigation.overlay = None;
	discard(s);
	s.palette = Some(Palette::new(Mode::Sessions, source));
	tx.focus_when_shown(QUERY, tx.by_keys());
}

pub(super) fn apply_session_search(s: &mut State, snapshot: DesktopSessionSearch) {
	if let Some(palette) = &mut s.palette
		&& palette.mode.searches_sessions()
		&& snapshot.request_id == palette.remote.request_id
	{
		palette.remote = snapshot;
	}
}

fn query_sessions(s: &mut State) {
	let Some(palette) = &mut s.palette else {
		return;
	};
	if !palette.mode.searches_sessions() {
		return;
	}
	let query = palette.query.text.trim();
	if query.chars().take(2).count() < 2 || is_session_link(query) {
		if !palette.remote.request_id.is_empty() {
			palette.remote = DesktopSessionSearch::default();
			s.emit_simple("session-search-close");
		}
		return;
	}
	let query = query.to_owned();
	s.prompt_request = s.prompt_request.wrapping_add(1);
	let request = s.prompt_request.to_string();
	palette.remote = DesktopSessionSearch { request_id: request.clone(), ..Default::default() };
	s.emit("session-search", query, vec![DesktopAnswer {
		id:    "requestId".into(),
		value: request,
	}]);
}

fn history_available(s: &State) -> bool {
	s.settings.is_none()
		&& s.automations.is_none()
		&& s.workspace.remote.is_none()
		&& !s.navigation.home
		&& s.rows.iter().any(|row| row.kind == "user")
}

fn fork_available(s: &State) -> bool {
	s.settings.is_none()
		&& s.automations.is_none()
		&& !s.navigation.home
		&& !s.busy
		&& !s.workspace.active_session_id.is_empty()
}

pub(super) fn jump(s: &mut State, tx: &mut Tx) -> bool {
	open_history(s, tx, Mode::Jump, "composer")
}

pub(super) fn fork_picker(s: &mut State, tx: &mut Tx, source: &'static str) {
	open_history(s, tx, Mode::Fork, source);
}

fn open_history(s: &mut State, tx: &mut Tx, mode: Mode, source: &'static str) -> bool {
	if navigation::transition_blocked(s)
		|| s.picker.is_some()
		|| !(if mode == Mode::Fork {
			fork_available(s)
		} else {
			history_available(s)
		}) {
		return false;
	}
	s.prompt_request = s.prompt_request.wrapping_add(1);
	let id = s.prompt_request.to_string();
	let mut palette = Palette::new(mode, source);
	palette.request_id = Some(id.clone());
	s.navigation.overlay = None;
	s.palette = Some(palette);
	s.emit("prompt-history", id, Vec::new());
	tx.focus_when_shown(QUERY, tx.by_keys());
	true
}

pub(super) fn apply_prompt_history(s: &mut State, history: DesktopPromptHistory) {
	if let Some(id) = history.request_id {
		if let Some(palette) = &mut s.palette
			&& palette.request_id.as_deref() == Some(id.as_str())
		{
			palette.request_id = None;
			palette.prompts = history.prompts;
		}
	} else if fork_available(s)
		&& !navigation::transition_blocked(s)
		&& s.picker.is_none()
		&& s.palette.is_none()
	{
		let mut palette = Palette::new(Mode::Fork, "composer");
		palette.prompts = history.prompts;
		s.palette = Some(palette);
		s.pending_focus = Some(QUERY);
	}
}

fn close(s: &mut State, tx: &mut Tx) {
	if let Some(palette) = discard(s) {
		tx.focus_when_shown(palette.return_focus, tx.by_keys());
	}
}

pub(super) fn discard(s: &mut State) -> Option<Palette> {
	let palette = s.palette.take();
	if palette
		.as_ref()
		.is_some_and(|p| !p.remote.request_id.is_empty())
	{
		s.emit_simple("session-search-close");
	}
	palette
}

fn choose(s: &mut State, tx: &mut Tx, index: usize) {
	let Some(palette) = &s.palette else { return };
	if navigation::switch_blocked(s)
		|| (palette.mode != Mode::Sessions && navigation::transition_blocked(s))
	{
		return;
	}
	let Some(choice) = matches(s, palette).get(index).copied() else {
		return;
	};
	let source = palette.return_focus;
	let mode = palette.mode;
	let requested_remote = !palette.remote.request_id.is_empty();
	let prompt = match choice {
		Choice::Prompt(index) => Some(palette.prompts[index].id.clone()),
		_ => None,
	};
	let remote = if let Choice::Remote(index) = choice {
		Some(palette.remote.matches[index].key.clone())
	} else {
		None
	};
	let link = if matches!(choice, Choice::Link) {
		Some(palette.query.text.trim().to_owned())
	} else {
		None
	};
	s.palette = None;
	tx.focus_when_shown(source, tx.by_keys());
	match choice {
		Choice::Command(item) => item.0.run(s, tx, source),
		Choice::Session(index) => {
			let file = s.workspace.sessions[index].id.clone();
			navigation::resume(s, tx, &file);
		},
		Choice::Tab(index) => {
			let tab = s.tabs[index].id.clone();
			navigation::select_tab(s, tx, &tab);
		},
		Choice::Remote(_) => {
			if let Some(key) = remote {
				s.open_session_reference("session-open-remote", &key);
			}
		},
		Choice::Link => {
			if let Some(link) = link {
				s.open_session_reference("session-open-link", &link);
			}
		},
		Choice::Prompt(_) if mode == Mode::Jump => {
			browser::hide(s);
			s.context_panel.hide();
			s.side_questions.hide();
			workspace::hide(s);
			s.find.visible = false;
			if let Some(id) = prompt {
				s.emit("prompt-jump", id, Vec::new());
			}
		},
		Choice::Whole | Choice::Prompt(_) if fork_available(s) => {
			let answers = prompt
				.map(|value| DesktopAnswer { id: "entryId".to_owned(), value })
				.into_iter()
				.collect();
			s.emit("session-fork", &s.workspace.active_session_id, answers);
		},
		_ => {},
	}
	if requested_remote {
		s.emit_simple("session-search-close");
	}
}

fn includes_terms(label: &str, query: &str) -> bool {
	if !label.is_ascii() || !query.is_ascii() {
		let label = label.to_lowercase();
		return query
			.split_whitespace()
			.all(|term| label.contains(&term.to_lowercase()));
	}
	query.split_whitespace().all(|term| {
		label
			.as_bytes()
			.windows(term.len())
			.any(|part| part.eq_ignore_ascii_case(term.as_bytes()))
	})
}

fn session_choices(s: &State, palette: &Palette, query: &str, options: &mut Vec<Choice>) {
	for (index, tab) in s.tabs.iter().enumerate() {
		if includes_terms(super::tabs::title(s, tab), query)
			|| tab.session_id.eq_ignore_ascii_case(query)
		{
			options.push(Choice::Tab(index));
		}
	}
	options.extend(
		s.workspace
			.sessions
			.iter()
			.enumerate()
			.filter_map(|(index, session)| {
				let exact = session.session_id.eq_ignore_ascii_case(query);
				((!session.archived || !query.is_empty())
					&& (exact
						|| query.split_whitespace().all(|term| {
							includes_terms(&session.label, term)
								|| includes_terms(&session.project_path, term)
								|| includes_terms(&session.group, term)
						}))
					&& !s.tabs.iter().any(|tab| tab.session_file == session.id))
				.then_some(Choice::Session(index))
			})
			.take(36),
	);
	options.extend((0..palette.remote.matches.len()).map(Choice::Remote));
}

fn matches(s: &State, palette: &Palette) -> Vec<Choice> {
	let query = palette.query.text.trim();
	if palette.mode.searches_sessions() {
		if is_session_link(query) {
			return vec![Choice::Link];
		}
		let mut options = Vec::new();
		if palette.mode == Mode::Commands {
			if !query.is_empty()
				&& let Some(index) = s
					.tabs
					.iter()
					.position(|tab| tab.session_id.eq_ignore_ascii_case(query))
			{
				return vec![Choice::Tab(index)];
			}
			if let Some(index) = navigation::saved_session_by_id(s, query) {
				return vec![Choice::Session(index)];
			}
			options.extend(
				ITEMS
					.iter()
					.filter(|Item(action, label, _)| action.available(s) && includes_terms(label, query))
					.map(Choice::Command),
			);
		}
		if palette.mode == Mode::Sessions || !query.is_empty() {
			session_choices(s, palette, query, &mut options);
		}
		return options;
	}
	let mut options = Vec::new();
	if palette.mode == Mode::Fork && includes_terms("Fork entire session", query) {
		options.push(Choice::Whole);
	}
	options.extend(
		palette
			.prompts
			.iter()
			.enumerate()
			.filter_map(|(index, prompt)| {
				includes_terms(&prompt.label, query).then_some(Choice::Prompt(index))
			}),
	);
	options
}

fn option_key(index: usize) -> String {
	format!("command-{index}")
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	if event.mods != Mods::default() || !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
		return false;
	}
	let Some(palette) = &s.palette else {
		return false;
	};
	let selection = palette.selected;
	let count = matches(s, palette).len();
	let index = selection.min(count.saturating_sub(1));
	let next = match event.key {
		Key::Up => index.saturating_sub(1),
		Key::Down => (index + 1).min(count.saturating_sub(1)),
		Key::Enter if !tx.key_repeat() => {
			choose(s, tx, index);
			return true;
		},
		_ => return true,
	};
	if let Some(palette) = &mut s.palette {
		palette.selected = next;
		tx.scroll_into_view(option_key(next));
	}
	true
}

pub(super) fn button(s: &State, kit: &Kit) -> El {
	navigation::transition_button(
		navigation::button(kit, BUTTON)
			.size(30.0, 30.0)
			.center()
			.label_static("Commands")
			.help("Commands")
			.child(
				icon(&icons::BULLET_LIST, 16.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.on_press_tx(|s: &mut State, tx| open(s, tx, BUTTON)),
		s,
	)
}

fn option(s: &State, kit: &Kit, index: usize, choice: Choice) -> El {
	let Some(palette) = &s.palette else {
		return el();
	};
	let (label, detail) = match choice {
		Choice::Command(&Item(_, label, shortcut)) => {
			let prefix = if cfg!(target_os = "macos") {
				"⌘"
			} else {
				"Ctrl+"
			};
			(label, (!shortcut.is_empty()).then(|| format!("{prefix}{shortcut}")))
		},
		Choice::Session(index) => {
			let session = &s.workspace.sessions[index];
			(session.label.as_str(), Some(format!("{} · Local", session.group)))
		},
		Choice::Tab(index) => {
			let tab = &s.tabs[index];
			(
				super::tabs::title(s, tab),
				Some(if let Some(alias) = &tab.remote_alias {
					format!("{alias} · Open")
				} else {
					"Local · Open".into()
				}),
			)
		},
		Choice::Remote(index) => {
			let result = &palette.remote.matches[index];
			let folder = result
				.detail
				.trim_end_matches('/')
				.rsplit('/')
				.next()
				.unwrap_or_default();
			(
				result.title.as_str(),
				Some(if folder.is_empty() {
					result.server.clone()
				} else {
					format!("{folder} · {}", result.server)
				}),
			)
		},
		Choice::Link => ("Open session link", None),
		Choice::Whole => ("Fork entire session", None),
		Choice::Prompt(index) => (
			palette.prompts[index].label.as_str(),
			Some(format!("#{}", palette.prompts.len() - index)),
		),
	};
	let current = index == palette.selected;
	let option = navigation::button(kit, option_key(index))
		.role("option")
		.w_full()
		.h(34.0)
		.px(9.0)
		.gap(8.0)
		.help(label)
		.child(
			text(label)
				.font(UI)
				.color(kit.c.text_base)
				.min_w(0.0)
				.shrink()
				.truncate(),
		)
		.child(spacer())
		.children(detail.map(|detail| {
			text(detail)
				.font(UI)
				.color(kit.c.text_muted)
				.max_w(152.0)
				.shrink()
				.truncate()
		}))
		.on_press_tx(move |s: &mut State, tx| choose(s, tx, index));
	if current {
		option.fill(kit.c.hover)
	} else {
		option
	}
}

pub(super) fn mount(s: &State, kit: &Kit, layer: &mut Vec<El>) {
	let Some(palette) = &s.palette else { return };
	let options = matches(s, palette);
	let has_results = !options.is_empty();
	let title = palette.mode.title();
	let dark = kit.dark;
	let mut input = text_input(&palette.query, UI)
		.key(QUERY)
		.single_line()
		.role("combobox")
		.label_static(palette.mode.placeholder())
		.expanded(true)
		.controls(LIST)
		.color(kit.c.text_base)
		.placeholder(palette.mode.placeholder(), kit.c.text_faint)
		.caret(kit.c.text_base, kit.selection())
		.grow(1.0)
		.min_w(0.0)
		.autofocus()
		.on_edit(|s: &mut State| &mut s.palette.as_mut().expect("open palette").query)
		.on_input_change(|s: &mut State, tx| {
			if let Some(palette) = &mut s.palette {
				palette.selected = 0;
				tx.scroll_to_instant(LIST, 0.0, 0.0);
			}
			query_sessions(s);
		})
		.on_input_key(on_key);
	let list = if options.is_empty() {
		let empty = if palette.request_id.is_some() {
			"Loading prompts…"
		} else if palette.remote.pending {
			"Searching session servers…"
		} else if palette.mode == Mode::Commands {
			"No matching commands or sessions"
		} else if palette.mode == Mode::Sessions {
			"No matching sessions"
		} else if palette.query.text.trim().is_empty() {
			"No earlier prompts"
		} else {
			"No matching prompts"
		};
		text(empty)
			.font(UI)
			.color(kit.c.text_muted)
			.px(15.0)
			.py(14.0)
	} else {
		input = input.active_descendant(option_key(palette.selected.min(options.len() - 1)));
		col()
			.key(ROWS)
			.w_full()
			.padding(6.0)
			.gap(2.0)
			.growth(GrowthSpec::default())
			.virtual_rows(
				options.len(),
				36.0,
				|_: &State, index| option_key(index).into(),
				move |s: &State, index| {
					option(s, rune_theme_opencode::kit(dark), index, options[index])
				},
			)
	};
	layer.push(
		el()
			.absolute(0.0, 0.0)
			.w_full()
			.h_full()
			.fill(kit.c.scrim)
			.a11y_hidden(),
	);
	layer.push(
		col()
			.absolute(0.0, 0.0)
			.w_full()
			.h_full()
			.items_center()
			.px(16.0)
			.pt(74.0)
			.pb(16.0)
			.child(
				kit.elevate(
					col()
						.key("command-palette")
						.role("dialog")
						.label_static(title)
						.w_full()
						.max_w(520.0)
						.min_h(0.0)
						.shrink()
						.radius(12.0)
						.fill(kit.c.bg_base)
						.children((matches!(palette.mode, Mode::Jump | Mode::Fork)).then(|| {
							let header = col()
								.w_full()
								.px(15.0)
								.pt(12.0)
								.gap(4.0)
								.child(text(title).font(UI).color(kit.c.text_base));
							header.children((palette.mode == Mode::Fork).then(|| {
								text(
									"Copy the whole conversation or stop at a prompt. The original stays \
									 unchanged.",
								)
								.font(UI)
								.color(kit.c.text_muted)
								.wrap()
							}))
						}))
						.child(
							row()
								.w_full()
								.h(44.0)
								.px(12.0)
								.gap(8.0)
								.center_y()
								.child(
									icon(&icons::MAGNIFYING_GLASS, 16.0)
										.color(kit.c.icon_muted)
										.a11y_hidden(),
								)
								.child(input),
						)
						.child(el().w_full().h(1.0).fill(kit.c.border_muted))
						.child(
							kit.scroll_bar(
								col()
									.key(LIST)
									.role("listbox")
									.label_static(title)
									.w_full()
									.max_h(332.0)
									.shrink()
									.min_h(0.0)
									.scroll(ScrollSpec::default())
									.child(list),
							),
						)
						.children(
							((palette.remote.pending && has_results) || !palette.remote.notice.is_empty())
								.then(|| {
									text(
										if palette.remote.notice.is_empty() {
											"Searching session servers…"
										} else {
											palette.remote.notice.as_str()
										}
										.to_owned(),
									)
									.role("status")
									.font(UI)
									.color(kit.c.text_muted)
									.wrap_anywhere()
									.px(12.0)
									.py(7.0)
								}),
						)
						.modal_tx(true, close),
					&kit.elevation.overlay,
				),
			),
	);
}
