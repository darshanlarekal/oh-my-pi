//! The in-app browser pane.
//!
//! The worker owns Chromium and CDP; the window only draws the latest frame the
//! controller decoded and forwards the gestures a real page needs. A frame is
//! accepted only while its tab is the active one, and only while the pane is
//! open, so a tab switch or a hidden pane can never paint another page's
//! pixels.

use rune::{
	Color, Current, Drag, El, Key, KeyEvent, Mods, Phase, Pixels, PointerButton, PointerEvent,
	ScrollSpec, TextEdit, Tx, WheelEvent, col, el, icon, row, spacer, text, text_input,
};
use rune_kit::{Kit, Switch};
use rune_theme_opencode::icons;

use super::{
	State, navigation,
	style::{UI, UI_MED},
	workspace,
};
use crate::{DesktopAnswer, DesktopBrowser, DesktopBrowserTab};

/// The transcript toolbar trigger.
pub(super) const BUTTON: &str = "browser-toggle";
/// The page surface; keystrokes and pointer presses focus it.
pub(super) const VIEWPORT: &str = "browser-viewport";
/// The editable address field.
pub(super) const ADDRESS: &str = "browser-address";
const PANE: &str = "browser-pane";
const HEADER_H: f32 = 40.0;
const TAB_H: f32 = 30.0;
const TOOL_H: f32 = 34.0;
const ACTION: f32 = 26.0;

/// Everything the preview needs that the worker snapshot does not carry. Open
/// state, the address draft and the latest decoded frame live here so a
/// snapshot never has to carry an image or overwrite what the user is typing.
pub(super) struct Panel {
	open:            bool,
	state:           String,
	error:           String,
	tabs:            Vec<DesktopBrowserTab>,
	active_id:       String,
	recent:          Vec<DesktopBrowserTab>,
	loading:         bool,
	can_back:        bool,
	can_forward:     bool,
	tool_enabled:    bool,
	open_links:      bool,
	agent_reference: String,
	address:         TextEdit,
	address_dirty:   bool,
	viewport:        (u32, u32),
	pixels:          Pixels,
	frame_tab:       String,
	confirm_clear:   bool,
}

impl Default for Panel {
	fn default() -> Self {
		Panel {
			open:            false,
			state:           "idle".to_owned(),
			error:           String::new(),
			tabs:            Vec::new(),
			active_id:       String::new(),
			recent:          Vec::new(),
			loading:         false,
			can_back:        false,
			can_forward:     false,
			tool_enabled:    false,
			open_links:      false,
			agent_reference: String::new(),
			address:         TextEdit::new(""),
			address_dirty:   false,
			viewport:        (0, 0),
			pixels:          Pixels::new(),
			frame_tab:       String::new(),
			confirm_clear:   false,
		}
	}
}

impl Panel {
	fn active_tab(&self) -> Option<&DesktopBrowserTab> {
		self.tabs.iter().find(|tab| tab.id == self.active_id)
	}

	fn live(&self) -> bool {
		self.open && self.state == "ready" && !self.active_id.is_empty()
	}

	pub(super) fn is_open(&self) -> bool {
		self.open
	}

	pub(super) fn open_links(&self) -> bool {
		self.open_links
	}
}

/// Apply one metadata snapshot. Tabs and history survive a closed pane; the
/// address only follows the active page while the user is not editing it.
pub(super) fn apply(s: &mut State, browser: DesktopBrowser) {
	let active_changed;
	let starting;
	let stale_frame;
	let viewport;
	let open;
	{
		let pane = &mut s.browser;
		active_changed = pane.active_id != browser.active_id;
		starting = browser.state == "starting" && pane.state != "starting";
		stale_frame = pane.state == "ready" && browser.state != "ready";
		pane.state = browser.state;
		pane.error = browser.error;
		pane.tabs = browser.tabs;
		pane.active_id = browser.active_id;
		pane.recent = browser.recent;
		pane.loading = browser.loading;
		pane.can_back = browser.can_back;
		pane.can_forward = browser.can_forward;
		pane.tool_enabled = browser.tool_enabled;
		pane.open_links = browser.open_links;
		pane.agent_reference = browser.agent_reference;
		if active_changed {
			pane.address_dirty = false;
		}
		if !pane.address_dirty {
			sync_address(pane);
		}
		if starting || stale_frame {
			pane.frame_tab.clear();
			pane.pixels.set(0, 0, Vec::new());
		}
		viewport = pane.viewport;
		open = pane.open;
	}
	if starting && open && viewport.0 > 0 && viewport.1 > 0 {
		s.emit("browser-viewport", "", vec![
			DesktopAnswer { id: "width".to_owned(), value: viewport.0.to_string() },
			DesktopAnswer { id: "height".to_owned(), value: viewport.1.to_string() },
		]);
	}
}

/// Accept one decoded RGBA frame. `true` means the placeholder/ready layer
/// changed and the scene must rebuild; `false` is a steady frame or a frame for
/// a tab the user is no longer viewing, where the caller may use
/// [`Tx::live_only`] and let [`Pixels`] wake the visible surface itself.
pub(super) fn apply_frame(
	s: &mut State,
	tab_id: &str,
	width: u32,
	height: u32,
	pixels: Vec<u8>,
) -> bool {
	let pane = &mut s.browser;
	if !pane.open
		|| !matches!(pane.state.as_str(), "starting" | "ready")
		|| tab_id.is_empty()
		|| pane.active_id != tab_id
	{
		return false;
	}
	let expected = (width as usize)
		.checked_mul(height as usize)
		.and_then(|count| count.checked_mul(4));
	if width == 0 || height == 0 || expected != Some(pixels.len()) {
		return false;
	}
	let first = pane.frame_tab != tab_id;
	pane.pixels.set(width, height, pixels);
	pane.frame_tab = tab_id.to_owned();
	first
}

/// Hide the pane without moving focus. Idempotent; a second call does not send
/// another `browser-hide`.
pub(super) fn hide(s: &mut State) {
	if !s.browser.open {
		return;
	}
	let pane = &mut s.browser;
	pane.open = false;
	pane.viewport = (0, 0);
	pane.frame_tab.clear();
	pane.pixels.set(0, 0, Vec::new());
	s.emit("browser-hide", "", Vec::new());
}

pub(super) fn toggle(s: &mut State, tx: &mut Tx) {
	if s.closing || s.switching {
		return;
	}
	if s.browser.open {
		close(s, tx);
	} else {
		open(s, tx);
	}
}

pub(super) fn open(s: &mut State, tx: &mut Tx) {
	if ensure_open(s) {
		tx.focus_when_shown(VIEWPORT, tx.by_keys());
	}
}

/// Close the pane and, when the keyboard focus was inside it, hand focus back
/// to the composer. The worker keeps the tabs and history.
pub(super) fn close(s: &mut State, tx: &mut Tx) {
	let inside = tx.focus_within(PANE);
	hide(s);
	s.browser.address_dirty = false;
	sync_address(&mut s.browser);
	if inside {
		tx.focus_when_shown("composer", tx.by_keys());
	}
}

/// A Markdown link. With the preference on, an http(s) destination opens in
/// this pane and reveals it; every other scheme keeps the platform handler.
pub(super) fn open_link(s: &mut State, url: &str, tx: &mut Tx) {
	if s.browser.open_links && is_web_url(url) {
		if ensure_open(s) {
			s.emit("browser-navigate", url.to_owned(), Vec::new());
			tx.focus_when_shown(VIEWPORT, tx.by_keys());
			return;
		}
	}
	let _ = tx.open_url(url);
}

/// The compact toolbar trigger beside the other session panels.
pub(super) fn button(s: &State, kit: &Kit) -> El {
	let open = s.browser.open;
	let help = if open {
		"Hide browser  Ctrl+Shift+B"
	} else {
		"Open browser  Ctrl+Shift+B"
	};
	let item = navigation::button(kit, BUTTON)
		.size(28.0, 28.0)
		.center()
		.label_static("Browser")
		.help(help)
		.on_press_tx(toggle)
		.child(
			icon(&icons::GLOBE, 16.0)
				.color(if open {
					kit.c.text_base
				} else {
					kit.c.icon_muted
				})
				.a11y_hidden(),
		);
	if open {
		item.fill(kit.c.layer_01).current(Current::Page)
	} else {
		item
	}
}

/// The side pane. `panel_width` is the width the workbench gave it; the
/// viewport height comes from layout and is reported to the worker.
pub(super) fn view(s: &State, kit: &Kit, panel_width: f32) -> Option<El> {
	let pane = &s.browser;
	if !pane.open {
		return None;
	}
	let pad = if panel_width < 360.0 { 8.0 } else { 10.0 };
	let mut body = col()
		.key(PANE)
		.role("region")
		.label_static("Browser")
		.w_full()
		.h_full()
		.grow(1.0)
		.min_w(0.0)
		.min_h(0.0)
		.fill(kit.c.bg_base)
		.child(header(s, kit, pad))
		.child(tabs(s, kit, pad))
		.child(toolbar(s, kit, pad));
	let inline_error =
		(pane.state == "ready" && !pane.error.trim().is_empty()).then(|| pane.error.as_str());
	if let Some(error) = inline_error {
		body = body.child(
			text(error)
				.key("browser-inline-error")
				.role("alert")
				.font(UI)
				.color(kit.c.danger.fg)
				.w_full()
				.wrap()
				.px(pad)
				.pb(4.0),
		);
	}
	body = body.child(stage(s, kit, pad));
	Some(body)
}

fn header(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.browser;
	let (label, tone) = state_tone(pane, kit);
	row()
		.key("browser-header")
		.w_full()
		.h(HEADER_H)
		.px(pad)
		.gap(8.0)
		.center_y()
		.child(
			icon(&icons::GLOBE, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(text("Browser").font(UI_MED).color(kit.c.text_base))
		.child(el().size(6.0, 6.0).radius(3.0).fill(tone).a11y_hidden())
		.child(
			text(label)
				.key("browser-state")
				.role("status")
				.font(UI)
				.color(kit.c.text_muted)
				.min_w(0.0)
				.shrink()
				.truncate(),
		)
		.child(spacer())
		.children((!pane.agent_reference.is_empty()).then(|| {
			let reference = pane.agent_reference.clone();
			navigation::button(kit, "browser-agent-reference")
				.size(24.0, 24.0)
				.center()
				.label_static("Copy agent attach target")
				.help("Copy the target the agent can attach to")
				.on_press_tx(move |_: &mut State, tx: &mut Tx| tx.copy(reference.clone()))
				.child(
					icon(&icons::LINK, 14.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
		}))
		.child(
			navigation::button(kit, "browser-close")
				.size(24.0, 24.0)
				.center()
				.label_static("Close browser")
				.help("Close browser")
				.on_press_tx(close)
				.child(
					icon(&icons::CLOSE, 14.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				),
		)
}

fn tabs(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.browser;
	let mut strip = row()
		.key("browser-tablist")
		.role("tablist")
		.label_static("Browser tabs")
		.grow(1.0)
		.shrink()
		.min_w(0.0)
		.h(TAB_H)
		.scroll_x();
	for tab in &pane.tabs {
		strip = strip.child(tab_item(s, kit, tab));
	}
	row()
		.w_full()
		.h(TAB_H)
		.px(pad)
		.gap(2.0)
		.center_y()
		.child(strip)
		.child(
			navigation::button(kit, "browser-new-tab")
				.size(24.0, 24.0)
				.center()
				.label_static("New tab")
				.help("New tab")
				.on_press_tx(new_tab)
				.child(
					icon(&icons::PLUS, 14.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				),
		)
}

fn tab_item(s: &State, kit: &Kit, tab: &DesktopBrowserTab) -> El {
	let active = tab.id == s.browser.active_id;
	let label = tab_label(tab).to_owned();
	let url = tab.url.clone();
	let help = if url.is_empty() {
		label.clone()
	} else {
		format!("{label}\n{url}")
	};
	let select = tab.id.clone();
	let close_id = tab.id.clone();
	let close_button_id = tab.id.clone();
	let mut item = navigation::button(kit, format!("browser-tab:{}", tab.id))
		.role("tab")
		.checked(active)
		.h(24.0)
		.min_w(88.0)
		.max_w(180.0)
		.px(7.0)
		.gap(4.0)
		.label(label.clone())
		.help(help)
		.on_press_tx(move |s: &mut State, tx| select_tab(s, tx, &select))
		.on_middle_press(move |s: &mut State, tx| close_tab(s, tx, &close_id))
		.child(
			text(label)
				.font(UI)
				.color(if active {
					kit.c.text_base
				} else {
					kit.c.text_muted
				})
				.min_w(0.0)
				.shrink()
				.truncate()
				.a11y_hidden(),
		)
		.child(
			navigation::button(kit, format!("browser-tab-close:{}", tab.id))
				.size(16.0, 16.0)
				.center()
				.label_static("Close tab")
				.help("Close tab")
				.on_press_tx(move |s: &mut State, tx| {
					close_tab(s, tx, &close_button_id);
				})
				.child(
					icon(&icons::CLOSE, 11.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				),
		);
	if active {
		item = item.fill(kit.c.layer_02).current(Current::Page);
	}
	item
}

fn toolbar(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.browser;
	let live = pane.state == "ready";
	let mut bar = row()
		.key("browser-toolbar")
		.w_full()
		.h(TOOL_H)
		.px(pad)
		.gap(2.0)
		.center_y()
		.child(
			icon_button(kit, "browser-back", "Back", &icons::ARROW_LEFT, pane.can_back)
				.on_press_tx(|s: &mut State, _| emit(s, "browser-back")),
		)
		.child(
			icon_button(kit, "browser-forward", "Forward", &icons::ARROW_RIGHT, pane.can_forward)
				.on_press_tx(|s: &mut State, _| emit(s, "browser-forward")),
		)
		.children(if pane.loading || pane.state == "starting" {
			Some(
				icon_button(kit, "browser-stop", "Stop loading", &icons::STOP, true)
					.on_press_tx(|s: &mut State, _| emit(s, "browser-stop")),
			)
		} else {
			Some(
				icon_button(kit, "browser-reload", "Reload", &icons::REFRESH, live)
					.on_press_tx(|s: &mut State, _| emit(s, "browser-reload")),
			)
		});
	let field = text_input(&pane.address, UI)
		.key(ADDRESS)
		.single_line()
		.label_static("Address")
		.grow(1.0)
		.shrink()
		.min_w(0.0)
		.h(24.0)
		.color(kit.c.text_base)
		.placeholder("Enter a URL", kit.c.text_faint)
		.caret(kit.c.text_base, kit.selection())
		.on_edit(|s: &mut State| &mut s.browser.address)
		.on_input_change(|s: &mut State, _| {
			s.browser.address_dirty = true;
		})
		.on_submit(submit)
		.on_focus_change(|s: &mut State, focused, _| {
			if !focused {
				restore_address(s);
			}
		});
	bar = bar.child(
		row()
			.w_full()
			.grow(1.0)
			.min_w(0.0)
			.h(24.0)
			.px(7.0)
			.radius(kit.radius.md)
			.fill(kit.c.layer_01)
			.border(
				1.0,
				if pane.error.is_empty() || pane.state != "ready" {
					kit.c.border_muted
				} else {
					kit.c.danger.fg
				},
			)
			.focus_within_ring(1.0, -1.0, kit.c.border_focus)
			.child(field),
	);
	bar
}

fn icon_button(
	kit: &Kit,
	key: &'static str,
	label: &'static str,
	glyph: &'static rune::Icon,
	enabled: bool,
) -> El {
	navigation::button(kit, key)
		.size(ACTION, ACTION)
		.center()
		.label_static(label)
		.help(label)
		.disabled(!enabled)
		.opacity(if enabled { 1.0 } else { 0.42 })
		.child(icon(glyph, 14.0).color(kit.c.icon_muted).a11y_hidden())
}

fn stage(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.browser;
	let active = pane.active_tab();
	let ready = pane.state == "ready";
	let frame = ready && active.is_some() && (pane.frame_tab == pane.active_id);
	col()
		.key("browser-stage")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.on_layout_tx(measure)
		.child(if frame {
			surface(s, kit)
		} else {
			empty(s, kit, pad)
		})
}

fn surface(s: &State, kit: &Kit) -> El {
	let pane = &s.browser;
	el()
		.key(VIEWPORT)
		.role("document")
		.label_static("Web page")
		.w_full()
		.grow(1.0)
		.min_w(0.0)
		.min_h(0.0)
		.clip_soft(kit.radius.md)
		.fill(kit.c.bg_base)
		.focusable(true)
		.focus_ring(2.0, -2.0, kit.c.border_focus)
		.on_key(viewport_key)
		.on_pointer_move_local(pointer_move)
		.on_drag(pointer_drag)
		.on_secondary_press_local(secondary_press)
		.on_wheel(wheel)
		.on_any_press(any_press)
		.child(el().w_full().h_full().pixels(&pane.pixels))
}

fn empty(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.browser;
	let (title, detail, tone) = match pane.state.as_str() {
		"error" => (
			"Browser unavailable".to_owned(),
			if pane.error.trim().is_empty() {
				"The preview could not start. Check that Chromium is available.".to_owned()
			} else {
				pane.error.clone()
			},
			kit.c.danger.fg,
		),
		"starting" => (
			"Starting browser…".to_owned(),
			"The preview opens in its own isolated profile.".to_owned(),
			kit.c.info.fg,
		),
		"idle" => (
			"Browser is off".to_owned(),
			"Start the preview to open a page.".to_owned(),
			kit.c.text_faint,
		),
		"ready" if pane.active_tab().is_none() => (
			"New tab".to_owned(),
			"Enter an address above or open a recent page.".to_owned(),
			kit.c.text_faint,
		),
		"ready" if pane.loading => (
			"Loading…".to_owned(),
			pane
				.active_tab()
				.map(|tab| display_url(tab))
				.unwrap_or_default(),
			kit.c.info.fg,
		),
		"ready" => (
			"Waiting for the page…".to_owned(),
			pane
				.active_tab()
				.map(|tab| display_url(tab))
				.unwrap_or_default(),
			kit.c.text_faint,
		),
		_ => (
			"Browser is off".to_owned(),
			"Start the preview to open a page.".to_owned(),
			kit.c.text_faint,
		),
	};
	let mut content = col()
		.w_full()
		.max_w(460.0)
		.items_center()
		.gap(8.0)
		.child(icon(&icons::GLOBE, 26.0).color(tone).a11y_hidden())
		.child(
			text(title)
				.role("heading")
				.font(UI_MED)
				.color(kit.c.text_base),
		)
		.child(
			text(detail)
				.font(UI)
				.color(kit.c.text_muted)
				.wrap()
				.min_w(0.0)
				.selectable(true),
		);
	content = content.children(empty_actions(s, kit));
	if let Some(recent) = recent_list(s, kit) {
		content = content.child(recent);
	}
	col()
		.key("browser-empty")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.px(pad)
		.scroll(ScrollSpec::default())
		.child(col().w_full().items_center().py(20.0).child(content))
}

fn empty_actions(s: &State, kit: &Kit) -> Option<El> {
	let pane = &s.browser;
	let items: Vec<El> = match pane.state.as_str() {
		"error" | "idle" => {
			vec![action(kit, "browser-retry", "Start browser", &icons::REFRESH, |s: &mut State, _| {
				start(s)
			})]
		},
		"ready" if pane.active_tab().is_none() => {
			vec![action(kit, "browser-empty-new-tab", "New tab", &icons::PLUS, |s: &mut State, tx| {
				new_tab(s, tx)
			})]
		},
		"ready" if pane.loading => {
			vec![action(kit, "browser-empty-stop", "Stop", &icons::STOP, |s: &mut State, _| {
				emit(s, "browser-stop")
			})]
		},
		"ready" => {
			vec![action(kit, "browser-empty-reload", "Reload", &icons::REFRESH, |s: &mut State, _| {
				emit(s, "browser-reload")
			})]
		},
		_ => Vec::new(),
	};
	(!items.is_empty()).then(|| row().gap(6.0).center_y().children(items))
}

fn action(
	kit: &Kit,
	key: &'static str,
	label: &'static str,
	glyph: &'static rune::Icon,
	run: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
	navigation::button(kit, key)
		.h(28.0)
		.px(10.0)
		.gap(6.0)
		.label_static(label)
		.help(label)
		.on_press_tx(run)
		.child(icon(glyph, 14.0).color(kit.c.icon_muted).a11y_hidden())
		.child(text(label).font(UI).color(kit.c.text_muted))
}

fn recent_list(s: &State, kit: &Kit) -> Option<El> {
	let pane = &s.browser;
	if pane.recent.is_empty() {
		return None;
	}
	let mut list = col()
		.key("browser-recent")
		.w_full()
		.gap(2.0)
		.pt(10.0)
		.child(text("Recent").font(UI_MED).color(kit.c.text_muted));
	for tab in pane.recent.iter().take(6) {
		let url = tab.url.clone();
		let label = tab_label(tab).to_owned();
		let host = host_label(&tab.url).to_owned();
		let help = if tab.url.is_empty() {
			label.clone()
		} else {
			format!("{label}\n{}", tab.url)
		};
		let key = format!("browser-recent:{}", tab.id);
		list = list.child(
			navigation::button(kit, key)
				.w_full()
				.h(34.0)
				.px(7.0)
				.gap(8.0)
				.label(help.clone())
				.help(help)
				.on_press_tx(move |s: &mut State, tx| reveal(s, tx, &url))
				.child(
					icon(&icons::LINK, 14.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(
					col()
						.grow(1.0)
						.shrink()
						.min_w(0.0)
						.child(
							text(label)
								.font(UI)
								.color(kit.c.text_base)
								.min_w(0.0)
								.truncate(),
						)
						.child(
							text(host)
								.font(UI)
								.color(kit.c.text_faint)
								.min_w(0.0)
								.truncate(),
						),
				),
		);
	}
	Some(list)
}

fn ensure_open(s: &mut State) -> bool {
	if !can_open(s) {
		return false;
	}
	s.context_panel.hide();
	s.side_questions.hide();
	s.find.visible = false;
	workspace::hide(s);
	let show = {
		let pane = &mut s.browser;
		if !pane.open {
			pane.open = true;
			pane.viewport = (0, 0);
			pane.frame_tab.clear();
			pane.pixels.set(0, 0, Vec::new());
			true
		} else if matches!(pane.state.as_str(), "idle" | "error") {
			pane.frame_tab.clear();
			pane.pixels.set(0, 0, Vec::new());
			true
		} else {
			false
		}
	};
	if show {
		s.emit("browser-show", "", Vec::new());
	}
	true
}

fn can_open(s: &State) -> bool {
	!s.closing
		&& !s.switching
		&& !s.navigation.home
		&& s.settings.is_none()
		&& s.dialog.is_none()
		&& s.picker.is_none()
		&& s.palette.is_none()
		&& s.navigation.overlay.is_none()
}

fn start(s: &mut State) {
	let _ = ensure_open(s);
}

fn reveal(s: &mut State, tx: &mut Tx, url: &str) {
	if ensure_open(s) {
		s.emit("browser-navigate", url.to_owned(), Vec::new());
		tx.focus_when_shown(VIEWPORT, tx.by_keys());
	}
}

fn new_tab(s: &mut State, tx: &mut Tx) {
	if !s.browser.open {
		return;
	}
	s.emit("browser-new-tab", "", Vec::new());
	s.browser.address_dirty = false;
	s.browser.address.replace_text("");
	tx.focus_when_shown(ADDRESS, tx.by_keys());
}

fn select_tab(s: &mut State, _tx: &mut Tx, id: &str) {
	if !s.browser.open || id.is_empty() {
		return;
	}
	let url = s
		.browser
		.tabs
		.iter()
		.find(|tab| tab.id == id)
		.map(|tab| tab.url.clone())
		.unwrap_or_default();
	s.browser.address_dirty = false;
	if s.browser.address.text != url {
		s.browser.address.replace_text(url);
	}
	s.emit("browser-select-tab", id.to_owned(), Vec::new());
}

fn close_tab(s: &mut State, _tx: &mut Tx, id: &str) {
	if !s.browser.open || id.is_empty() {
		return;
	}
	s.emit("browser-close-tab", id.to_owned(), Vec::new());
}

fn submit(s: &mut State, _tx: &mut Tx) {
	let address = s.browser.address.text.clone();
	s.browser.address_dirty = false;
	if ensure_open(s) {
		s.emit("browser-navigate", address, Vec::new());
	}
}

fn restore_address(s: &mut State) {
	s.browser.address_dirty = false;
	sync_address(&mut s.browser);
}

fn sync_address(pane: &mut Panel) {
	let url = pane
		.active_tab()
		.map(|tab| tab.url.clone())
		.unwrap_or_default();
	if pane.address.text != url {
		pane.address.replace_text(url);
	}
}

fn emit(s: &State, kind: &'static str) {
	if s.browser.open {
		s.emit(kind, "", Vec::new());
	}
}

fn state_tone(pane: &Panel, kit: &Kit) -> (&'static str, Color) {
	match pane.state.as_str() {
		"error" => ("Unavailable", kit.c.danger.fg),
		"starting" => ("Starting", kit.c.info.fg),
		"ready" if pane.loading => ("Loading", kit.c.info.fg),
		"ready" if pane.active_tab().is_none() => ("Idle", kit.c.text_faint),
		"ready" => ("Ready", kit.c.success.fg),
		_ => ("Off", kit.c.text_faint),
	}
}

fn tab_label(tab: &DesktopBrowserTab) -> &str {
	if !tab.title.trim().is_empty() {
		return tab.title.trim();
	}
	let host = host_label(&tab.url);
	if !host.is_empty() {
		return host;
	}
	"New tab"
}

fn host_label(url: &str) -> &str {
	let mut rest = url.trim();
	if let Some((_, tail)) = rest.split_once("://") {
		rest = tail;
	}
	let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
	let mut host = &rest[..end];
	if let Some((_, tail)) = host.split_once('@') {
		host = tail;
	}
	if let Some(stripped) = host.strip_prefix("www.") {
		host = stripped;
	}
	host
}

fn display_url(tab: &DesktopBrowserTab) -> String {
	if tab.url.is_empty() {
		"New tab".to_owned()
	} else {
		tab.url.clone()
	}
}

fn is_web_url(url: &str) -> bool {
	let lower = url.trim().to_ascii_lowercase();
	let rest = lower
		.strip_prefix("http://")
		.or_else(|| lower.strip_prefix("https://"));
	rest.is_some_and(|tail| !tail.is_empty() && !tail.starts_with('/'))
}

fn measure(s: &mut State, [_, _, width, height]: [f32; 4], tx: &mut Tx) {
	if !s.browser.open || !width.is_finite() || !height.is_finite() {
		return;
	}
	let width = width.max(0.0).round() as u32;
	let height = height.max(0.0).round() as u32;
	if width == 0 || height == 0 || s.browser.viewport == (width, height) {
		return;
	}
	s.browser.viewport = (width, height);
	s.emit("browser-viewport", "", vec![
		DesktopAnswer { id: "width".to_owned(), value: width.to_string() },
		DesktopAnswer { id: "height".to_owned(), value: height.to_string() },
	]);
	tx.live_only();
}

fn pointer_move(s: &mut State, event: PointerEvent, tx: &mut Tx) {
	if !s.browser.live() || event.pressing {
		return;
	}
	send_pointer(s, "move", None, event.x, event.y, event.w, event.h, cdp_mods(tx.mods()));
	tx.live_only();
}

fn pointer_drag(s: &mut State, drag: &mut Drag, tx: &mut Tx) {
	if !s.browser.live() {
		return;
	}
	let kind = match drag.phase {
		Phase::Down => {
			tx.focus(VIEWPORT, false);
			"down"
		},
		Phase::Move => "move",
		Phase::Up => "up",
	};
	send_pointer(s, kind, Some("left"), drag.x, drag.y, drag.w, drag.h, cdp_mods(tx.mods()));
	if drag.phase == Phase::Move {
		tx.live_only();
	}
}

fn secondary_press(s: &mut State, event: PointerEvent, tx: &mut Tx) {
	if !s.browser.live() {
		return;
	}
	tx.focus(VIEWPORT, false);
	send_pointer(s, "click", Some("right"), event.x, event.y, event.w, event.h, cdp_mods(tx.mods()));
}

fn any_press(s: &mut State, button: PointerButton, event: PointerEvent, tx: &mut Tx) {
	if !s.browser.live() {
		return;
	}
	match button {
		PointerButton::Primary | PointerButton::Secondary => return,
		PointerButton::Middle => {
			tx.focus(VIEWPORT, false);
			send_pointer(
				s,
				"click",
				Some("middle"),
				event.x,
				event.y,
				event.w,
				event.h,
				cdp_mods(tx.mods()),
			);
		},
		PointerButton::Back => emit(s, "browser-back"),
		PointerButton::Forward => emit(s, "browser-forward"),
		_ => {},
	}
}

fn wheel(s: &mut State, event: WheelEvent, tx: &mut Tx) -> bool {
	if !s.browser.live() {
		return false;
	}
	let (width, height) = s.browser.viewport;
	send_input(s, "wheel", vec![
		("x".to_owned(), coord(event.x, width as f32)),
		("y".to_owned(), coord(event.y, height as f32)),
		("deltaX".to_owned(), format!("{:.2}", -event.dx)),
		("deltaY".to_owned(), format!("{:.2}", -event.dy)),
		("modifiers".to_owned(), cdp_mods(event.mods).to_string()),
	]);
	tx.live_only();
	true
}

fn viewport_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	if event.key == Key::Escape {
		// The window route closes the open pane; leave Escape unclaimed here.
		return false;
	}
	if is_primary(event)
		&& matches!(&event.key, Key::Command(value) if value.eq_ignore_ascii_case(&'l'))
	{
		tx.focus_when_shown(ADDRESS, tx.by_keys());
		return true;
	}
	if reserved(event) {
		return false;
	}
	if !s.browser.live() {
		return false;
	}
	match &event.key {
		Key::BrowserBack => {
			emit(s, "browser-back");
			return true;
		},
		Key::BrowserForward => {
			emit(s, "browser-forward");
			return true;
		},
		Key::Text(value) if value.is_empty() => return false,
		Key::Text(value) if is_shortcut(event) => {
			send_key(s, value.as_str(), None, event);
			return true;
		},
		Key::Text(value) => {
			send_input(s, "text", vec![
				("text".to_owned(), value.clone()),
				("modifiers".to_owned(), cdp_mods(event.mods).to_string()),
			]);
			return true;
		},
		Key::Command(value) => {
			send_key(s, &value.to_string(), None, event);
			return true;
		},
		_ => {},
	}
	if let Some(name) = key_name(&event.key) {
		send_key(s, &name, None, event);
		return true;
	}
	false
}

fn reserved(event: &KeyEvent) -> bool {
	if !is_primary(event) {
		return false;
	}
	match &event.key {
		Key::Command(value) if value.eq_ignore_ascii_case(&'b') => event.mods.shift,
		Key::Text(value) if value.eq_ignore_ascii_case("b") => event.mods.shift,
		Key::Command(value) if matches!(value.to_ascii_lowercase(), 'w' | 'q' | ',') => true,
		_ => false,
	}
}

fn is_primary(event: &KeyEvent) -> bool {
	event.mods.cmd || event.mods.ctrl
}

fn is_shortcut(event: &KeyEvent) -> bool {
	if event.mods.cmd {
		return true;
	}
	// Ctrl+Alt is AltGr on Windows and Linux; it types a character.
	event.mods.ctrl && !(event.mods.alt && !cfg!(target_os = "macos"))
}

fn key_name(key: &Key) -> Option<String> {
	Some(match key {
		Key::Text(value) => value.chars().next()?.to_string(),
		Key::Command(value) => value.to_string(),
		Key::Enter => "Enter".to_owned(),
		Key::Backspace => "Backspace".to_owned(),
		Key::Delete => "Delete".to_owned(),
		Key::Left => "ArrowLeft".to_owned(),
		Key::Right => "ArrowRight".to_owned(),
		Key::Up => "ArrowUp".to_owned(),
		Key::Down => "ArrowDown".to_owned(),
		Key::Home => "Home".to_owned(),
		Key::End => "End".to_owned(),
		Key::PageUp => "PageUp".to_owned(),
		Key::PageDown => "PageDown".to_owned(),
		Key::Insert => "Insert".to_owned(),
		Key::Tab => "Tab".to_owned(),
		Key::Function(number) => format!("F{number}"),
		Key::PrintScreen => "PrintScreen".to_owned(),
		Key::ScrollLock => "ScrollLock".to_owned(),
		Key::Pause => "Pause".to_owned(),
		Key::ContextMenu => "ContextMenu".to_owned(),
		_ => return None,
	})
}

fn send_key(s: &State, key: &str, text: Option<&str>, event: &KeyEvent) {
	let mut answers = vec![
		("key".to_owned(), key.to_owned()),
		("modifiers".to_owned(), cdp_mods(event.mods).to_string()),
	];
	if let Some(text) = text {
		answers.push(("text".to_owned(), text.to_owned()));
	}
	send_input(s, "key", answers);
}

fn send_pointer(
	s: &State,
	kind: &str,
	button: Option<&str>,
	x: f32,
	y: f32,
	width: f32,
	height: f32,
	modifiers: u32,
) {
	let mut answers = vec![("x".to_owned(), coord(x, width)), ("y".to_owned(), coord(y, height))];
	if let Some(button) = button {
		answers.push(("button".to_owned(), button.to_owned()));
	}
	answers.push(("modifiers".to_owned(), modifiers.to_string()));
	send_input(s, kind, answers);
}

fn send_input(s: &State, kind: &str, answers: Vec<(String, String)>) {
	let id = s.browser.active_id.clone();
	if id.is_empty() {
		return;
	}
	let mut values = Vec::with_capacity(answers.len() + 1);
	values.push(DesktopAnswer { id: "kind".to_owned(), value: kind.to_owned() });
	for (id, value) in answers {
		values.push(DesktopAnswer { id, value });
	}
	s.emit("browser-input", id, values);
}

fn coord(value: f32, extent: f32) -> String {
	let normalized = if extent.is_finite() && extent > 0.0 {
		(value / extent).clamp(0.0, 1.0)
	} else {
		0.0
	};
	format!("{normalized:.5}")
}

fn cdp_mods(mods: Mods) -> u32 {
	u32::from(mods.alt)
		| (u32::from(mods.ctrl) << 1)
		| (u32::from(mods.cmd) << 2)
		| (u32::from(mods.shift) << 3)
}

/// The Browser settings page. The settings shell supplies the page title; this
/// is the real state, the two durable preferences, recovery actions and the
/// preview's own recent history.
pub(super) fn settings(s: &State, kit: &Kit, stack: bool) -> El {
	let pane = &s.browser;
	let mut page = col()
		.key("settings-browser-page")
		.w_full()
		.min_w(0.0)
		.gap(16.0)
		.child(note(
			kit,
			"The preview runs an isolated Chromium profile inside OMP. It never attaches to your \
			 browser or reads its data.",
		));
	if !pane.error.trim().is_empty() {
		page = page.child(
			text(pane.error.as_str())
				.role("alert")
				.font(UI)
				.color(kit.c.danger.fg)
				.wrap(),
		);
	}
	page = page
		.child(section_heading(kit, "Preview"))
		.child(setting_list(kit, [
			status_row(s, kit),
			switch_row(
				kit,
				stack,
				"Browser tool",
				"Allow the agent to open and drive its own browser page.",
				"browser-tool-setting",
				pane.tool_enabled,
				"browser-tool",
			),
			switch_row(
				kit,
				stack,
				"Open links in the browser",
				"Open http and https links from assistant messages in the preview.",
				"browser-links-setting",
				pane.open_links,
				"browser-open-links",
			),
			action_row(s, kit, stack),
		]))
		.child(section_heading(kit, "Data"))
		.child(data_section(s, kit));
	if let Some(agent) = agent_section(s, kit) {
		page = page.child(section_heading(kit, "Agent")).child(agent);
	}
	if !pane.recent.is_empty() {
		page = page
			.child(section_heading(kit, "Recent"))
			.child(history(s, kit));
	}
	page
}

fn status_row(s: &State, kit: &Kit) -> El {
	let pane = &s.browser;
	let (label, tone) = state_tone(pane, kit);
	let tabs = pane.tabs.len();
	let detail = if tabs == 0 {
		"no pages open".to_owned()
	} else if tabs == 1 {
		"1 page open".to_owned()
	} else {
		format!("{tabs} pages open")
	};
	row()
		.key("setting-browser-status")
		.w_full()
		.py(14.0)
		.gap(16.0)
		.center_y()
		.child(
			col()
				.grow(1.0)
				.shrink()
				.min_w(0.0)
				.gap(4.0)
				.child(text("Status").font(UI_MED).color(kit.c.text_base))
				.child(note(kit, &detail)),
		)
		.child(
			row()
				.gap(6.0)
				.center_y()
				.child(el().size(6.0, 6.0).radius(3.0).fill(tone).a11y_hidden())
				.child(text(label).font(UI).color(kit.c.text_muted)),
		)
}

fn switch_row(
	kit: &Kit,
	stack: bool,
	label: &'static str,
	description: &'static str,
	key: &'static str,
	value: bool,
	kind: &'static str,
) -> El {
	let action = if value { "false" } else { "true" };
	let control = Switch::new(value)
		.label(label)
		.hide_label()
		.on_toggle(move |s: &mut State| s.emit(kind, action, Vec::new()))
		.build(kit)
		.help(format!("{label}: {}", if value { "on" } else { "off" }));
	setting_row(kit, stack, label, description, key, control)
}

fn setting_row(
	kit: &Kit,
	stack: bool,
	label: &'static str,
	description: &'static str,
	key: &'static str,
	control: El,
) -> El {
	let description = col()
		.grow(1.0)
		.shrink()
		.min_w(0.0)
		.gap(4.0)
		.child(text(label).font(UI_MED).color(kit.c.text_base))
		.child(note(kit, description));
	let row = if stack {
		col().items_start()
	} else {
		row().center_y()
	};
	row.key(format!("setting-{key}"))
		.w_full()
		.gap(if stack { 8.0 } else { 16.0 })
		.py(14.0)
		.child(description)
		.child(control)
}

fn action_row(s: &State, kit: &Kit, stack: bool) -> El {
	let pane = &s.browser;
	let mut actions = if stack {
		row().items_start()
	} else {
		row().center_y()
	};
	actions = actions
		.key("setting-browser-actions")
		.w_full()
		.gap(8.0)
		.py(14.0)
		.child(
			col()
				.grow(1.0)
				.shrink()
				.min_w(0.0)
				.gap(4.0)
				.child(text("Preview actions").font(UI_MED).color(kit.c.text_base))
				.child(note(kit, "Refresh status or stop the owned browser process.")),
		)
		.child(
			row()
				.gap(8.0)
				.flex_wrap()
				.child(
					navigation::button(kit, "browser-settings-refresh")
						.h(28.0)
						.px(9.0)
						.gap(6.0)
						.label_static("Refresh status")
						.help("Refresh browser settings without launching it")
						.on_press_tx(|s: &mut State, _| s.emit("browser-refresh", "", Vec::new()))
						.child(
							icon(&icons::REFRESH, 14.0)
								.color(kit.c.icon_muted)
								.a11y_hidden(),
						)
						.child(text("Refresh").font(UI).color(kit.c.text_muted)),
				)
				.child(
					navigation::button(kit, "browser-settings-stop")
						.h(28.0)
						.px(9.0)
						.gap(6.0)
						.label_static("Stop browser")
						.help("Stop the isolated browser process")
						.disabled(pane.state != "ready")
						.opacity(if pane.state == "ready" { 1.0 } else { 0.42 })
						.on_press_tx(|s: &mut State, _| s.emit_simple("browser-shutdown"))
						.child(
							icon(&icons::STOP, 14.0)
								.color(kit.c.icon_muted)
								.a11y_hidden(),
						)
						.child(text("Stop").font(UI).color(kit.c.text_muted)),
				),
		);
	actions
}

fn data_section(s: &State, kit: &Kit) -> El {
	let pane = &s.browser;
	let mut list = card(kit).px(16.0);
	if pane.confirm_clear {
		list = list
			.child(
				col()
					.w_full()
					.py(14.0)
					.gap(6.0)
					.child(
						text("Clear preview data?")
							.role("heading")
							.font(UI_MED)
							.color(kit.c.text_base),
					)
					.child(note(
						kit,
						"This deletes only the preview's isolated profile, cookies and history. It does \
						 not touch your browser.",
					)),
			)
			.child(
				row()
					.py(10.0)
					.gap(8.0)
					.flex_wrap()
					.child(
						navigation::button(kit, "browser-clear-cancel")
							.h(28.0)
							.px(10.0)
							.label_static("Cancel")
							.on_press_tx(|s: &mut State, _| {
								s.browser.confirm_clear = false;
							})
							.child(text("Cancel").font(UI).color(kit.c.text_muted)),
					)
					.child(
						navigation::button(kit, "browser-clear-confirm")
							.h(28.0)
							.px(10.0)
							.label_static("Clear preview data")
							.help("Delete the preview's isolated profile and history")
							.disabled(pane.state == "starting")
							.on_press_tx(|s: &mut State, _| {
								s.browser.confirm_clear = false;
								s.emit("browser-clear", "", vec![DesktopAnswer {
									id:    "confirmed".into(),
									value: "true".into(),
								}]);
							})
							.child(text("Clear data").font(UI_MED).color(kit.c.danger.fg)),
					),
			);
	} else {
		list = list
			.child(
				col()
					.w_full()
					.py(14.0)
					.gap(4.0)
					.child(text("Preview data").font(UI_MED).color(kit.c.text_base))
					.child(note(kit, "Cookies, cache and history live in the preview's own profile.")),
			)
			.child(
				row().py(10.0).flex_wrap().child(
					navigation::button(kit, "browser-clear")
						.h(28.0)
						.px(10.0)
						.label_static("Clear preview data…")
						.help("Clear the preview's isolated profile and history")
						.disabled(pane.state == "starting")
						.on_press_tx(|s: &mut State, _| {
							s.browser.confirm_clear = true;
						})
						.child(text("Clear data…").font(UI).color(kit.c.danger.fg)),
				),
			);
	}
	list
}

fn agent_section(s: &State, kit: &Kit) -> Option<El> {
	let reference = s.browser.agent_reference.trim();
	if reference.is_empty() {
		return None;
	}
	let value = reference.to_owned();
	Some(
		card(kit).px(16.0).child(
			col()
				.w_full()
				.py(14.0)
				.gap(6.0)
				.child(
					text("Agent attach target")
						.font(UI_MED)
						.color(kit.c.text_base),
				)
				.child(note(kit, "The exact target the agent can attach to. This page belongs to OMP."))
				.child(
					row()
						.w_full()
						.gap(8.0)
						.center_y()
						.child(
							text(reference.to_owned())
								.font(UI)
								.color(kit.c.text_muted)
								.grow(1.0)
								.shrink()
								.min_w(0.0)
								.selectable(true)
								.wrap(),
						)
						.child(
							navigation::button(kit, "browser-copy-agent")
								.h(26.0)
								.px(8.0)
								.gap(5.0)
								.label_static("Copy agent attach target")
								.on_press_tx(move |_: &mut State, tx: &mut Tx| tx.copy(value.clone()))
								.child(
									icon(&icons::COPY, 13.0)
										.color(kit.c.icon_muted)
										.a11y_hidden(),
								)
								.child(text("Copy").font(UI).color(kit.c.text_muted)),
						),
				),
		),
	)
}

fn history(s: &State, kit: &Kit) -> El {
	let mut list = card(kit).px(8.0);
	for (index, tab) in s.browser.recent.iter().take(8).enumerate() {
		if index > 0 {
			list = list.child(divider(kit));
		}
		let url = tab.url.clone();
		let label = tab_label(tab).to_owned();
		let host = host_label(&tab.url).to_owned();
		let help = if tab.url.is_empty() {
			label.clone()
		} else {
			format!("{label}\n{}", tab.url)
		};
		list = list.child(
			row()
				.key(format!("browser-history:{}", tab.id))
				.w_full()
				.gap(8.0)
				.py(8.0)
				.center_y()
				.child(
					icon(&icons::LINK, 14.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(
					col()
						.grow(1.0)
						.shrink()
						.min_w(0.0)
						.child(
							text(label)
								.font(UI)
								.color(kit.c.text_base)
								.min_w(0.0)
								.truncate(),
						)
						.child(
							text(host)
								.font(UI)
								.color(kit.c.text_faint)
								.min_w(0.0)
								.truncate(),
						),
				)
				.children((!url.is_empty()).then(|| {
					navigation::button(kit, format!("browser-history-copy:{}", tab.id))
						.h(24.0)
						.px(7.0)
						.gap(5.0)
						.label(help.clone())
						.help(help.clone())
						.on_press_tx(move |_: &mut State, tx: &mut Tx| tx.copy(url.clone()))
						.child(
							icon(&icons::COPY, 12.0)
								.color(kit.c.icon_muted)
								.a11y_hidden(),
						)
						.child(text("Copy").font(UI).color(kit.c.text_muted))
				})),
		);
	}
	list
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

fn card(kit: &Kit) -> El {
	col()
		.w_full()
		.radius(kit.radius.lg)
		.fill(kit.c.layer_01)
		.border(1.0, kit.c.border_muted)
}

fn setting_list(kit: &Kit, rows: impl IntoIterator<Item = El>) -> El {
	let mut list = card(kit).px(16.0);
	for (index, entry) in rows.into_iter().enumerate() {
		if index > 0 {
			list = list.child(divider(kit));
		}
		list = list.child(entry);
	}
	list
}

fn divider(kit: &Kit) -> El {
	el().w_full().h(1.0).fill(kit.c.border_muted).a11y_hidden()
}
