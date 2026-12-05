use rune::{
	Color, Current, El, Icon, Key, Mods, ScrollSpec, TextEdit, TextStyle, Tx, col, el, icon, row,
	text, text_input,
};
use rune_kit::{Kit, Switch};
use rune_theme_opencode::icons;

use super::{
	State, browser, navigation,
	style::{UI, UI_MED},
};
use crate::{DesktopExtensions, DesktopProviderLogin, DesktopServer, DesktopWorktrees};

mod extensions;
mod models;
mod pairing;
mod providers;
mod server;
mod worktrees;

pub(super) const FOCUS: &str = "settings-search";
const SCROLL: &str = "settings-scroll";
const TITLE: TextStyle = TextStyle::new(16.0, 600.0).lh(22.0);
const ZOOM_PRESETS: [(u32, &str); 6] =
	[(80, "80%"), (90, "90%"), (100, "100%"), (110, "110%"), (125, "125%"), (150, "150%")];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Page {
	#[default]
	General,
	Appearance,
	Notifications,
	Providers,
	Models,
	Extensions,
	Projects,
	Worktrees,
	Server,
	Pairing,
	Browser,
	Shortcuts,
	About,
}

impl Page {
	const GROUPS: [&'static [Self]; 4] = [
		&[Self::General, Self::Appearance, Self::Notifications, Self::Shortcuts],
		&[Self::Providers, Self::Models, Self::Extensions, Self::Projects, Self::Worktrees],
		&[Self::Server, Self::Pairing, Self::Browser],
		&[Self::About],
	];

	fn details(self) -> (&'static str, &'static str, &'static Icon, &'static str, &'static str) {
		match self {
			Self::General => (
				"settings-general",
				"Preferences",
				&icons::SLIDERS,
				"Customize the interface and default agent behavior.",
				"general preferences interface tab layout top side steering queued messages one at a \
				 time all follow up queue steer keep panel worktree title generator fork tiny \
				 question answers submit enter ctrl shortcut",
			),
			Self::Appearance => (
				"settings-appearance",
				"Appearance",
				&icons::APPEARANCE,
				"Choose how OMP looks on this device.",
				"appearance preferences color scheme theme system light dark zoom scale pinch wrap \
				 code",
			),
			Self::Notifications => (
				"settings-notifications",
				"Notifications",
				&icons::NOTIFICATIONS,
				"Choose when OMP posts a system notification.",
				"notifications alerts system background focused window agent finished",
			),
			Self::Providers => (
				"settings-providers",
				"Providers",
				&icons::PROVIDERS,
				"Manage provider sign-ins, saved accounts, and API keys for this workspace.",
				"providers api key credentials signing sign in connect connected accounts enabled \
				 disabled models add search",
			),
			Self::Models => (
				"settings-models",
				"Models",
				&icons::MODELS,
				"Choose the default model and which models appear in the composer.",
				"models default provider visibility hidden shown composer refresh",
			),
			Self::Extensions => (
				"settings-extensions",
				"Extensions",
				&icons::EXTENSIONS,
				"See the MCP servers, plugins, and skills available in this workspace.",
				"extensions mcp plugins skills tools servers config",
			),
			Self::Projects => (
				"settings-projects",
				"Projects",
				&icons::FOLDER,
				"Open and switch between the folders you use.",
				"projects folders workspace open recent directory",
			),
			Self::Worktrees => (
				"settings-worktrees",
				"Worktrees",
				&icons::BRANCH,
				"Open, create, and clean up project checkouts.",
				"worktree worktrees git branch checkout working tree",
			),
			Self::Server => (
				"settings-server",
				"Server",
				&icons::SERVER,
				"Check the local OMP server and the services it manages.",
				"server daemon background service endpoint socket process",
			),
			Self::Pairing => (
				"settings-pairing",
				"Pairing",
				&icons::LINK,
				"Share this live session with another device.",
				"pairing pair device link mobile phone remote session qr share collaboration",
			),
			Self::Browser => (
				"settings-browser",
				"Browser",
				&icons::GLOBE,
				"Manage the browser beside your session.",
				"browser site web link chromium tools profile history tabs",
			),
			Self::Shortcuts => (
				"settings-shortcuts",
				"Shortcuts",
				&icons::KEYBOARD,
				"Keyboard shortcuts for the desktop app and composer.",
				"shortcuts keyboard keys hotkeys open project search sessions send prompt escape \
				 palette find terminal zoom focus close window jump message",
			),
			Self::About => (
				"settings-about",
				"About",
				&icons::INFO,
				"Version and build information.",
				"about version build release license",
			),
		}
	}

	fn matches(self, query: &str) -> bool {
		let terms = self.details().4;
		query.split_whitespace().all(|word| terms.contains(word))
	}
}

#[derive(Default)]
pub(super) struct Screen {
	page:                Page,
	query:               TextEdit,
	providers:           providers::Panel,
	models:              models::Panel,
	settings_extensions: extensions::Panel,
	worktrees:           worktrees::Panel,
	server:              server::Panel,
	providers_status:    String,
	models_status:       String,
}

pub(super) fn view(s: &State, screen: &Screen, kit: &Kit, panel_width: f32, height: f32) -> El {
	const FRAME_W: f32 = 1235.0;
	const RAIL_GAP: f32 = 36.0;
	let narrow = panel_width < 800.0;
	let inset = if panel_width < 480.0 { 16.0 } else { 24.0 };
	let rail_width = if panel_width >= 1040.0 { 280.0 } else { 224.0 };
	let query = screen.query.text.trim().to_lowercase();
	let nav = navigation(screen, kit, &query, narrow, panel_width, height, s.settings_detached);
	let page_width = if narrow {
		panel_width - inset * 2.0
	} else {
		(panel_width - inset * 2.0).min(FRAME_W) - rail_width - RAIL_GAP
	};
	let content = page(s, screen, kit, page_width < 510.0);
	let scroll = col()
		.key(SCROLL)
		.w_full()
		.grow(1.0)
		.shrink()
		.min_h(0.0)
		.scroll(ScrollSpec::default());
	let base = col()
		.key("settings-page")
		.w_full()
		.grow(1.0)
		.shrink()
		.min_h(0.0);
	if narrow {
		base
			.child(
				col()
					.w_full()
					.items_center()
					.px(inset)
					.pt(12.0)
					.pb(8.0)
					.child(nav.max_w(792.0)),
			)
			.child(divider(kit))
			.child(
				scroll.child(
					col()
						.w_full()
						.items_center()
						.px(inset)
						.pt(24.0)
						.pb(48.0)
						.child(content),
				),
			)
	} else {
		let frame_width = (rail_width + RAIL_GAP + page_width).min(FRAME_W);
		base.child(
			row()
				.w_full()
				.grow(1.0)
				.min_w(0.0)
				.min_h(0.0)
				.justify_center()
				.px(inset)
				.child(
					row()
						.w(frame_width)
						.max_w(FRAME_W)
						.shrink()
						.min_w(0.0)
						.min_h(0.0)
						.gap(RAIL_GAP)
						.child(
							col()
								.key("settings-nav-scroll")
								.w(rail_width)
								.min_h(0.0)
								.scroll(ScrollSpec::default())
								.child(nav.pr(12.0).pt(32.0).pb(32.0)),
						)
						.child(scroll.min_w(0.0).child(content.pt(32.0).pb(64.0))),
				),
		)
	}
}

fn navigation(
	screen: &Screen,
	kit: &Kit,
	query: &str,
	narrow: bool,
	width: f32,
	height: f32,
	detached: bool,
) -> El {
	let back = navigation::button(kit, "settings-back")
		.self_start()
		.h(if narrow { 44.0 } else { 28.0 })
		.px(6.0)
		.gap(8.0)
		.label_static("Back to app")
		.help("Back to app (Esc)")
		.on_press_tx(State::settings_back)
		.child(
			icon(&icons::ARROW_LEFT, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(text("Back to app").font(UI).color(kit.c.text_muted));
	let detach = (!detached).then(|| {
		navigation::button(kit, "settings-open-window")
			.self_start()
			.h(if narrow { 44.0 } else { 28.0 })
			.px(6.0)
			.gap(8.0)
			.label_static("Open in separate window")
			.help("Open settings in a separate window")
			.on_press_tx(State::open_settings_window)
			.child(
				icon(&icons::OUTLINE_ARROW_UP_RIGHT, 16.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.child(
				text("Open in separate window")
					.font(UI)
					.color(kit.c.text_muted),
			)
	});
	let heading = if narrow {
		row()
			.w_full()
			.center_y()
			.gap(12.0)
			.child(back)
			.child(text("Settings").font(UI_MED).color(kit.c.text_base))
	} else {
		back.mb(24.0)
	};
	let input = search_field(
		kit,
		FOCUS,
		"Search settings",
		&screen.query,
		|s| {
			&mut s
				.settings
				.as_mut()
				.expect("settings search is mounted")
				.query
		},
		narrow,
	)
	.on_input_key(|s: &mut State, event, tx| {
		if event.key != Key::Enter || event.mods != Mods::default() {
			return false;
		}
		let Some(screen) = &s.settings else {
			return false;
		};
		let query = screen.query.text.trim().to_lowercase();
		if !query.is_empty()
			&& let Some(page) = Page::GROUPS
				.into_iter()
				.flatten()
				.copied()
				.filter(|page| page.matches(&query))
				.min_by_key(|page| !page.details().1.eq_ignore_ascii_case(&query))
		{
			open_page(s, page, tx);
			tx.focus_when_shown(page.details().0, true);
		}
		true
	});
	let mut nav = col()
		.key("settings-nav")
		.role("navigation")
		.label_static("Settings pages")
		.w_full()
		.gap(if narrow { 8.0 } else { 16.0 })
		.child(heading)
		.children(detach)
		.child(
			search_box(kit, input, narrow)
				.fill(Color::TRANSPARENT)
				.border(0.0, Color::TRANSPARENT),
		);
	if narrow {
		let mut tabs = row().w_full().gap(4.0).flex_wrap();
		let mut any = false;
		for page in Page::GROUPS
			.into_iter()
			.flatten()
			.copied()
			.filter(|page| page.matches(query))
		{
			tabs = tabs.child(page_item(screen, kit, page, true, width));
			any = true;
		}
		if any {
			nav = nav.child(
				col()
					.key("settings-nav-scroll")
					.max_h((height * 0.28).clamp(92.0, 192.0))
					.scroll(ScrollSpec::default())
					.child(tabs),
			);
		} else {
			nav = nav.child(note(kit, "No matching settings.").role("status").px(6.0));
		}
	} else {
		for pages in Page::GROUPS {
			let mut group = col().w_full().gap(4.0);
			let mut some = false;
			for &page in pages.iter().filter(|page| page.matches(query)) {
				group = group.child(page_item(screen, kit, page, false, width));
				some = true;
			}
			if some {
				nav = nav.child(group);
			}
		}
	}
	nav
}

fn page_item(screen: &Screen, kit: &Kit, page: Page, narrow: bool, width: f32) -> El {
	let (key, label, glyph, ..) = page.details();
	let selected = screen.page == page;
	let mut item = navigation::button(kit, key)
		.h(if narrow { 44.0 } else { 28.0 })
		.px(if narrow { 10.0 } else { 6.0 })
		.gap(8.0)
		.label_static(label)
		.on_press_tx(move |s: &mut State, tx| open_page(s, page, tx));
	item = if narrow {
		item.shrink().min_w(0.0)
	} else {
		item.w_full()
	};
	if selected {
		item = item.fill(kit.c.layer_03).current(Current::Page);
	}
	if !narrow || width >= 480.0 {
		item = item.child(icon(glyph, 16.0).color(kit.c.icon_muted).a11y_hidden());
	}
	item.child(
		text(label)
			.font(UI)
			.color(if selected {
				kit.c.text_base
			} else {
				kit.c.text_muted
			})
			.truncate(),
	)
}

fn open_page(s: &mut State, page: Page, tx: &mut Tx) {
	let Some(previous) = s.settings.as_ref().map(|screen| screen.page) else {
		return;
	};
	if previous == Page::Providers && page != previous {
		cancel_provider_login(s);
	}
	if previous == Page::Extensions && page != previous {
		close_extensions(s);
	}
	if let Some(screen) = &mut s.settings {
		screen.page = page;
		if page != previous {
			screen.providers.reset_flows();
			s.settings_status.clear();
		}
		if !screen.query.text.is_empty() {
			screen.query.replace_text("");
		}
	}
	tx.scroll_to_instant(SCROLL, 0.0, 0.0);
	if page != previous {
		refresh_page(s, tx);
	}
}

pub(super) fn show(s: &mut State, page: Page, source: &'static str, tx: &mut Tx) {
	if s.settings.is_none() {
		s.open_settings_from(source, tx);
	}
	open_page(s, page, tx);
	let key = match page {
		Page::Providers => providers::SEARCH_KEY,
		Page::Models => models::SEARCH_KEY,
		Page::Extensions => extensions::SEARCH_KEY,
		_ => page.details().0,
	};
	tx.focus_when_shown(key, true);
}

pub(super) fn refresh_page(s: &mut State, tx: &mut Tx) {
	match s.settings.as_ref().map(|screen| screen.page) {
		Some(Page::Providers) => s.emit_simple("refresh-providers"),
		Some(Page::Browser) => s.emit_simple("browser-refresh"),
		Some(Page::Pairing) => s.emit_simple("pairing-refresh"),
		Some(Page::Worktrees) => worktrees::refresh(s),
		Some(Page::Server) => server::refresh(s),
		Some(Page::Extensions) => extensions::open(s, tx),
		_ => {},
	}
}

pub(super) fn pairing_indicator(s: &State, kit: &Kit) -> Option<El> {
	let label = match s.pairing.state.as_str() {
		"starting" => "Pairing is starting",
		"waiting" => "Pairing invitation is ready",
		"paired" => "Session is shared with a paired device",
		_ => return None,
	};
	let source = if s.navigation.home {
		"home-settings"
	} else {
		"composer"
	};
	let color = if s.pairing.state == "paired" {
		kit.c.success.fg
	} else {
		kit.c.warning.fg
	};
	Some(navigation::transition_button(
		navigation::button(kit, "pairing-indicator")
			.size(28.0, 28.0)
			.center()
			.label_static(label)
			.help(label)
			.child(icon(&icons::LINK, 16.0).color(color).a11y_hidden())
			.on_press_tx(move |s: &mut State, tx| show(s, Page::Pairing, source, tx)),
		s,
	))
}

pub(super) fn is_extensions_request(request_id: &str) -> bool {
	request_id.starts_with(extensions::REQUEST_PREFIX)
}

pub(super) fn close_extensions(s: &mut State) {
	extensions::close(s);
}

pub(super) fn apply_extensions(s: &mut State, snapshot: DesktopExtensions) {
	extensions::apply(s, snapshot);
}

pub(super) fn apply_worktrees(s: &mut State, snapshot: DesktopWorktrees) {
	worktrees::apply(s, snapshot);
}

pub(super) fn apply_server(s: &mut State, snapshot: DesktopServer) {
	server::apply(s, snapshot);
}

pub(super) fn scope_changed(s: &mut State) {
	s.worktrees = DesktopWorktrees::default();
	s.server = DesktopServer::default();
	close_extensions(s);
	if let Some(screen) = &mut s.settings {
		screen.worktrees = worktrees::Panel::default();
		screen.server = server::Panel::default();
		s.settings_refresh = true;
	}
}

pub(super) fn apply_provider_login(s: &mut State, next: Option<DesktopProviderLogin>) {
	providers::apply_login(s, next);
}

pub(super) fn apply_status(s: &mut State, message: String, section: Option<&str>) {
	match (section, s.settings.as_mut()) {
		(Some("providers"), Some(screen)) => screen.providers_status = message,
		(Some("models"), Some(screen)) => screen.models_status = message,
		(None, _) => {
			if !message.is_empty() {
				s.zoom_override = None;
			}
			s.settings_status = message;
		},
		_ => {},
	}
}

pub(super) fn cancel_provider_login(s: &mut State) {
	providers::cancel_login(s);
}

fn search_field(
	kit: &Kit,
	key: &'static str,
	label: &'static str,
	value: &TextEdit,
	edit: fn(&mut State) -> &mut TextEdit,
	narrow: bool,
) -> El {
	let height = if narrow { 40.0 } else { 28.0 };
	// A text field lays its line at the top of the box; pad it to the box
	// centre.
	text_input(value, UI)
		.key(key)
		.role("searchbox")
		.label_static(label)
		.single_line()
		.spellcheck(false)
		.grow(1.0)
		.min_w(0.0)
		.h(height)
		.py((height - UI.line_px()) * 0.5)
		.color(kit.c.text_base)
		.placeholder(label, kit.c.text_muted)
		.caret(kit.c.text_base, kit.selection())
		.on_edit(edit)
}

fn search_box(kit: &Kit, field: El, narrow: bool) -> El {
	row()
		.w_full()
		.h(if narrow { 44.0 } else { 32.0 })
		.px(8.0)
		.gap(8.0)
		.center_y()
		.radius(kit.radius.md)
		.fill(kit.c.layer_01)
		.border(1.0, kit.c.border_muted)
		.focus_visible_within_ring(1.0, -1.0, kit.c.border_focus)
		.child(
			icon(&icons::MAGNIFYING_GLASS, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(field)
}

fn page(s: &State, screen: &Screen, kit: &Kit, stack: bool) -> El {
	let (_, title, _, description, _) = screen.page.details();
	let mut page = col()
		.key("settings-content")
		.w_full()
		.min_w(0.0)
		.max_w(792.0)
		.gap(24.0)
		.child(
			col()
				.w_full()
				.gap(4.0)
				.child(
					text(title)
						.role("heading")
						.font(TITLE)
						.color(kit.c.text_base),
				)
				.child(note(kit, description)),
		);
	let status = match screen.page {
		Page::Providers => &screen.providers_status,
		Page::Models => &screen.models_status,
		_ => &s.settings_status,
	};
	if !status.is_empty() {
		page = page.child(note(kit, status).role("status"));
	} else if s.status.starts_with("Startup failed") {
		page = page.child(note(kit, &s.status).role("status"));
	} else if !s.workspace_seen && screen.page != Page::Shortcuts && screen.page != Page::About {
		page = page.child(note(kit, "Loading settings…").role("status"));
	}
	let prefs = &s.workspace.preferences;
	let body = match screen.page {
		Page::General if s.workspace_seen => col()
			.w_full()
			.gap(16.0)
			.child(section_heading(kit, "General"))
			.child(setting_list(kit, [
				interface_layout(kit, stack, &prefs.tab_layout),
				setting(
					kit,
					stack,
					"Follow-up messages",
					"While the agent is working, queue a new message for the next turn or steer the \
					 current one.",
					"followUpBehavior",
					&prefs.follow_up_behavior,
					&[("queue", "Queue"), ("steer", "Steer")],
				),
				setting(
					kit,
					stack,
					"Steering messages",
					"Deliver queued steering messages one at a time or together.",
					"steeringMode",
					&prefs.steering_mode,
					&[("one-at-a-time", "One at a time"), ("all", "All at once")],
				),
				setting(
					kit,
					stack,
					"Submit question answers with",
					"Enter confirms each question field and submits the last; Ctrl+Enter submits from \
					 anywhere. Choose Ctrl+Enter to require the shortcut.",
					"questionSubmit",
					&prefs.question_submit,
					&[("enter", "Enter"), ("mod-enter", "Ctrl+Enter")],
				),
				switch_setting(
					kit,
					stack,
					"Keep panel open",
					"Keep the project files and changes panel open as you move between sessions.",
					"keepPanelOpen",
					prefs.keep_panel_open,
				),
				switch_setting(
					kit,
					stack,
					"New sessions use a worktree",
					"Start a new session in its own Git worktree when the project is a committed \
					 checkout. The original folder is left untouched.",
					"defaultWorktree",
					prefs.default_worktree,
				),
				setting(
					kit,
					stack,
					"Title generator",
					"Generate session titles with a fork of the session or the tiny model.",
					"titleGenerator",
					&prefs.title_generator,
					&[("fork", "Fork"), ("tiny", "Tiny")],
				),
			])),
		Page::Appearance if s.workspace_seen => setting_list(kit, [
			setting(
				kit,
				stack,
				"Color scheme",
				"Follow the system appearance or choose light or dark.",
				"colorScheme",
				&prefs.color_scheme,
				&[("system", "System"), ("light", "Light"), ("dark", "Dark")],
			),
			zoom_setting(kit, stack, prefs.zoom_percent),
			switch_setting(
				kit,
				stack,
				"Pinch to zoom",
				"Resize the window with a trackpad pinch.",
				"pinchToZoom",
				prefs.pinch_to_zoom,
			),
			switch_setting(
				kit,
				stack,
				"Wrap code blocks",
				"Wrap long code lines in chat instead of scrolling sideways.",
				"wrapCode",
				prefs.wrap_code,
			),
		]),
		Page::Notifications if s.workspace_seen => setting_list(kit, [switch_setting(
			kit,
			stack,
			"System notifications",
			"Post a notification when the agent finishes while OMP is in the background. OMP never \
			 posts while the window is focused.",
			"notifications",
			prefs.notifications,
		)]),
		Page::Models | Page::Pairing | Page::Worktrees | Page::Extensions
			if s.workspace.remote.is_some() =>
		{
			note(kit, "Switch to a local chat to manage these settings.")
		},
		Page::Providers if s.workspace_seen => providers::page(s, screen, kit, stack),
		Page::Models if s.workspace_seen => models::page(s, screen, kit, stack),
		Page::Extensions if s.workspace_seen => extensions::page(s, screen, kit, stack),
		Page::Projects if s.workspace_seen => projects(s, kit, stack),
		Page::Worktrees if s.workspace_seen => worktrees::page(s, screen, kit, stack),
		Page::Server if s.workspace_seen => server::page(s, screen, kit, stack),
		Page::Pairing if s.workspace_seen => pairing::page(s, kit, stack),
		Page::Browser if s.workspace_seen => browser::settings(s, kit, stack),
		Page::Shortcuts => shortcuts(kit),
		Page::About => about(s, kit),
		_ => return page,
	};
	page.child(body)
}

fn section_heading(kit: &Kit, label: &str) -> El {
	text(label.to_owned())
		.role("heading")
		.font(UI_MED)
		.color(kit.c.text_base)
}

fn note(kit: &Kit, value: &str) -> El {
	text(value.to_owned())
		.font(UI.lh(20.0))
		.color(kit.c.text_muted)
		.wrap()
		.min_w(0.0)
}

fn divider(kit: &Kit) -> El {
	el().w_full().h(1.0).fill(kit.c.border_muted).a11y_hidden()
}

fn card(kit: &Kit) -> El {
	col()
		.w_full()
		.radius(kit.radius.lg)
		.fill(kit.c.layer_01)
		.border(1.0, kit.c.border_muted)
}

fn setting_list(kit: &Kit, rows: impl IntoIterator<Item = El>) -> El {
	let mut list = card(kit).px(16.0);
	for (i, entry) in rows.into_iter().enumerate() {
		if i > 0 {
			list = list.child(divider(kit));
		}
		list = list.child(entry);
	}
	list
}

fn setting(
	kit: &Kit,
	stack: bool,
	label: &'static str,
	description: &'static str,
	key: &'static str,
	current: &str,
	options: &'static [(&'static str, &'static str)],
) -> El {
	let description = setting_description(kit, label, description);
	let mut control = row()
		.key(key)
		.role("radiogroup")
		.label_static(label)
		.focus_group()
		.padding(2.0)
		.gap(2.0)
		.radius(kit.radius.md)
		.fill(kit.c.bg_base)
		.border(1.0, kit.c.border_muted);
	for &(value, title) in options {
		let selected = current == value;
		let mut option = navigation::button(kit, value)
			.role("radio")
			.checked(selected)
			.h(if stack { 44.0 } else { 26.0 })
			.px(8.0)
			.justify_center()
			.label_static(title)
			.child(text(title).font(UI_MED).color(if selected {
				kit.c.text_base
			} else {
				kit.c.text_muted
			}));
		if selected {
			option = option.fill(kit.c.layer_03);
		} else {
			option = option.on_press(move |s: &mut State| s.change_setting(key, value));
		}
		control = control.child(option);
	}
	setting_control(stack, description, key, control)
}

fn switch_setting(
	kit: &Kit,
	stack: bool,
	label: &'static str,
	description: &'static str,
	key: &'static str,
	value: bool,
) -> El {
	let next = if value { "false" } else { "true" };
	let control = Switch::new(value)
		.label(label)
		.hide_label()
		.on_toggle(move |s: &mut State| s.change_setting(key, next))
		.build(kit)
		.help(format!("{label}: {}", if value { "on" } else { "off" }));
	setting_control(stack, setting_description(kit, label, description), key, control)
}

fn setting_control(stack: bool, description: El, key: &'static str, control: El) -> El {
	let setting = if stack {
		col().items_start()
	} else {
		row().center_y()
	};
	setting
		.key(format!("setting-{key}"))
		.w_full()
		.gap(if stack { 8.0 } else { 16.0 })
		.py(14.0)
		.child(description)
		.child(control)
}

fn setting_description(kit: &Kit, label: &'static str, description: &'static str) -> El {
	col()
		.grow(1.0)
		.shrink()
		.min_w(0.0)
		.gap(4.0)
		.child(text(label).font(UI_MED).color(kit.c.text_base))
		.child(note(kit, description))
}

fn zoom_setting(kit: &Kit, stack: bool, current: u32) -> El {
	let mut values: Vec<u32> = ZOOM_PRESETS.iter().map(|(value, _)| *value).collect();
	if !values.contains(&current) {
		values.push(current);
		values.sort_unstable();
	}
	let description = setting_description(
		kit,
		"Zoom",
		"Scale the entire window. The zoom shortcuts step through the same 80–150% range.",
	);
	let mut control = row()
		.key("settings-zoom-options")
		.role("radiogroup")
		.label_static("Zoom")
		.focus_group()
		.padding(2.0)
		.gap(2.0)
		.radius(kit.radius.md)
		.fill(kit.c.bg_base)
		.border(1.0, kit.c.border_muted);
	if stack {
		control = control.w_full().flex_wrap();
	} else {
		control = control.flex_wrap().max_w(384.0);
	}
	for value in values {
		let selected = value == current;
		let title = format!("{value}%");
		let mut option = navigation::button(kit, format!("settings-zoom-{value}"))
			.role("radio")
			.checked(selected)
			.h(if stack { 44.0 } else { 26.0 })
			.px(8.0)
			.justify_center()
			.label(title.clone())
			.child(text(title).font(UI_MED).color(if selected {
				kit.c.text_base
			} else {
				kit.c.text_muted
			}));
		if selected {
			option = option.fill(kit.c.layer_03);
		}
		option = option.on_press(move |s: &mut State| s.set_zoom(value));
		control = control.child(option);
	}
	setting_control(stack, description, "zoomPercent", control)
}

fn interface_layout(kit: &Kit, stack: bool, current: &str) -> El {
	let description = setting_description(
		kit,
		"Interface layout",
		"Choose how you switch between sessions and see what’s running.",
	);
	let mut choices = row()
		.key("settings-layout-options")
		.role("radiogroup")
		.focus_group()
		.label_static("Interface layout")
		.gap(12.0)
		.shrink()
		.min_w(0.0);
	if stack {
		choices = choices.w_full().max_w(384.0).flex_wrap();
	}
	for (value, label, side) in
		[("top", "Top tabs", false), ("side", "Side tabs", true), ("inbox", "Inbox", true)]
	{
		let selected = current == value;
		let c = &kit.c;
		let mut option = navigation::button(kit, format!("settings-layout-{value}"))
			.role("radio")
			.checked(selected)
			.label_static(label)
			.w(120.0)
			.shrink()
			.min_w(0.0)
			.h(78.0)
			.radius(8.0)
			.fill(c.bg_base)
			.border(
				if selected { 2.0 } else { 1.0 },
				if selected {
					c.border_strong
				} else {
					c.border_muted
				},
			)
			.focus_ring(2.0, 2.0, c.border_focus)
			.child(
				col()
					.w_full()
					.px(9.0)
					.gap(5.0)
					.items_center()
					.child(layout_sketch(kit, side, selected))
					.child(
						text(label)
							.font(UI_MED)
							.color(if selected { c.text_base } else { c.text_muted })
							.truncate(),
					),
			);
		if selected {
			option = option.child(
				el()
					.pin(None, Some(-6.0), Some(-6.0), None)
					.size(16.0, 16.0)
					.radius(8.0)
					.fill(c.bg_accent)
					.center()
					.a11y_hidden()
					.child(icon(&icons::CHECK_SMALL, 14.0).color(c.text_contrast)),
			);
		} else {
			option = option.on_press(move |s: &mut State| s.change_setting("tabLayout", value));
		}
		choices = choices.child(option);
	}
	let layout = if stack {
		col().items_start().gap(12.0)
	} else {
		row().items_start().gap(24.0)
	};
	layout
		.key("setting-tabLayout")
		.w_full()
		.py(20.0)
		.child(description)
		.child(choices)
}

fn layout_sketch(kit: &Kit, side: bool, selected: bool) -> El {
	let c = &kit.c;
	let active = if selected {
		kit.alpha(c.bg_accent, 0.55)
	} else {
		c.text_faint
	};
	let frame = el()
		.w_full()
		.h(40.0)
		.radius(5.0)
		.fill(c.layer_01)
		.a11y_hidden()
		.border(1.0, c.border_muted);
	let nav = if side {
		let line = |width, ink| el().w_frac(width).h(4.0).radius(1.5).fill(ink);
		col()
			.w_frac(0.45)
			.h_full()
			.px(4.0)
			.pt(5.0)
			.gap(4.0)
			.fill(c.layer_02)
			.border_sides([0.0, 1.0, 0.0, 0.0], c.border_muted)
			.child(line(0.7, c.layer_03))
			.child(line(1.0, active))
			.child(line(0.75, c.layer_03))
	} else {
		let tab = |ink| el().w_frac(0.25).h(7.0).radius(2.0).fill(ink);
		row()
			.w_full()
			.h(15.0)
			.center_y()
			.px(4.0)
			.gap(3.0)
			.fill(c.layer_02)
			.border_sides([0.0, 0.0, 1.0, 0.0], c.border_muted)
			.child(tab(active))
			.child(tab(c.layer_03))
			.child(tab(c.layer_03))
	};
	frame.child(nav)
}

fn status_tag(label: &str, color: Color) -> El {
	row()
		.gap(4.0)
		.center_y()
		.child(el().size(6.0, 6.0).radius(3.0).fill(color).a11y_hidden())
		.child(text(label.to_owned()).font(UI).color(color))
}

fn action_button(kit: &Kit, key: String, label: String, color: Color) -> El {
	navigation::button(kit, key)
		.h(28.0)
		.px(8.0)
		.label(label.clone())
		.help(label.clone())
		.child(text(label).font(UI_MED).color(color))
}

fn projects(s: &State, kit: &Kit, stack: bool) -> El {
	let page = col()
		.w_full()
		.gap(16.0)
		.child(
			row()
				.w_full()
				.center_y()
				.gap(12.0)
				.child(section_heading(kit, "Projects").grow(1.0))
				.child(
					action_button(
						kit,
						"settings-open-project".to_owned(),
						"Open folder…".to_owned(),
						kit.c.text_base,
					)
					.on_press_tx(navigation::open_project),
				),
		)
		.child(note(
			kit,
			"Folders you open and the projects used by saved sessions appear here. The list stays on \
			 this machine.",
		));
	if s.workspace.projects.is_empty() {
		return page.child(card(kit).padding(24.0).items_center().gap(8.0).child(
			note(kit, "No projects yet. Open a folder to start a session there.").role("status"),
		));
	}
	let mut list = card(kit).px(16.0);
	for (index, project) in s.workspace.projects.iter().enumerate() {
		if index > 0 {
			list = list.child(divider(kit));
		}
		let current = project.path == s.workspace.project_path;
		let label = if project.label.trim().is_empty() {
			project.path.clone()
		} else {
			project.label.clone()
		};
		let mut actions = row().gap(8.0).center_y().flex_wrap();
		if current {
			actions = actions.child(status_tag("Current", kit.c.success.fg));
		} else {
			let path = project.path.clone();
			actions = actions.child(
				action_button(
					kit,
					format!("settings-project-open-{}", project.path),
					"Open".to_owned(),
					kit.c.text_base,
				)
				.on_press(move |s: &mut State| s.emit("project-open", path.clone(), Vec::new())),
			);
		}
		let details = col()
			.grow(1.0)
			.shrink()
			.min_w(0.0)
			.gap(4.0)
			.child(text(label).font(UI_MED).color(kit.c.text_base).truncate())
			.child(
				text(project.path.clone())
					.font(UI)
					.color(kit.c.text_muted)
					.wrap_anywhere(),
			);
		let head = if stack {
			col().items_start().gap(10.0).child(details).child(actions)
		} else {
			row().center_y().gap(16.0).child(details).child(actions)
		};
		list = list.child(
			row()
				.key(format!("settings-project-{}", project.path))
				.w_full()
				.center_y()
				.gap(12.0)
				.py(14.0)
				.child(
					icon(&icons::FOLDER, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(head.grow(1.0).shrink().min_w(0.0)),
		);
	}
	page.child(list)
}

fn shortcut_row(kit: &Kit, action: &str, chord: String) -> El {
	row()
		.w_full()
		.center_y()
		.min_h(46.0)
		.py(8.0)
		.gap(12.0)
		.child(
			text(action.to_owned())
				.font(UI_MED)
				.color(kit.c.text_base)
				.grow(1.0)
				.shrink()
				.min_w(0.0)
				.wrap(),
		)
		.child(
			el()
				.radius(kit.radius.sm)
				.fill(kit.c.bg_base)
				.border(1.0, kit.c.border_muted)
				.px(6.0)
				.py(3.0)
				.child(text(chord).font(UI).color(kit.c.text_base)),
		)
}

fn shortcuts(kit: &Kit) -> El {
	let mac = cfg!(target_os = "macos");
	let command = if mac { "⌘" } else { "Ctrl+" };
	let shift = if mac { "⇧" } else { "Shift+" };
	let alt = if mac { "⌥" } else { "Alt+" };
	let sections: [(&str, Vec<(&str, String)>); 3] = [
		("General", vec![
			("Open command palette", format!("{command}{shift}P")),
			("Open Settings", format!("{command},")),
			("Open project folder", format!("{command}O")),
			("Focus composer", format!("{command}L")),
			("Close window", format!("{command}W")),
		]),
		("Sessions", vec![
			("Search sessions", format!("{command}K")),
			("New session", format!("{command}N")),
			("Next chat tab", "Ctrl+Tab".to_owned()),
			("Previous chat tab", "Ctrl+Shift+Tab".to_owned()),
			("Reopen closed chat", format!("{command}{shift}T")),
			("Find in session", format!("{command}F")),
			("Jump to message", format!("{command}{alt}G")),
			("Archive or restore session", format!("{command}{shift}S")),
			("Send prompt", "Enter".to_owned()),
			("New line in prompt", "Shift+Enter".to_owned()),
			("Back or dismiss", "Esc".to_owned()),
		]),
		("Workspace and view", vec![
			("Toggle project files and changes", format!("{command}{shift}E")),
			("Toggle browser", format!("{command}{shift}B")),
			("Toggle terminal", format!("{command}J")),
			(
				"Zoom in",
				if mac {
					format!("{command}+")
				} else {
					"Ctrl+=".to_owned()
				},
			),
			("Zoom out", format!("{command}−")),
			("Reset zoom", format!("{command}0")),
		]),
	];
	let mut page = col().w_full().gap(24.0);
	for (title, rows) in sections {
		page = page.child(
			col()
				.w_full()
				.gap(16.0)
				.child(section_heading(kit, title))
				.child(setting_list(
					kit,
					rows
						.into_iter()
						.map(|(action, chord)| shortcut_row(kit, action, chord)),
				)),
		);
	}
	page
}

fn about(s: &State, kit: &Kit) -> El {
	let version = s.workspace.version.trim().to_owned();
	let label = if version.is_empty() {
		"Version unavailable".to_owned()
	} else {
		format!("OMP {version}")
	};
	let mut version_row = row()
		.w_full()
		.center_y()
		.gap(12.0)
		.flex_wrap()
		.child(text(label).font(UI_MED).color(kit.c.text_base));
	if !version.is_empty() {
		let copy = version.clone();
		version_row = version_row.child(
			action_button(
				kit,
				"settings-about-version".to_owned(),
				"Copy version".to_owned(),
				kit.c.text_muted,
			)
			.on_press_tx(move |_s: &mut State, tx| tx.copy(copy.as_str())),
		);
	}
	card(kit)
		.padding(20.0)
		.gap(12.0)
		.child(text("Oh My Pi").font(TITLE).color(kit.c.text_base))
		.child(version_row)
		.child(divider(kit))
		.child(note(
			kit,
			"A local-first coding agent workspace. Sessions, projects, and credentials stay on this \
			 machine.",
		))
		.child(note(kit, "MIT licensed."))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_settings_page_is_reachable_and_searchable() {
		let mut pages = Vec::new();
		for group in Page::GROUPS {
			for &page in group {
				pages.push(page);
			}
		}
		let mut keys: Vec<&str> = pages.iter().map(|page| page.details().0).collect();
		keys.sort_unstable();
		keys.dedup();
		assert_eq!(keys.len(), pages.len(), "page keys stay unique for focus and tests");

		assert!(Page::General.matches("follow up queue steer"));
		assert!(Page::General.matches("question answers ctrl enter"));
		assert!(Page::General.matches("keep panel worktree"));
		assert!(Page::Appearance.matches("zoom pinch scheme"));
		assert!(Page::Notifications.matches("background notifications"));
		assert!(Page::Providers.matches("providers api key"));
		assert!(Page::Projects.matches("folders workspace"));
		assert!(Page::Extensions.matches("mcp skills"));
		assert!(Page::Worktrees.matches("git checkout"));
		assert!(Page::Server.matches("daemon endpoint"));
		assert!(Page::Pairing.matches("mobile qr"));
		assert!(Page::Browser.matches("chromium tabs"));
		assert!(Page::Shortcuts.matches("palette find terminal zoom"));
		assert!(Page::About.matches("version license"));
		assert!(!Page::About.matches("providers"));
	}
	#[test]
	fn palette_navigation_opens_providers_and_models_directly() {
		let mut state = State::default();
		state.apply(crate::Command::Workspace(Box::new(crate::DesktopWorkspace {
			providers: vec![crate::DesktopProvider {
				id: "p".into(),
				label: "Provider".into(),
				..crate::DesktopProvider::default()
			}],
			models: vec![crate::DesktopModel {
				id: "p/model".into(),
				label: "Model".into(),
				provider: "Provider".into(),
				provider_id: "p".into(),
				..crate::DesktopModel::default()
			}],
			..crate::DesktopWorkspace::default()
		})));
		let mut rt =
			rune::Runtime::new(state, super::super::view, (980.0, 760.0), rune::Env::new(false, 1.0));
		rt.poll = Some(super::super::apply_window_requests);
		rt.frame(0.0);
		rt.update(|s, tx| show(s, Page::Providers, "command-palette", tx));
		rt.frame(0.0);
		assert!(rt.find(providers::SEARCH_KEY).is_some());
		assert!(rt.find(super::FOCUS).is_some(), "the Settings page itself is open");
		rt.update(|s, tx| show(s, Page::Models, "command-palette", tx));
		rt.frame(0.0);
		assert!(rt.find(models::SEARCH_KEY).is_some());
		assert!(rt.find(providers::SEARCH_KEY).is_none());

		// A provider response can arrive after opening Models. It belongs to
		// Providers and must not displace the feedback for the active page.
		const PROVIDER: &str = "Fixture provider sign-in failed.";
		const MODEL: &str = "Fixture model refresh finished.";
		rt.update(|s, _| {
			s.apply(crate::Command::SettingsStatus(MODEL.into(), Some("models".into())));
			s.apply(crate::Command::SettingsStatus(PROVIDER.into(), Some("providers".into())));
		});
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|e| e.text.as_deref() == Some(MODEL))
		);
		assert!(
			!rt.elements()
				.iter()
				.any(|e| e.text.as_deref() == Some(PROVIDER))
		);
		rt.update(|s, tx| show(s, Page::Providers, "command-palette", tx));
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|e| e.text.as_deref() == Some(PROVIDER))
		);
		assert!(
			!rt.elements()
				.iter()
				.any(|e| e.text.as_deref() == Some(MODEL))
		);
	}
}
