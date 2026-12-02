use rune::{
	Current, El, Icon, Key, Mods, ScrollSpec, TextEdit, TextStyle, Tx, col, el, icon, row, text,
	text_input,
};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	State, navigation,
	style::{UI, UI_MED},
};

pub(super) const FOCUS: &str = "settings-search";
const MODEL_SEARCH: &str = "settings-model-search";
const SCROLL: &str = "settings-scroll";
const TITLE: TextStyle = TextStyle::new(16.0, 600.0).lh(22.0);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
	#[default]
	General,
	Appearance,
	Models,
	Shortcuts,
}

impl Page {
	const GROUPS: [&'static [Self]; 2] =
		[&[Self::General, Self::Appearance, Self::Shortcuts], &[Self::Models]];

	fn details(self) -> (&'static str, &'static str, &'static Icon, &'static str, &'static str) {
		match self {
			Self::General => (
				"settings-general",
				"Preferences",
				&icons::SLIDERS,
				"Customize the interface and default agent behavior.",
				"general preferences interface tab layout top side steering queued messages one at a \
				 time all title generator fork tiny",
			),
			Self::Appearance => (
				"settings-appearance",
				"Appearance",
				&icons::APPEARANCE,
				"Choose how OMP looks on this device.",
				"appearance preferences color scheme theme system light dark",
			),
			Self::Models => (
				"settings-models",
				"Models",
				&icons::MODELS,
				"Choose the default model for sessions without an override.",
				"models default model provider",
			),
			Self::Shortcuts => (
				"settings-shortcuts",
				"Shortcuts",
				&icons::KEYBOARD,
				"Keyboard shortcuts for the desktop app and composer.",
				"shortcuts keyboard keys hotkeys open project search sessions send prompt escape \
				 focus close window",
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
	page:        Page,
	query:       TextEdit,
	model_query: TextEdit,
}

pub(super) fn view(s: &State, screen: &Screen, kit: &Kit, panel_width: f32) -> El {
	let narrow = panel_width < 800.0;
	let inset = if panel_width < 480.0 { 16.0 } else { 24.0 };
	let rail_width = if panel_width >= 1008.0 { 256.0 } else { 224.0 };
	let query = screen.query.text.trim().to_lowercase();
	let nav = navigation(screen, kit, &query, narrow, panel_width);
	let page_width = if narrow {
		panel_width - inset * 2.0
	} else {
		panel_width - 48.0 - rail_width - 32.0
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
					.child(nav.max_w(720.0)),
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
		base.child(
			scroll.child(
				row().w_full().justify_center().px(inset).child(
					row()
						.w_full()
						.max_w(1008.0)
						.items_start()
						.gap(32.0)
						.child(nav.w(rail_width).pr(12.0).pt(48.0).pb(32.0).sticky_top(0.0))
						.child(content.grow(1.0).shrink().pt(48.0).pb(64.0)),
				),
			),
		)
	}
}

fn navigation(screen: &Screen, kit: &Kit, query: &str, narrow: bool, width: f32) -> El {
	let back = navigation::button(kit, "settings-back")
		.self_start()
		.h(if narrow { 44.0 } else { 28.0 })
		.px(6.0)
		.gap(8.0)
		.label_static("Back to app")
		.help("Back to app (Esc)")
		.on_press_tx(State::close_settings)
		.child(
			icon(&icons::ARROW_LEFT, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(text("Back to app").font(UI).color(kit.c.text_muted));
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
				.find(|page| page.matches(&query))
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
		.child(
			search_box(kit, input, narrow)
				.fill(rune::Color::TRANSPARENT)
				.border(0.0, rune::Color::TRANSPARENT),
		);
	let mut compact_tabs = row().w_full().gap(4.0);
	let mut any = false;
	for pages in Page::GROUPS {
		let across = narrow && width >= 440.0;
		let mut group_items = if narrow {
			row().w_full().gap(4.0)
		} else {
			col().w_full().gap(4.0)
		};
		let mut some = false;
		for &page in pages.iter().filter(|page| page.matches(query)) {
			let (key, label, glyph, ..) = page.details();
			let selected = screen.page == page;
			let mut item = navigation::button(kit, key)
				.h(if narrow { 44.0 } else { 28.0 })
				.px(6.0)
				.gap(8.0)
				.label_static(label)
				.on_press_tx(move |s: &mut State, tx| open_page(s, page, tx));
			item = if narrow {
				item.grow(1.0).shrink().min_w(0.0).justify_center()
			} else {
				item.w_full()
			};
			if selected {
				item = item.fill(kit.c.layer_03).current(Current::Page);
			}
			if !narrow || width >= 560.0 {
				item = item.child(icon(glyph, 16.0).color(kit.c.icon_muted).a11y_hidden());
			}
			let item = item.child(
				text(label)
					.font(UI)
					.color(if selected {
						kit.c.text_base
					} else {
						kit.c.text_muted
					})
					.truncate()
					.shrink()
					.min_w(0.0),
			);
			if across {
				compact_tabs = compact_tabs.child(item);
			} else {
				group_items = group_items.child(item);
			}
			some = true;
		}
		if some {
			any = true;
			if !across {
				nav = nav.child(group_items);
			}
		}
	}
	if !any {
		nav.child(note(kit, "No matching settings.").role("status").px(6.0))
	} else if narrow && width >= 440.0 {
		nav.child(compact_tabs)
	} else {
		nav
	}
}

fn open_page(s: &mut State, page: Page, tx: &mut Tx) {
	if let Some(screen) = &mut s.settings {
		screen.page = page;
		if !screen.query.text.is_empty() {
			screen.query.replace_text("");
		}
		tx.scroll_to_instant(SCROLL, 0.0, 0.0);
	}
}

fn search_field(
	kit: &Kit,
	key: &'static str,
	label: &'static str,
	value: &TextEdit,
	edit: fn(&mut State) -> &mut TextEdit,
	narrow: bool,
) -> El {
	text_input(value, UI)
		.key(key)
		.role("searchbox")
		.label_static(label)
		.single_line()
		.spellcheck(false)
		.grow(1.0)
		.min_w(0.0)
		.h(if narrow { 40.0 } else { 28.0 })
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
		.focus_within_ring(1.0, -1.0, kit.c.border_focus)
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
		.max_w(720.0)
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
	if !s.settings_status.is_empty() {
		page = page.child(note(kit, &s.settings_status).role("status"));
	} else if s.status.starts_with("Startup failed") {
		page = page.child(note(kit, &s.status).role("status"));
	} else if !s.workspace_seen && screen.page != Page::Shortcuts {
		page = page.child(note(kit, "Loading settings…").role("status"));
	}
	let prefs = &s.workspace.preferences;
	let body = match screen.page {
		Page::General if s.workspace_seen => col()
			.w_full()
			.gap(16.0)
			.child(
				text("General")
					.role("heading")
					.font(UI_MED)
					.color(kit.c.text_base),
			)
			.child(setting_list(kit, [
				interface_layout(kit, stack, &prefs.tab_layout),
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
					"Title generator",
					"Generate session titles with a fork of the session or the tiny model.",
					"titleGenerator",
					&prefs.title_generator,
					&[("fork", "Fork"), ("tiny", "Tiny")],
				),
			])),
		Page::Appearance if s.workspace_seen => setting_list(kit, [setting(
			kit,
			stack,
			"Color scheme",
			"Follow the system appearance or choose light or dark.",
			"colorScheme",
			&prefs.color_scheme,
			&[("system", "System"), ("light", "Light"), ("dark", "Dark")],
		)]),
		Page::Models if s.workspace_seen => models(s, screen, kit, stack),
		Page::Shortcuts => shortcuts(kit),
		_ => return page,
	};
	page.child(body)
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

fn models(s: &State, screen: &Screen, kit: &Kit, compact: bool) -> El {
	let default = &s.workspace.preferences.default_model_id;
	let heading = if default.is_empty() {
		"No default model is set.".to_owned()
	} else if let Some(model) = s.workspace.models.iter().find(|model| model.id == *default) {
		format!(
			"Default: {}",
			if model.label.is_empty() {
				&model.id
			} else {
				&model.label
			}
		)
	} else {
		format!("Default: {default} (unavailable)")
	};
	let mut page = col().w_full().gap(12.0).child(note(kit, &heading));
	let active = &s.workspace.model_id;
	if !active.is_empty() && active != default {
		let label = if s.workspace.model_label.is_empty() {
			active
		} else {
			&s.workspace.model_label
		};
		page = page.child(note(kit, &format!("Current session: {label}")));
	}
	if s.workspace.models.is_empty() {
		return page.child(
			card(kit).padding(16.0).child(
				note(kit, "No models are available. Check your OMP provider configuration.")
					.role("status"),
			),
		);
	}
	let field = search_field(
		kit,
		MODEL_SEARCH,
		"Search models",
		&screen.model_query,
		|s| {
			&mut s
				.settings
				.as_mut()
				.expect("model search is mounted")
				.model_query
		},
		compact,
	);
	page = page.child(search_box(kit, field, compact));
	let query = screen.model_query.text.trim().to_lowercase();
	let mut list = card(kit)
		.role("radiogroup")
		.label_static("Default model")
		.focus_group()
		.padding(4.0);
	let mut found = false;
	for model in s.workspace.models.iter().filter(|model| {
		query.is_empty()
			|| [&model.label, &model.id, &model.provider]
				.iter()
				.any(|value| value.to_lowercase().contains(&query))
	}) {
		found = true;
		let selected = model.id == *default;
		let title = if model.label.is_empty() {
			&model.id
		} else {
			&model.label
		};
		let label = if model.provider.is_empty() {
			title.clone()
		} else {
			format!("{title}, {}", model.provider)
		};
		let mut item = navigation::button(kit, format!("settings-model-{}", model.id))
			.role("radio")
			.checked(selected)
			.label(label)
			.w_full()
			.px(8.0)
			.py(6.0)
			.gap(8.0)
			.min_h(44.0)
			.child(
				if selected {
					icon(&icons::CHECK, 16.0).color(kit.c.icon_base)
				} else {
					el().w(16.0)
				}
				.a11y_hidden(),
			)
			.child(
				col()
					.grow(1.0)
					.shrink()
					.min_w(0.0)
					.gap(2.0)
					.child(
						text(title.clone())
							.font(UI_MED)
							.color(kit.c.text_base)
							.truncate(),
					)
					.children((!model.provider.is_empty()).then(|| {
						text(model.provider.clone())
							.font(UI)
							.color(kit.c.text_muted)
							.truncate()
					})),
			);
		if selected {
			item = item
				.fill(kit.c.layer_03)
				.child(text("Default").font(UI).color(kit.c.text_muted));
		} else {
			let id = model.id.clone();
			item = item.on_press(move |s: &mut State| s.change_setting("defaultModelId", &id));
		}
		list = list.child(item);
	}
	if !found {
		list = list.child(
			note(kit, "No matching models.")
				.role("status")
				.px(12.0)
				.py(8.0),
		);
	}
	page.child(list)
}

fn shortcuts(kit: &Kit) -> El {
	let command = if cfg!(target_os = "macos") {
		"⌘"
	} else {
		"Ctrl+"
	};
	let chords = [
		("Open settings", format!("{command},")),
		("Open project", format!("{command}O")),
		("Search sessions", format!("{command}K")),
		("New session", format!("{command}N")),
		("Focus composer", format!("{command}L")),
		("Close window", format!("{command}W")),
		("Send prompt", "Enter".to_owned()),
		("New line in prompt", "Shift+Enter".to_owned()),
		("Back from settings or dismiss a picker", "Esc".to_owned()),
	];
	setting_list(
		kit,
		chords.into_iter().map(|(action, chord)| {
			row()
				.w_full()
				.center_y()
				.min_h(46.0)
				.py(8.0)
				.gap(12.0)
				.child(
					text(action)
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
		}),
	)
}
