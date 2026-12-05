//! Settings > Extensions: the real MCP, plugin, and skill inventory with
//! explicit toggles, source paths, and filtering. Unsupported rows stay
//! visible with their truthful state instead of offering a fake switch.

use std::{
	path::Path,
	sync::atomic::{AtomicU64, Ordering},
};

use rune::{Color, El, Icon, TextEdit, TextStyle, Tx, col, icon, row, spacer, text};
use rune_kit::{Kit, Switch};
use rune_theme_opencode::icons;

use super::{
	super::{
		navigation,
		style::{UI, UI_MED},
	},
	Screen, State, card, divider, note, search_box, search_field, status_tag,
};
use crate::{DesktopAnswer, DesktopExtensionItem, DesktopExtensions};

pub(super) const SEARCH_KEY: &str = "settings-extensions-search";
pub(super) const REQUEST_PREFIX: &str = "settings-extensions:";
const PAGE_KEY: &str = "settings-extensions-page";
const META: TextStyle = TextStyle::new(11.0, 550.0).lh(14.0);

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct Pending {
	label: String,
}

#[derive(Default)]
pub(super) struct Panel {
	query:       TextEdit,
	rows:        Vec<DesktopExtensionItem>,
	config_path: String,
	error:       String,
	notice:      String,
	loading:     bool,
	active:      bool,
	pending:     Option<Pending>,
	request_id:  String,
}

impl Panel {
	fn next_request(&mut self) -> String {
		let serial = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
		self.request_id = format!("{REQUEST_PREFIX}{serial}");
		self.request_id.clone()
	}

	fn status(&self) -> Option<(String, bool)> {
		if let Some(pending) = &self.pending {
			return Some((format!("Updating {}…", pending.label), false));
		}
		if !self.notice.is_empty() {
			return Some((self.notice.clone(), false));
		}
		if !self.error.is_empty() {
			return Some((self.error.clone(), true));
		}
		self
			.loading
			.then(|| ("Loading extensions…".to_owned(), false))
	}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
	Mcp,
	Plugins,
	Skills,
}

impl Group {
	const ALL: [Self; 3] = [Self::Mcp, Self::Plugins, Self::Skills];

	fn kind(self) -> &'static str {
		match self {
			Self::Mcp => "mcp",
			Self::Plugins => "plugin",
			Self::Skills => "skill",
		}
	}

	fn label(self) -> &'static str {
		match self {
			Self::Mcp => "MCP servers",
			Self::Plugins => "Plugins",
			Self::Skills => "Skills",
		}
	}

	fn empty(self) -> &'static str {
		match self {
			Self::Mcp => "No MCP servers configured.",
			Self::Plugins => "No plugins installed.",
			Self::Skills => "No skills discovered.",
		}
	}

	fn search_terms(self) -> &'static str {
		match self {
			Self::Mcp => "mcp server servers",
			Self::Plugins => "plugin plugins extension module modules",
			Self::Skills => "skill skills",
		}
	}

	fn glyph(self) -> &'static Icon {
		match self {
			Self::Mcp => &icons::MCP,
			Self::Plugins => &icons::CUBE,
			Self::Skills => &icons::BRAIN,
		}
	}

	fn from_kind(kind: &str) -> Option<Self> {
		match kind {
			"mcp" => Some(Self::Mcp),
			"plugin" => Some(Self::Plugins),
			"skill" => Some(Self::Skills),
			_ => None,
		}
	}
}

/// Start a Settings-scoped inventory request. The prefixed id lets the parent
/// route this response away from the toolbar popover.
pub(super) fn open(s: &mut State, tx: &mut Tx) {
	if s.closing || s.switching {
		return;
	}
	let request = {
		let Some(screen) = &mut s.settings else {
			return;
		};
		let panel = &mut screen.settings_extensions;
		panel.active = true;
		panel.loading = true;
		panel.error.clear();
		panel.notice.clear();
		panel.pending = None;
		panel.next_request()
	};
	s.emit("extensions-list", String::new(), vec![DesktopAnswer {
		id:    "requestId".to_owned(),
		value: request,
	}]);
	tx.focus_when_shown(SEARCH_KEY, tx.by_keys());
}

/// Reset the page and release the worker's view once. The parent may also drop
/// the whole Screen and emit the close itself; this is idempotent either way.
pub(super) fn close(s: &mut State) {
	let active = {
		let Some(screen) = &mut s.settings else {
			return;
		};
		let panel = &mut screen.settings_extensions;
		let active = panel.active;
		panel.active = false;
		panel.loading = false;
		panel.pending = None;
		panel.request_id.clear();
		panel.rows.clear();
		panel.config_path.clear();
		panel.error.clear();
		panel.notice.clear();
		active
	};
	if active {
		s.emit_simple("extensions-close");
	}
}

/// Apply a response only when it belongs to the request this page sent.
pub(super) fn apply(s: &mut State, extensions: DesktopExtensions) {
	if !extensions.request_id.starts_with(REQUEST_PREFIX) {
		return;
	}
	let Some(screen) = &mut s.settings else {
		return;
	};
	let panel = &mut screen.settings_extensions;
	if panel.request_id.is_empty() || panel.request_id != extensions.request_id {
		return;
	}
	panel.rows = extensions.rows;
	panel.config_path = extensions.config_path;
	panel.error = extensions.error;
	if !panel.error.is_empty() {
		panel.notice.clear();
	}
	panel.loading = false;
	panel.pending = None;
}

fn request_refresh(s: &mut State) {
	let request = {
		let Some(screen) = &mut s.settings else {
			return;
		};
		let panel = &mut screen.settings_extensions;
		if !panel.active || panel.loading || panel.pending.is_some() {
			return;
		}
		panel.loading = true;
		panel.error.clear();
		panel.notice.clear();
		panel.next_request()
	};
	s.emit("extensions-list", String::new(), vec![DesktopAnswer {
		id:    "requestId".to_owned(),
		value: request,
	}]);
}

fn request_toggle(s: &mut State, label: &str, kind: &str, value: &str, enabled: bool) {
	if value.is_empty() {
		return;
	}
	let request = {
		let Some(screen) = &mut s.settings else {
			return;
		};
		let panel = &mut screen.settings_extensions;
		if !panel.active || panel.loading || panel.pending.is_some() {
			return;
		}
		panel.pending = Some(Pending { label: label.to_owned() });
		panel.notice.clear();
		panel.error.clear();
		panel.next_request()
	};
	s.emit("extensions-toggle", value.to_owned(), vec![
		DesktopAnswer { id: "value".to_owned(), value: enabled.to_string() },
		DesktopAnswer { id: "kind".to_owned(), value: kind.to_owned() },
		DesktopAnswer { id: "requestId".to_owned(), value: request },
	]);
}

fn copy_path(s: &mut State, tx: &mut Tx, path: &str, what: &str) {
	if path.is_empty() {
		return;
	}
	tx.copy(path);
	if let Some(screen) = &mut s.settings {
		let panel = &mut screen.settings_extensions;
		if panel.active {
			panel.notice = format!("Copied {what}");
			panel.error.clear();
		}
	}
}

fn open_source(s: &mut State, tx: &mut Tx, path: &str, what: &str) {
	match tx.open_path(path) {
		Ok(()) => {
			if let Some(screen) = &mut s.settings {
				screen.settings_extensions.error.clear();
			}
		},
		Err(error) => {
			if let Some(screen) = &mut s.settings {
				let panel = &mut screen.settings_extensions;
				panel.error = format!("Could not open {what}: {error}");
				panel.notice.clear();
			}
		},
	}
}

pub(super) fn page(_s: &State, screen: &Screen, kit: &Kit, stack: bool) -> El {
	let panel = &screen.settings_extensions;
	let query = panel.query.text.trim().to_lowercase();
	let terms: Vec<&str> = query.split_whitespace().collect();
	let field = search_field(
		kit,
		SEARCH_KEY,
		"Search extensions",
		&panel.query,
		|s| {
			&mut s
				.settings
				.as_mut()
				.expect("extensions search is mounted")
				.settings_extensions
				.query
		},
		stack,
	);
	let mut search = row()
		.w_full()
		.min_w(0.0)
		.gap(8.0)
		.center_y()
		.child(search_box(kit, field, stack).grow(1.0).shrink().min_w(0.0));
	if !query.is_empty() {
		search = search.child(
			navigation::button(kit, "settings-extensions-search-clear")
				.h(if stack { 40.0 } else { 28.0 })
				.px(8.0)
				.label_static("Clear search")
				.help("Clear search")
				.child(text("Clear").font(UI).color(kit.c.text_muted))
				.on_press_tx(|s: &mut State, tx: &mut Tx| {
					if let Some(screen) = &mut s.settings {
						screen.settings_extensions.query.replace_text("");
					}
					tx.focus_when_shown(SEARCH_KEY, true);
				}),
		);
	}
	let mut page = col()
		.key(PAGE_KEY)
		.w_full()
		.gap(16.0)
		.child(note(
			kit,
			"MCP servers, installed plugins, and skills from this workspace. Rows follow the same \
			 inventory as the toolbar Extensions menu; toggles save to your settings and source \
			 files are opened or copied without being edited here.",
		))
		.child(search)
		.child(summary(panel, kit, stack));
	if panel.rows.is_empty() && panel.loading {
		return page.child(
			card(kit)
				.padding(16.0)
				.child(note(kit, "Loading extensions…").role("status")),
		);
	}
	let mut shown = 0usize;
	for group in Group::ALL {
		let (items, total) = group_items(panel, group, &terms);
		if !terms.is_empty() && items.is_empty() {
			continue;
		}
		shown += 1;
		page = page.child(group_section(kit, panel, group, &items, total, &terms, stack));
	}
	if shown == 0 {
		page = page.child(card(kit).padding(16.0).gap(8.0).child(
			note(kit, "No matching extensions. Search by name, ID, source, or path.").role("status"),
		));
	}
	page
}

fn summary(panel: &Panel, kit: &Kit, stack: bool) -> El {
	let mcp = count_kind(panel, Group::Mcp);
	let plugins = count_kind(panel, Group::Plugins);
	let skills = count_kind(panel, Group::Skills);
	let enabled = panel.rows.iter().filter(|item| is_enabled(item)).count();
	let plugin_noun = if plugins == 1 { "plugin" } else { "plugins" };
	let skill_noun = if skills == 1 { "skill" } else { "skills" };
	let counts = format!("{mcp} MCP · {plugins} {plugin_noun} · {skills} {skill_noun}");
	let mut facts = col().w_full().gap(4.0).child(
		row()
			.w_full()
			.gap(8.0)
			.center_y()
			.flex_wrap()
			.child(text(counts).font(UI_MED).color(kit.c.text_base))
			.child(
				text(format!("{enabled} enabled"))
					.font(UI)
					.color(kit.c.text_muted),
			),
	);
	if let Some((status, error)) = panel.status() {
		facts = facts.child(
			text(status)
				.font(UI)
				.color(if error {
					kit.c.danger.fg
				} else {
					kit.c.text_faint
				})
				.wrap()
				.role("status"),
		);
	}
	let refresh_label = if panel.loading {
		"Refreshing…"
	} else {
		"Refresh"
	};
	let mut refresh = navigation::button(kit, "settings-extensions-refresh")
		.h(28.0)
		.px(8.0)
		.label_static("Refresh extensions")
		.help("Refresh extensions")
		.child(text(refresh_label).font(UI_MED).color(kit.c.text_base))
		.on_press_tx(|s: &mut State, _tx: &mut Tx| request_refresh(s));
	if panel.loading || panel.pending.is_some() {
		refresh = refresh.disabled(true).opacity(0.55);
	}
	let actions = if stack {
		col().items_start().gap(8.0).child(refresh)
	} else {
		row().items_start().gap(8.0).child(refresh)
	};
	card(kit)
		.padding(16.0)
		.gap(10.0)
		.child(facts)
		.child(actions)
}

fn group_items<'a>(
	panel: &'a Panel,
	group: Group,
	terms: &[&str],
) -> (Vec<(usize, &'a DesktopExtensionItem)>, usize) {
	let mut items = Vec::new();
	let mut total = 0usize;
	for (index, item) in panel.rows.iter().enumerate() {
		if item.kind.as_str() != group.kind() {
			continue;
		}
		total += 1;
		if matches(item, terms) {
			items.push((index, item));
		}
	}
	(items, total)
}

fn count_kind(panel: &Panel, group: Group) -> usize {
	panel
		.rows
		.iter()
		.filter(|item| item.kind.as_str() == group.kind())
		.count()
}

fn matches(item: &DesktopExtensionItem, terms: &[&str]) -> bool {
	if terms.is_empty() {
		return true;
	}
	let group = Group::from_kind(item.kind.as_str());
	let haystack = format!(
		"{} {} {} {} {} {} {}",
		item.id,
		item.label,
		item.detail,
		item.path,
		item.kind,
		item.state,
		group.map_or("", Group::search_terms)
	)
	.to_lowercase();
	terms.iter().all(|term| haystack.contains(term))
}

fn group_section(
	kit: &Kit,
	panel: &Panel,
	group: Group,
	items: &[(usize, &DesktopExtensionItem)],
	total: usize,
	terms: &[&str],
	stack: bool,
) -> El {
	let count = if terms.is_empty() {
		total.to_string()
	} else {
		format!("{} of {total}", items.len())
	};
	let mut section = card(kit).child(
		row()
			.w_full()
			.min_h(44.0)
			.px(12.0)
			.py(8.0)
			.gap(8.0)
			.center_y()
			.child(
				icon(group.glyph(), 16.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.child(
				text(group.label())
					.role("heading")
					.font(UI_MED)
					.color(kit.c.text_base),
			)
			.child(spacer())
			.child(text(count).font(META).color(kit.c.text_muted).a11y_hidden()),
	);
	if group == Group::Mcp {
		section = section.child(config_row(kit, panel));
	}
	section = section.child(divider(kit));
	if items.is_empty() {
		return section.child(note(kit, group.empty()).px(12.0).py(12.0).role("status"));
	}
	for (position, (index, item)) in items.iter().enumerate() {
		if position > 0 {
			section = section.child(divider(kit));
		}
		section = section.child(item_row(kit, item, *index, stack));
	}
	section
}

fn config_row(kit: &Kit, panel: &Panel) -> El {
	let path = panel.config_path.as_str();
	let mut line = row().w_full().px(12.0).pb(8.0).gap(6.0).center_y().child(
		col()
			.grow(1.0)
			.min_w(0.0)
			.gap(2.0)
			.child(text("User MCP config").font(META).color(kit.c.text_muted))
			.child(
				text(if path.is_empty() {
					"No user MCP config"
				} else {
					path
				})
				.font(UI)
				.color(kit.c.text_faint)
				.truncate(),
			),
	);
	if !path.is_empty() {
		let copy = path.to_owned();
		line = line.child(icon_button(
			kit,
			"settings-extensions-copy-mcp-config".to_owned(),
			"Copy MCP config path".to_owned(),
			&icons::COPY,
			move |s, tx| copy_path(s, tx, &copy, "MCP config path"),
		));
	}
	line
}

fn item_row(kit: &Kit, item: &DesktopExtensionItem, index: usize, stack: bool) -> El {
	let enabled = is_enabled(item);
	let (state, color) = state_badge(item, kit);
	let glyph = match item.kind.as_str() {
		"mcp" => &icons::MCP,
		"skill" => &icons::BRAIN,
		_ => &icons::CUBE,
	};
	let heading = row()
		.w_full()
		.gap(6.0)
		.center_y()
		.child(icon(glyph, 14.0).color(kit.c.icon_muted).a11y_hidden())
		.child(
			text(item.label.clone())
				.font(UI_MED)
				.color(kit.c.text_base)
				.grow(1.0)
				.min_w(0.0)
				.truncate(),
		)
		.child(status_tag(&state, color));
	let details = col()
		.grow(1.0)
		.min_w(0.0)
		.gap(2.0)
		.child(heading)
		.child(
			text(item.detail.clone())
				.font(UI)
				.color(kit.c.text_faint)
				.truncate(),
		)
		.child(
			text(item.id.clone())
				.font(META)
				.color(kit.c.text_faint)
				.truncate(),
		);
	let mut controls = row().gap(4.0).center_y().flex_wrap();
	if item.toggleable {
		let label = item.label.clone();
		let kind = item.kind.clone();
		let value = toggle_value(item);
		let switch_label = format!("{} {}", if enabled { "Disable" } else { "Enable" }, item.label);
		controls = controls.child(
			Switch::new(enabled)
				.label(switch_label.clone())
				.hide_label()
				.on_toggle(move |s: &mut State| request_toggle(s, &label, &kind, &value, !enabled))
				.build(kit)
				.key(toggle_key(item, index))
				.help(switch_label),
		);
	}
	if !item.path.is_empty() {
		if Path::new(&item.path).is_absolute() {
			let path = item.path.clone();
			let name = item.label.clone();
			controls = controls.child(icon_button(
				kit,
				open_key(item, index),
				format!("Open source for {name}"),
				&icons::OPEN_FILE,
				move |s, tx| open_source(s, tx, &path, "source"),
			));
		}
		let path = item.path.clone();
		let name = item.label.clone();
		controls = controls.child(icon_button(
			kit,
			copy_key(item, index),
			format!("Copy source path for {name}"),
			&icons::COPY,
			move |s, tx| copy_path(s, tx, &path, "source path"),
		));
	}
	let body = if stack {
		col()
			.w_full()
			.gap(8.0)
			.items_start()
			.child(details)
			.child(controls)
	} else {
		row()
			.w_full()
			.gap(12.0)
			.center_y()
			.child(details)
			.child(controls)
	};
	row()
		.key(row_key(item, index))
		.w_full()
		.px(12.0)
		.py(8.0)
		.child(body)
}

fn icon_button(
	kit: &Kit,
	key: String,
	label: String,
	glyph: &'static Icon,
	action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
	navigation::button(kit, key)
		.size(26.0, 26.0)
		.center()
		.label(label.clone())
		.help(label)
		.child(icon(glyph, 14.0).color(kit.c.icon_muted).a11y_hidden())
		.on_press_tx(action)
}

fn row_key(item: &DesktopExtensionItem, index: usize) -> String {
	format!("settings-extensions-row-{}-{index}", item.id)
}

fn toggle_key(item: &DesktopExtensionItem, index: usize) -> String {
	format!("settings-extensions-toggle-{}-{index}", item.id)
}

fn copy_key(item: &DesktopExtensionItem, index: usize) -> String {
	format!("settings-extensions-copy-{}-{index}", item.id)
}

fn open_key(item: &DesktopExtensionItem, index: usize) -> String {
	format!("settings-extensions-open-{}-{index}", item.id)
}

fn toggle_value(item: &DesktopExtensionItem) -> String {
	if item.kind == "mcp" {
		item
			.id
			.strip_prefix("mcp:")
			.unwrap_or(&item.label)
			.to_owned()
	} else {
		item.id.clone()
	}
}

fn is_enabled(item: &DesktopExtensionItem) -> bool {
	item
		.enabled
		.unwrap_or(matches!(item.state.as_str(), "active" | "connected"))
}

fn state_badge(item: &DesktopExtensionItem, kit: &Kit) -> (String, Color) {
	let (label, color) = match item.state.as_str() {
		"active" if item.kind == "mcp" => ("Active", kit.c.success.fg),
		"active" => ("On", kit.c.success.fg),
		"connected" => ("Connected", kit.c.success.fg),
		"connecting" => ("Connecting", kit.c.warning.fg),
		"disconnected" => ("Not connected", kit.c.text_muted),
		"inactive" | "disabled" => ("Off", kit.c.text_muted),
		"shadowed" => ("Shadowed", kit.c.warning.fg),
		"provider-disabled" => ("Provider off", kit.c.text_muted),
		other => (other, kit.c.text_muted),
	};
	(label.to_owned(), color)
}

#[cfg(test)]
mod tests {
	use rune::{Env, Runtime};

	use super::{super::Page, *};
	use crate::{DesktopExtensionItem, DesktopExtensions};

	fn item(
		id: &str,
		label: &str,
		kind: &str,
		detail: &str,
		path: &str,
		state: &str,
		enabled: Option<bool>,
		toggleable: bool,
	) -> DesktopExtensionItem {
		DesktopExtensionItem {
			id: id.to_owned(),
			label: label.to_owned(),
			kind: kind.to_owned(),
			detail: detail.to_owned(),
			path: path.to_owned(),
			state: state.to_owned(),
			enabled,
			toggleable,
		}
	}

	fn panel() -> Panel {
		Panel {
			rows: vec![
				item(
					"mcp:alpha",
					"alpha",
					"mcp",
					"Connected · 2 tools · OMP · user",
					"/tmp/mcp.json",
					"connected",
					Some(true),
					true,
				),
				item(
					"extension-module:repo-tools",
					"Repo tools",
					"plugin",
					"Agent Plugins · project",
					"/tmp/plugin/index.ts",
					"active",
					Some(true),
					true,
				),
				item(
					"skill:humanizer",
					"humanizer",
					"skill",
					"De-AI prose · OMP · user",
					"/tmp/skills/humanizer/SKILL.md",
					"active",
					Some(true),
					true,
				),
				item(
					"skill:shadowed",
					"shadowed",
					"skill",
					"OMP · user",
					"/tmp/skills/shadowed/SKILL.md",
					"shadowed",
					Some(false),
					false,
				),
			],
			config_path: "/tmp/mcp.json".to_owned(),
			..Panel::default()
		}
	}

	fn state_with(panel: Panel) -> State {
		let mut state = State::default();
		state.workspace_seen = true;
		state.settings =
			Some(Screen { page: Page::Extensions, settings_extensions: panel, ..Screen::default() });
		state
	}

	fn runtime(state: State) -> Runtime<State> {
		let mut rt =
			Runtime::new(state, super::super::super::view, (980.0, 760.0), Env::new(false, 1.0));
		rt.poll = Some(super::super::super::apply_window_requests);
		rt.frame(0.0);
		rt
	}

	#[test]
	fn groups_keep_stable_keys_and_search_by_source() {
		let mut rt = runtime(state_with(panel()));
		assert!(rt.find(SEARCH_KEY).is_some());
		assert!(rt.find("settings-extensions-row-mcp:alpha-0").is_some());
		assert!(rt.find("settings-extensions-toggle-mcp:alpha-0").is_some());
		assert!(
			rt.find("settings-extensions-toggle-extension-module:repo-tools-1")
				.is_some()
		);
		assert!(
			rt.find("settings-extensions-copy-skill:shadowed-3")
				.is_some()
		);
		assert!(
			rt.find("settings-extensions-toggle-skill:shadowed-3")
				.is_none(),
			"a shadowed row never offers a switch"
		);
		assert!(
			rt.find("settings-extensions-open-extension-module:repo-tools-1")
				.is_some(),
			"absolute source paths can be opened"
		);

		rt.update(|s, _| {
			s.settings
				.as_mut()
				.unwrap()
				.settings_extensions
				.query
				.replace_text("project");
		});
		rt.frame(0.0);
		assert!(rt.find("settings-extensions-row-mcp:alpha-0").is_none());
		assert!(
			rt.find("settings-extensions-row-extension-module:repo-tools-1")
				.is_some()
		);
		assert!(
			rt.find("settings-extensions-row-skill:humanizer-2")
				.is_none()
		);
	}

	#[test]
	fn filters_match_ids_sources_and_paths() {
		let plugin = item(
			"extension-module:repo-tools",
			"Repo tools",
			"plugin",
			"Agent Plugins · project",
			"/tmp/plugin/index.ts",
			"active",
			Some(true),
			true,
		);
		assert!(matches(&plugin, &["repo-tools"]));
		assert!(matches(&plugin, &["extension-module:repo-tools"]));
		assert!(matches(&plugin, &["agent", "project"]));
		assert!(matches(&plugin, &["/tmp/plugin/index.ts"]));
		assert!(!matches(&plugin, &["mcp"]));
		assert_eq!(toggle_value(&plugin), "extension-module:repo-tools");

		let mcp = item(
			"mcp:alpha",
			"alpha",
			"mcp",
			"Connected · OMP · user",
			"/tmp/mcp.json",
			"connected",
			Some(true),
			true,
		);
		assert_eq!(toggle_value(&mcp), "alpha");
	}

	#[test]
	fn stale_and_foreign_responses_do_not_replace_the_page() {
		let mut state = state_with(Panel::default());
		{
			let panel = &mut state.settings.as_mut().unwrap().settings_extensions;
			panel.active = true;
			panel.loading = true;
			panel.request_id = "settings-extensions:9".to_owned();
		}
		let row = item(
			"skill:humanizer",
			"humanizer",
			"skill",
			"OMP · user",
			"/tmp/skills/humanizer/SKILL.md",
			"active",
			Some(true),
			true,
		);
		apply(&mut state, DesktopExtensions {
			request_id:  "settings-extensions:8".to_owned(),
			rows:        vec![row.clone()],
			config_path: "/tmp/old.json".to_owned(),
			error:       String::new(),
		});
		apply(&mut state, DesktopExtensions {
			request_id:  "extensions-1".to_owned(),
			rows:        vec![row.clone()],
			config_path: "/tmp/old.json".to_owned(),
			error:       String::new(),
		});
		assert!(
			state
				.settings
				.as_ref()
				.unwrap()
				.settings_extensions
				.rows
				.is_empty()
		);

		apply(&mut state, DesktopExtensions {
			request_id:  "settings-extensions:9".to_owned(),
			rows:        vec![row],
			config_path: "/tmp/mcp.json".to_owned(),
			error:       String::new(),
		});
		let panel = &state.settings.as_ref().unwrap().settings_extensions;
		assert_eq!(panel.rows.len(), 1);
		assert_eq!(panel.config_path, "/tmp/mcp.json");
		assert!(!panel.loading);
	}

	#[test]
	fn open_starts_a_prefixed_request_and_close_resets_it() {
		let mut state = state_with(Panel::default());
		open(&mut state, &mut Tx::default());
		let panel = &state.settings.as_ref().unwrap().settings_extensions;
		assert!(panel.active);
		assert!(panel.loading);
		assert!(panel.request_id.starts_with(REQUEST_PREFIX));

		close(&mut state);
		let panel = &state.settings.as_ref().unwrap().settings_extensions;
		assert!(!panel.active);
		assert!(!panel.loading);
		assert!(panel.request_id.is_empty());
	}

	#[test]
	fn request_ids_are_prefixed_and_never_reused() {
		let mut panel = Panel::default();
		let first = panel.next_request();
		let second = panel.next_request();
		assert!(first.starts_with(REQUEST_PREFIX));
		assert!(second.starts_with(REQUEST_PREFIX));
		assert_ne!(first, second);
	}
}
