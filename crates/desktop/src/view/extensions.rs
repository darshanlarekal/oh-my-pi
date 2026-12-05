//! Toolbar Extensions popover: three compact groups over the session's real
//! MCP, plugin and skill inventory, plus the MCP source and its live toggles.
//!
//! Wide windows show a side submenu (hover, click, Right or Return); narrow
//! windows drill into the group with a Back row. Opening is read-only: only an
//! explicit MCP toggle asks the worker to persist and reconnect.

use rune::{El, HasPopup, Key, Mods, ScrollSpec, TextStyle, Tx, col, el, icon, row, spacer, text};
use rune_kit::{Kit, Placement, Switch, popover};
use rune_theme_opencode::icons;

use super::{
	State, navigation, settings,
	style::{UI, UI_MED},
};
use crate::{DesktopAnswer, DesktopExtensionItem, DesktopExtensions};

const BUTTON: &str = "extensions-button";
const MENU: &str = "extensions-menu";
const ROOT_LIST: &str = "extensions-root-list";
const BACK: &str = "extensions-back";
const REFRESH: &str = "extensions-refresh";
const REFRESH_PAGE: &str = "extensions-refresh-page";
const COPY_CONFIG: &str = "extensions-copy-config";
const GROUP_MCP: &str = "extensions-group-mcp";
const GROUP_PLUGINS: &str = "extensions-group-plugins";
const GROUP_SKILLS: &str = "extensions-group-skills";
const WIDE: f32 = 880.0;
const ROOT_W: f32 = 236.0;
const PAGE_W: f32 = 356.0;
const BADGE: TextStyle = TextStyle::new(11.0, 550.0).lh(14.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
	#[default]
	Root,
	Mcp,
	Plugins,
	Skills,
}

impl Page {
	fn kind(self) -> &'static str {
		match self {
			Self::Mcp => "mcp",
			Self::Plugins => "plugin",
			Self::Skills => "skill",
			Self::Root => "",
		}
	}

	fn label(self) -> &'static str {
		match self {
			Self::Mcp => "MCP",
			Self::Plugins => "Plugins",
			Self::Skills => "Skills",
			Self::Root => "Extensions",
		}
	}

	fn group_key(self) -> &'static str {
		match self {
			Self::Mcp => GROUP_MCP,
			Self::Plugins => GROUP_PLUGINS,
			Self::Skills => GROUP_SKILLS,
			Self::Root => "",
		}
	}

	fn panel_key(self) -> String {
		format!("extensions-{}-panel", self.kind())
	}

	fn glyph(self) -> &'static rune::Icon {
		match self {
			Self::Mcp => &icons::PROVIDERS,
			Self::Plugins => &icons::CUBE,
			Self::Skills => &icons::BRAIN,
			Self::Root => &icons::EXTENSIONS,
		}
	}
}

#[derive(Clone)]
struct Item {
	id:         String,
	label:      String,
	kind:       String,
	detail:     String,
	path:       String,
	state:      String,
	enabled:    bool,
	toggleable: bool,
}

impl From<DesktopExtensionItem> for Item {
	fn from(item: DesktopExtensionItem) -> Self {
		Self {
			id:         item.id,
			label:      item.label,
			kind:       item.kind,
			detail:     item.detail,
			path:       item.path,
			state:      item.state,
			enabled:    item.enabled.unwrap_or(false),
			toggleable: item.toggleable,
		}
	}
}

pub(super) struct Menu {
	open:        bool,
	page:        Page,
	request_id:  String,
	rows:        Vec<Item>,
	config_path: String,
	error:       String,
	loading:     bool,
	pending:     Option<String>,
	notice:      Option<String>,
	next_id:     u64,
}

impl Default for Menu {
	fn default() -> Self {
		Self {
			open:        false,
			page:        Page::Root,
			request_id:  String::new(),
			rows:        Vec::new(),
			config_path: String::new(),
			error:       String::new(),
			loading:     false,
			pending:     None,
			notice:      None,
			next_id:     0,
		}
	}
}

impl Menu {
	pub(super) fn is_open(&self) -> bool {
		self.open
	}

	pub(super) fn reset(&mut self) {
		let next_id = self.next_id;
		*self = Self::default();
		self.next_id = next_id;
	}

	fn next_request(&mut self) -> String {
		self.next_id = self.next_id.wrapping_add(1);
		self.request_id = format!("extensions-{}", self.next_id);
		self.request_id.clone()
	}

	fn prepare(&mut self) -> String {
		let request = self.next_request();
		self.open = true;
		self.page = Page::Root;
		self.loading = true;
		self.error.clear();
		self.notice = None;
		request
	}

	fn dismiss(&mut self) -> bool {
		if !self.open {
			return false;
		}
		self.open = false;
		self.page = Page::Root;
		self.loading = false;
		self.pending = None;
		self.notice = None;
		true
	}

	fn count(&self, page: Page) -> usize {
		self
			.rows
			.iter()
			.filter(|item| item.kind == page.kind())
			.count()
	}

	fn page_items(&self, page: Page) -> impl Iterator<Item = (usize, &Item)> {
		let mut index = 0usize;
		self
			.rows
			.iter()
			.filter(move |item| item.kind == page.kind())
			.map(move |item| {
				let current = index;
				index += 1;
				(current, item)
			})
	}

	fn first_key(&self, page: Page, narrow: bool) -> String {
		for (index, item) in self.page_items(page) {
			match page {
				Page::Mcp if item.toggleable => {
					return action_key(page, index);
				},
				Page::Mcp if !item.path.is_empty() => return copy_key(page, index),
				Page::Plugins if !item.path.is_empty() => return action_key(page, index),
				Page::Skills if item.state == "active" => return action_key(page, index),
				Page::Plugins | Page::Mcp | Page::Skills => {},
				Page::Root => {},
			}
		}
		if narrow {
			BACK.to_owned()
		} else {
			REFRESH_PAGE.to_owned()
		}
	}

	fn status(&self) -> Option<(String, bool)> {
		if let Some(pending) = &self.pending {
			return Some((format!("Updating {pending}…"), false));
		}
		if let Some(notice) = &self.notice {
			return Some((notice.clone(), false));
		}
		if !self.error.is_empty() {
			return Some((self.error.clone(), true));
		}
		self
			.loading
			.then(|| ("Loading extensions…".to_owned(), false))
	}
}

fn action_key(page: Page, index: usize) -> String {
	format!("extensions-action-{}-{index}", page.kind())
}

fn copy_key(page: Page, index: usize) -> String {
	format!("extensions-copy-{}-{index}", page.kind())
}

fn action_name<'a>(item: &'a Item, kind: &str) -> &'a str {
	item
		.id
		.strip_prefix(kind)
		.and_then(|name| name.strip_prefix(':'))
		.unwrap_or(&item.label)
}

pub(super) fn apply(menu: &mut Menu, extensions: DesktopExtensions) {
	if !menu.open {
		return;
	}
	if !extensions.request_id.is_empty()
		&& !menu.request_id.is_empty()
		&& extensions.request_id != menu.request_id
	{
		return;
	}
	if menu.request_id.is_empty() {
		menu.request_id = extensions.request_id;
	}
	menu.rows = extensions.rows.into_iter().map(Item::from).collect();
	menu.config_path = extensions.config_path;
	menu.error = extensions.error;
	menu.loading = false;
	menu.pending = None;
}

/// The toolbar trigger. It opens on an explicit press only.
pub(super) fn button(s: &State, kit: &Kit) -> El {
	let open = s.extensions.is_open();
	navigation::transition_button(
		navigation::button(kit, BUTTON)
			.size(30.0, 30.0)
			.center()
			.label_static("Extensions")
			.help("Extensions")
			.has_popup(HasPopup::Menu)
			.controls(MENU)
			.expanded(open)
			.child(
				icon(&icons::EXTENSIONS, 16.0)
					.color(if open {
						kit.c.icon_base
					} else {
						kit.c.icon_muted
					})
					.a11y_hidden(),
			)
			.on_press_tx(toggle),
		s,
	)
}

/// Command-palette entry: opens the menu, or closes it when already open.
pub(super) fn toggle(s: &mut State, tx: &mut Tx) {
	if s.extensions.is_open() {
		close(s, tx);
	} else {
		open(s, tx);
	}
}

pub(super) fn open(s: &mut State, tx: &mut Tx) {
	if s.closing || s.switching {
		return;
	}
	let request = s.extensions.prepare();
	s.emit("extensions-list", String::new(), vec![DesktopAnswer {
		id:    "requestId".to_owned(),
		value: request,
	}]);
	tx.focus_when_shown(GROUP_MCP, tx.by_keys());
}

/// Closes the menu and releases the worker's live subscription.
pub(super) fn close(s: &mut State, tx: &mut Tx) {
	if !s.extensions.dismiss() {
		return;
	}
	s.emit("extensions-close", String::new(), Vec::new());
	tx.return_focus(BUTTON, tx.by_keys());
}

fn refresh(s: &mut State, _tx: &mut Tx) {
	if !s.extensions.is_open() || s.extensions.pending.is_some() {
		return;
	}
	s.extensions.loading = true;
	s.extensions.error.clear();
	let request = s.extensions.next_request();
	s.emit("extensions-list", String::new(), vec![DesktopAnswer {
		id:    "requestId".to_owned(),
		value: request,
	}]);
}

fn request_toggle(s: &mut State, _tx: &mut Tx, name: &str, enabled: bool) {
	if !s.extensions.is_open() || s.extensions.pending.is_some() {
		return;
	}
	let toggleable = s
		.extensions
		.rows
		.iter()
		.any(|item| item.kind == "mcp" && action_name(item, "mcp") == name && item.toggleable);
	if !toggleable {
		return;
	}
	s.extensions.pending = Some(name.to_owned());
	s.extensions.notice = None;
	let request = s.extensions.next_request();
	s.emit("extensions-toggle", name, vec![
		DesktopAnswer { id: "value".to_owned(), value: enabled.to_string() },
		DesktopAnswer { id: "requestId".to_owned(), value: request },
	]);
}

fn open_page(s: &mut State, tx: &mut Tx, page: Page, narrow: bool) {
	if !s.extensions.is_open() {
		return;
	}
	s.extensions.page = page;
	s.extensions.notice = None;
	let key = s.extensions.first_key(page, narrow);
	tx.focus_when_shown(key, tx.by_keys());
}

fn hover_page(s: &mut State, page: Page) {
	if s.extensions.is_open() && s.extensions.page != page {
		s.extensions.page = page;
		s.extensions.notice = None;
	}
}

fn back(s: &mut State, tx: &mut Tx) {
	let page = s.extensions.page;
	if page == Page::Root {
		return;
	}
	s.extensions.page = Page::Root;
	s.extensions.notice = None;
	tx.focus_when_shown(page.group_key(), true);
}

fn copy_path(s: &mut State, tx: &mut Tx, path: &str, what: &str) {
	if path.is_empty() {
		return;
	}
	tx.copy(path);
	s.extensions.notice = Some(format!("Copied {what}"));
}

fn insert_skill(s: &mut State, tx: &mut Tx, name: &str) {
	let editor = &mut s.composer;
	let draft = editor.text.trim_start();
	if draft.starts_with("/skill:") {
		let start = editor.text.len() - draft.len();
		let end = start + draft.find(char::is_whitespace).unwrap_or(draft.len());
		let separator = if end == editor.text.len() { " " } else { "" };
		editor.set_selection(start, end);
		editor.insert(&format!("/skill:{name}{separator}"));
	} else {
		editor.set_caret(0);
		editor.insert(&format!("/skill:{name} "));
	}
	editor.set_caret(editor.text.len());
	if s.extensions.dismiss() {
		s.emit("extensions-close", String::new(), Vec::new());
	}
	tx.focus_when_shown("composer", tx.by_keys());
}

pub(super) fn mount(s: &State, kit: &Kit, width: f32, height: f32, layer: &mut Vec<El>) {
	if !s.extensions.is_open() {
		return;
	}
	if width >= WIDE {
		let root = surface(s, kit, Page::Root, false, width, height).modal_tx(true, close);
		layer.push(popover::anchored(
			kit,
			kit.elevate(root, &kit.elevation.floating),
			BUTTON,
			Placement::BottomStart,
			6.0,
		));
		if s.extensions.page != Page::Root {
			let page = s.extensions.page;
			let panel = surface(s, kit, page, false, width, height);
			layer.push(popover::anchored(
				kit,
				kit.elevate(panel, &kit.elevation.floating),
				page.group_key(),
				Placement::RightStart,
				0.0,
			));
		}
		return;
	}
	let page = s.extensions.page;
	let mut panel = surface(s, kit, page, true, width, height).modal_tx(true, close);
	if page != Page::Root {
		panel = panel.on_escape(back);
	}
	layer.push(popover::anchored(
		kit,
		kit.elevate(panel, &kit.elevation.floating),
		BUTTON,
		Placement::BottomStart,
		6.0,
	));
}

fn surface(s: &State, kit: &Kit, page: Page, narrow: bool, window_width: f32, height: f32) -> El {
	let key = if page == Page::Root {
		MENU.to_owned()
	} else {
		page.panel_key()
	};
	let width = if page == Page::Root {
		ROOT_W
	} else {
		PAGE_W.min((window_width - 24.0).max(ROOT_W))
	};
	let panel = col()
		.key(key)
		.role("menu")
		.label_static(page.label())
		.w(width)
		.padding(4.0)
		.radius(kit.radius.lg)
		.fill(kit.c.bg_base)
		.border(1.0, kit.c.border_base)
		.focus_group();
	if page == Page::Root {
		panel.child(root_body(s, kit, narrow))
	} else {
		panel.child(page_body(s, kit, page, narrow, height))
	}
}

fn root_body(s: &State, kit: &Kit, narrow: bool) -> El {
	let mut body = col().key(ROOT_LIST).w_full().items_stretch();
	for page in [Page::Mcp, Page::Plugins, Page::Skills] {
		body = body.child(group_row(s, kit, page, narrow));
	}
	let (status, error) = s
		.extensions
		.status()
		.map_or((None, false), |(status, error)| (Some(status), error));
	let has_status = status.is_some();
	col()
		.w_full()
		.items_stretch()
		.child(
			text("Extensions")
				.font(UI)
				.color(kit.c.text_muted)
				.px(9.0)
				.pt(5.0)
				.pb(4.0),
		)
		.child(body)
		.child(separator(kit))
		.child(
			row()
				.w_full()
				.h(30.0)
				.px(8.0)
				.gap(6.0)
				.center_y()
				.children(status.map(|status| {
					text(status)
						.font(BADGE)
						.color(if error {
							kit.c.danger.fg
						} else {
							kit.c.text_faint
						})
						.min_w(0.0)
						.shrink()
						.truncate()
						.grow(1.0)
				}))
				.children((!has_status).then(|| spacer().grow(1.0)))
				.child(refresh_button(kit, REFRESH, s.extensions.loading)),
		)
		.child(
			navigation::button(kit, "extensions-manage")
				.role("menuitem")
				.w_full()
				.h(32.0)
				.px(9.0)
				.gap(9.0)
				.label_static("Manage extensions")
				.child(
					icon(&icons::SLIDERS, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(text("Manage extensions").font(UI).color(kit.c.text_base))
				.on_press_tx(|s: &mut State, tx| {
					settings::show(s, settings::Page::Extensions, BUTTON, tx)
				}),
		)
}

fn group_row(s: &State, kit: &Kit, page: Page, narrow: bool) -> El {
	let count = s.extensions.count(page);
	let active = s.extensions.page == page;
	let mut trigger = navigation::button(kit, page.group_key())
		.role("menuitem")
		.h(32.0)
		.w_full()
		.px(9.0)
		.gap(9.0)
		.label_static(page.label())
		.has_popup(HasPopup::Menu)
		.controls(page.panel_key())
		.expanded(active)
		.child(
			icon(page.glyph(), 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(text(page.label()).font(UI).color(kit.c.text_base))
		.child(spacer())
		.child(count_badge(kit, count))
		.child(
			icon(&icons::CHEVRON_RIGHT, 14.0)
				.color(kit.c.icon_faint)
				.a11y_hidden(),
		)
		.on_press_tx(move |s, tx| open_page(s, tx, page, narrow));
	if !narrow {
		trigger = trigger
			.on_hover_change(move |s, inside, _| {
				if inside {
					hover_page(s, page);
				}
			})
			.on_key(move |s, event, tx| {
				if event.mods == Mods::default() && event.key == Key::Right {
					open_page(s, tx, page, false);
					true
				} else {
					false
				}
			});
	}
	trigger
}

fn page_body(s: &State, kit: &Kit, page: Page, narrow: bool, height: f32) -> El {
	let mut header = row().w_full().h(32.0).px(7.0).gap(5.0).center_y();
	if narrow {
		header = header.child(
			navigation::button(kit, BACK)
				.size(26.0, 26.0)
				.center()
				.label_static("Back")
				.help("Back to extension groups")
				.child(
					icon(&icons::ARROW_LEFT, 15.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(back)
				.on_key(|s, event, tx| {
					if event.mods == Mods::default() && event.key == Key::Left {
						back(s, tx);
						true
					} else {
						false
					}
				}),
		);
	}
	header = header
		.child(text(page.label()).font(UI_MED).color(kit.c.text_base))
		.child(spacer())
		.child(with_back_key(refresh_button(kit, REFRESH_PAGE, s.extensions.loading)));
	let mut body = col().w_full().items_stretch().child(header);
	if page == Page::Mcp {
		body = body.child(config_header(s, kit));
	}
	if s
		.extensions
		.rows
		.iter()
		.all(|item| item.kind != page.kind())
		&& !s.extensions.loading
		&& s.extensions.error.is_empty()
	{
		body = body.child(empty_row(kit, page));
	} else {
		let mut list = col().key("extensions-page-list").w_full().gap(1.0);
		for (index, item) in s.extensions.page_items(page) {
			let pending = s.extensions.pending.as_deref() == Some(item.label.as_str());
			list = list.child(match page {
				Page::Mcp => mcp_row(kit, item, index, pending),
				Page::Plugins => plugin_row(kit, item, index),
				Page::Skills => skill_row(kit, item, index),
				Page::Root => el(),
			});
		}
		body = body.child(
			kit.scroll_bar(
				col()
					.key("extensions-page-scroll")
					.w_full()
					.max_h((height - 190.0).clamp(132.0, 380.0))
					.shrink()
					.min_h(0.0)
					.scroll(ScrollSpec::default())
					.child(list),
			),
		);
	}
	if let Some((status, error)) = s.extensions.status() {
		body = body.child(separator(kit)).child(
			text(status)
				.w_full()
				.px(8.0)
				.py(5.0)
				.font(BADGE)
				.color(if error {
					kit.c.danger.fg
				} else {
					kit.c.text_faint
				})
				.wrap(),
		);
	}
	col().w_full().items_stretch().child(body)
}

fn config_header(s: &State, kit: &Kit) -> El {
	let path = s.extensions.config_path.as_str();
	let mut line = row().w_full().gap(6.0).center_y().child(
		text(if path.is_empty() {
			"No user MCP config".to_owned()
		} else {
			path.to_owned()
		})
		.font(BADGE)
		.color(kit.c.text_faint)
		.min_w(0.0)
		.shrink()
		.truncate()
		.grow(1.0),
	);
	if !path.is_empty() {
		let source_path = path.to_owned();
		line = line.child(with_back_key(
			navigation::button(kit, COPY_CONFIG)
				.size(24.0, 24.0)
				.center()
				.label_static("Copy MCP config path")
				.help("Copy MCP config path")
				.child(
					icon(&icons::COPY, 14.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(move |s, tx| copy_path(s, tx, &source_path, "MCP config path")),
		));
	}
	col()
		.w_full()
		.px(8.0)
		.pb(4.0)
		.gap(3.0)
		.child(
			text("User configuration")
				.font(BADGE)
				.color(kit.c.text_muted),
		)
		.child(line)
		.child(el().h(1.0).w_full().fill(kit.c.border_muted))
}

fn mcp_row(kit: &Kit, item: &Item, index: usize, pending: bool) -> El {
	let detail = if pending {
		"Updating the live server…".to_owned()
	} else {
		item.detail.clone()
	};
	let text_col = col()
		.grow(1.0)
		.min_w(0.0)
		.gap(1.0)
		.child(
			text(item.label.clone())
				.font(UI)
				.color(if item.toggleable {
					kit.c.text_base
				} else {
					kit.c.text_muted
				})
				.truncate(),
		)
		.child(text(detail).font(BADGE).color(kit.c.text_faint).truncate());
	let mut line = if item.toggleable {
		let name = action_name(item, "mcp").to_owned();
		let enabled = item.enabled;
		let mut toggle = navigation::button(kit, action_key(Page::Mcp, index))
			.role("menuitemcheckbox")
			.checked(enabled)
			.grow(1.0)
			.min_w(0.0)
			.min_h(42.0)
			.px(8.0)
			.py(4.0)
			.gap(8.0)
			.center_y()
			.label(format!("{}, {}", name, item.detail))
			.child(
				el()
					.size(6.0, 6.0)
					.radius(3.0)
					.fill(if item.state == "connected" {
						kit.c.success.fg
					} else {
						kit.c.icon_faint
					})
					.a11y_hidden(),
			)
			.child(text_col)
			.child(
				Switch::new(enabled)
					.web()
					.flat()
					.build(kit)
					.focusable(false)
					.a11y_hidden(),
			)
			.on_press_tx(move |s, tx| request_toggle(s, tx, &name, !enabled));
		if pending {
			toggle = toggle.disabled(true).opacity(0.62);
		}
		row().w_full().gap(2.0).center_y().child(toggle)
	} else {
		row()
			.w_full()
			.min_h(42.0)
			.px(8.0)
			.py(4.0)
			.gap(8.0)
			.center_y()
			.label(format!("{}, {}", item.label, item.detail))
			.child(
				icon(&icons::CIRCLE_CHECK_BOLD, 14.0)
					.color(kit.c.icon_faint)
					.a11y_hidden(),
			)
			.child(text_col)
			.child(status_label(
				kit,
				if item.state == "shadowed" {
					"Shadowed"
				} else {
					"Provider off"
				}
				.to_owned(),
			))
	};
	if !item.path.is_empty() {
		let path = item.path.clone();
		let name = item.label.clone();
		let copy = navigation::button(kit, copy_key(Page::Mcp, index))
			.size(26.0, 26.0)
			.center()
			.label_static("Copy source path")
			.help(format!("Copy source path for {name}"))
			.child(
				icon(&icons::COPY, 14.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.on_press_tx(move |s, tx| copy_path(s, tx, &path, "MCP source path"));
		line = line.child(with_back_key(copy));
	}
	with_back_key(line)
}

fn plugin_row(kit: &Kit, item: &Item, index: usize) -> El {
	let text_col = col()
		.grow(1.0)
		.min_w(0.0)
		.gap(1.0)
		.child(
			text(item.label.clone())
				.font(UI)
				.color(kit.c.text_base)
				.truncate(),
		)
		.child(
			text(item.detail.clone())
				.font(BADGE)
				.color(kit.c.text_faint)
				.truncate(),
		);
	if item.path.is_empty() {
		return with_back_key(
			row()
				.w_full()
				.min_h(40.0)
				.px(8.0)
				.py(4.0)
				.gap(8.0)
				.center_y()
				.label(format!("{}, no source path", item.label))
				.child(
					icon(&icons::CUBE, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(text_col),
		);
	}
	let path = item.path.clone();
	let name = item.label.clone();
	let action = navigation::button(kit, action_key(Page::Plugins, index))
		.role("menuitem")
		.grow(1.0)
		.min_w(0.0)
		.min_h(40.0)
		.px(8.0)
		.py(4.0)
		.gap(8.0)
		.center_y()
		.label(format!("{}, copy source path", name))
		.help(format!("{}\n{}", item.detail, item.path))
		.child(
			icon(&icons::CUBE, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(text_col)
		.child(spacer())
		.child(text("Copy").font(BADGE).color(kit.c.text_faint))
		.child(
			icon(&icons::COPY, 14.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.on_press_tx(move |s, tx| copy_path(s, tx, &path, "plugin source path"));
	with_back_key(row().w_full().gap(2.0).center_y().child(action))
}

fn skill_row(kit: &Kit, item: &Item, index: usize) -> El {
	let text_col = col()
		.grow(1.0)
		.min_w(0.0)
		.gap(1.0)
		.child(
			text(item.label.clone())
				.font(UI)
				.color(kit.c.text_base)
				.truncate(),
		)
		.child(
			text(item.detail.clone())
				.font(BADGE)
				.color(kit.c.text_faint)
				.truncate(),
		);
	let mut line = if item.state == "active" {
		let name = action_name(item, "skill").to_owned();
		let insert = navigation::button(kit, action_key(Page::Skills, index))
			.role("menuitem")
			.grow(1.0)
			.min_w(0.0)
			.min_h(40.0)
			.px(8.0)
			.py(4.0)
			.gap(8.0)
			.center_y()
			.label(format!("Insert /skill:{}", name))
			.help(format!("Insert /skill:{} into the prompt", name))
			.child(
				icon(&icons::BRAIN, 16.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.child(text_col)
			.child(spacer())
			.child(text("/skill:").font(BADGE).color(kit.c.text_faint))
			.on_press_tx(move |s, tx| insert_skill(s, tx, &name));
		row().w_full().gap(2.0).center_y().child(insert)
	} else {
		let status = if item.state == "shadowed" {
			"Shadowed"
		} else {
			"Off"
		};
		row()
			.w_full()
			.min_h(40.0)
			.px(8.0)
			.py(4.0)
			.gap(8.0)
			.center_y()
			.label(format!("{}, {status}", item.label))
			.child(
				icon(&icons::BRAIN, 16.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.child(text_col)
			.child(status_label(kit, status.to_owned()))
	};
	if !item.path.is_empty() {
		let path = item.path.clone();
		let label = item.label.clone();
		line = line.child(with_back_key(
			navigation::button(kit, copy_key(Page::Skills, index))
				.size(26.0, 26.0)
				.center()
				.label_static("Copy skill source path")
				.help(format!("Copy source path for {label}"))
				.child(
					icon(&icons::COPY, 14.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(move |s, tx| copy_path(s, tx, &path, "skill source path")),
		));
	}
	with_back_key(line)
}

fn with_back_key(item: El) -> El {
	item.on_key(|s, event, tx| {
		if event.mods == Mods::default() && event.key == Key::Left {
			back(s, tx);
			true
		} else {
			false
		}
	})
}

fn status_label(kit: &Kit, status: String) -> El {
	row()
		.h(17.0)
		.px(4.0)
		.center_y()
		.radius(2.0)
		.fill(kit.c.layer_02)
		.border(0.5, kit.c.border_base)
		.child(
			text(status)
				.font(TextStyle { line_height: 11.0, ..BADGE })
				.color(kit.c.text_muted),
		)
}

fn count_badge(kit: &Kit, count: usize) -> El {
	row()
		.h(17.0)
		.px(4.0)
		.center_y()
		.radius(2.0)
		.fill(kit.c.layer_02)
		.border(0.5, kit.c.border_base)
		.child(
			text(count.to_string())
				.font(BADGE)
				.color(kit.c.text_muted)
				.a11y_hidden(),
		)
}

fn refresh_button(kit: &Kit, key: &'static str, loading: bool) -> El {
	let mut button = navigation::button(kit, key)
		.size(24.0, 24.0)
		.center()
		.label_static("Refresh extensions")
		.help("Refresh extensions")
		.child(
			icon(&icons::OUTLINE_ROTATE_CLOCKWISE, 14.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.on_press_tx(refresh);
	if loading {
		button = button.disabled(true).opacity(0.55);
	}
	button
}

fn empty_row(kit: &Kit, page: Page) -> El {
	let message = match page {
		Page::Mcp => "No MCP servers configured",
		Page::Plugins => "No plugins installed",
		Page::Skills => "No skills discovered",
		Page::Root => "",
	};
	text(message)
		.w_full()
		.px(9.0)
		.py(10.0)
		.font(BADGE)
		.color(kit.c.text_faint)
}

fn separator(kit: &Kit) -> El {
	el().h(1.0).w_full().my(3.0).fill(kit.c.border_muted)
}

#[cfg(test)]
mod tests {
	use rune::{Cx, Env, Runtime, col};

	use super::*;
	use crate::DesktopExtensionItem;

	fn item(
		label: &str,
		kind: &str,
		detail: &str,
		path: &str,
		state: &str,
		enabled: Option<bool>,
		toggleable: bool,
	) -> DesktopExtensionItem {
		DesktopExtensionItem {
			id: format!("{kind}:{label}"),
			label: label.to_owned(),
			kind: kind.to_owned(),
			detail: detail.to_owned(),
			path: path.to_owned(),
			state: state.to_owned(),
			enabled,
			toggleable,
		}
	}

	fn data() -> DesktopExtensions {
		DesktopExtensions {
			request_id:  "r1".to_owned(),
			rows:        vec![
				item(
					"alpha",
					"mcp",
					"Connected · user",
					"/tmp/mcp.json",
					"connected",
					Some(true),
					true,
				),
				item("offline", "mcp", "Off · user", "/tmp/mcp.json", "disabled", Some(false), true),
				item(
					"repo-tools",
					"plugin",
					"Agent Plugins · project",
					"/tmp/plugin/index.ts",
					"active",
					None,
					false,
				),
				item(
					"humanizer",
					"skill",
					"Writing · user",
					"/tmp/skills/humanizer/SKILL.md",
					"active",
					None,
					false,
				),
			],
			config_path: "/tmp/mcp.json".to_owned(),
			error:       String::new(),
		}
	}

	fn state(page: Page) -> State {
		let mut state = State::default();
		state.extensions.open = true;
		state.extensions.request_id = "r1".to_owned();
		state.extensions.page = page;
		apply(&mut state.extensions, data());
		state
	}

	fn narrow_view(s: &State, _: &mut Cx<State>) -> El {
		let kit = rune_theme_opencode::kit(true);
		let mut layer = Vec::new();
		mount(s, kit, 720.0, 620.0, &mut layer);
		rune_kit::root(
			col()
				.key("extensions-test-root")
				.w_full()
				.h_full()
				.fill(kit.c.bg_deep)
				.child(button(s, kit)),
			layer,
		)
	}

	fn wide_view(s: &State, _: &mut Cx<State>) -> El {
		let kit = rune_theme_opencode::kit(true);
		let mut layer = Vec::new();
		mount(s, kit, 1120.0, 720.0, &mut layer);
		rune_kit::root(
			col()
				.key("extensions-test-root")
				.w_full()
				.h_full()
				.fill(kit.c.bg_deep)
				.child(button(s, kit)),
			layer,
		)
	}

	#[test]
	fn request_ids_stay_monotonic_across_refresh_toggle_and_reset() {
		let mut menu = Menu::default();
		let opened = menu.prepare();
		let refreshed = menu.next_request();
		let toggled = menu.next_request();
		menu.reset();
		let reopened = menu.prepare();
		let sequence: Vec<u64> = [opened, refreshed, toggled, reopened]
			.iter()
			.map(|id| id.strip_prefix("extensions-").unwrap().parse().unwrap())
			.collect();
		assert_eq!(sequence, [1, 2, 3, 4]);
	}

	#[test]
	fn opening_is_an_explicit_press_and_stale_answers_are_ignored() {
		let mut rt = Runtime::new(State::default(), narrow_view, (720.0, 620.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(!rt.state.extensions.is_open());
		let (x, y) = rt.find(BUTTON).expect("extensions trigger");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.extensions.is_open());
		assert!(rt.find(GROUP_MCP).is_some());
		assert_eq!(rt.state.extensions.request_id, "extensions-1");

		let mut current = data();
		current.request_id = rt.state.extensions.request_id.clone();
		apply(&mut rt.state.extensions, current);
		assert_eq!(rt.state.extensions.count(Page::Mcp), 2);
		apply(&mut rt.state.extensions, DesktopExtensions {
			request_id:  "older".to_owned(),
			rows:        Vec::new(),
			config_path: String::new(),
			error:       "stale".to_owned(),
		});
		assert_eq!(rt.state.extensions.count(Page::Mcp), 2);
	}

	#[test]
	fn narrow_mcp_page_drills_in_and_escape_backs_out_before_closing() {
		let mut rt = Runtime::new(state(Page::Mcp), narrow_view, (720.0, 620.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(rt.find(BACK).is_some());
		assert!(rt.find(GROUP_MCP).is_none());
		let (x, y) = rt.find(BACK).expect("back");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert_eq!(rt.state.extensions.page, Page::Root);
		assert!(rt.find(GROUP_MCP).is_some());

		rt.update(|s, _| s.extensions.page = Page::Mcp);
		rt.invalidate();
		rt.frame(0.0);
		rt.key(rune::KeyEvent { key: Key::Escape, mods: Mods::default() });
		rt.frame(0.0);
		assert_eq!(rt.state.extensions.page, Page::Root);
		assert!(rt.state.extensions.is_open());
		rt.key(rune::KeyEvent { key: Key::Escape, mods: Mods::default() });
		rt.frame(0.0);
		assert!(!rt.state.extensions.is_open());
	}

	#[test]
	fn wide_group_submenus_open_side_by_side_and_a_toggle_is_pending() {
		let mut rt = Runtime::new(state(Page::Root), wide_view, (1120.0, 720.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(rt.find(GROUP_MCP).is_some());
		assert!(rt.find(&action_key(Page::Mcp, 0)).is_none());
		let (x, y) = rt.find(GROUP_MCP).expect("MCP group");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert_eq!(rt.state.extensions.page, Page::Mcp);
		assert!(rt.find(GROUP_MCP).is_some());
		assert!(rt.find(&action_key(Page::Mcp, 0)).is_some());

		let (x, y) = rt.find(&action_key(Page::Mcp, 0)).expect("alpha toggle");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert_eq!(rt.state.extensions.pending.as_deref(), Some("alpha"));
		assert!(rt.state.extensions.is_open());
	}

	#[test]
	fn selecting_a_skill_preserves_the_draft_and_replaces_only_a_previous_leading_skill() {
		for (draft, selection, expected) in [
			("Fix café formatting", (4, 9), "/skill:humanizer Fix café formatting"),
			("  /skill:other Fix café formatting", (0, 0), "  /skill:humanizer Fix café formatting"),
		] {
			let mut state = state(Page::Skills);
			state.composer.replace_text(draft);
			state.composer.set_selection(selection.0, selection.1);
			let mut rt = Runtime::new(state, wide_view, (1120.0, 720.0), Env::new(true, 1.0));
			rt.frame(0.0);
			rt.frame(0.0);
			let (x, y) = rt.find(&action_key(Page::Skills, 0)).expect("skill insert");
			rt.pointer_down(x, y);
			rt.pointer_up(x, y);
			rt.frame(0.0);
			assert_eq!(rt.state.composer.text, expected);
			assert!(!rt.state.extensions.is_open());
		}
	}

	#[test]
	fn a_disabled_skill_lists_its_source_without_a_dead_insert_action() {
		let mut state = State::default();
		state.extensions.open = true;
		state.extensions.request_id = "r1".to_owned();
		state.extensions.page = Page::Skills;
		let mut rows = data();
		rows.rows[3].state = "disabled".to_owned();
		apply(&mut state.extensions, rows);
		let mut rt = Runtime::new(state, wide_view, (1120.0, 720.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.frame(0.0);
		assert!(rt.find(&action_key(Page::Skills, 0)).is_none());
		assert!(rt.find(&copy_key(Page::Skills, 0)).is_some());
	}

	#[test]
	fn copying_a_plugin_source_keeps_the_menu_open_for_the_next_action() {
		let mut rt =
			Runtime::new(state(Page::Plugins), wide_view, (1120.0, 720.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.frame(0.0);
		let (x, y) = rt
			.find(&action_key(Page::Plugins, 0))
			.expect("plugin source");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.extensions.is_open());
		assert_eq!(rt.state.extensions.notice.as_deref(), Some("Copied plugin source path"));
	}
}
