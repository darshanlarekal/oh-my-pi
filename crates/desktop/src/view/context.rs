//! The context meter and inspector.
//!
//! The header button is a compact usage ring. The panel is the raw view behind
//! it: the provider's current window, the session's recorded totals, and the
//! active branch's entries. Entries arrive in pages of 64 and only the selected
//! entry's text is fetched, so a long session never ships its whole transcript
//! to the window.

use rune::{
	Current, El, FileDialogOptions, Key, ScrollSpec, TextStyle, Tx, col, el, icon, row, spacer, text,
};
use rune_kit::{Kit, ProgressCircle};
use rune_theme_opencode::icons;

use super::{
	State, navigation,
	style::{UI, UI_MED},
};
use crate::{
	DesktopAnswer, DesktopContextBody, DesktopContextMessage, DesktopContextPage,
	DesktopContextUsage,
};

const TRIGGER: &str = "context-trigger";
const CLOSE: &str = "context-close";
const EXPORT: &str = "context-export";
const DETAILS: &str = "context-details";
const MORE: &str = "context-more";
const RETRY: &str = "context-retry";
/// The window never draws more than this much of one entry.
const PREVIEW_CHARS: usize = 4_000;
const STAT_ITEM_H: f32 = 32.0;
const STAT_GAP: f32 = 7.0;
const SMALL: TextStyle = TextStyle::new(11.0, 480.0).lh(15.0);
const RAW: TextStyle = TextStyle::new(12.0, 430.0).mono().lh(18.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PageMode {
	/// First page after opening or a session change: replace the list.
	#[default]
	Open,
	/// The next cursor: append without disturbing what is already shown.
	More,
	/// Refresh stats and append any new entries if the loaded list reached the
	/// tail.
	Refresh,
}

struct PageRequest {
	id:   String,
	mode: PageMode,
}

struct BodyRequest {
	id:      String,
	message: String,
}

struct Preview {
	id:        String,
	text:      String,
	error:     String,
	truncated: bool,
}

/// Local state for the context inspector. Pending request ids make a switch,
/// close, or superseding refresh drop every answer it no longer owns.
#[derive(Default)]
pub(crate) struct Panel {
	open:         bool,
	fields:       Vec<DesktopAnswer>,
	messages:     Vec<DesktopContextMessage>,
	next_cursor:  String,
	loading:      bool,
	error:        String,
	request:      Option<PageRequest>,
	body_request: Option<BodyRequest>,
	body:         Option<Preview>,
	expanded:     Option<String>,
	retry_mode:   PageMode,
	seq:          u64,
}

impl Panel {
	pub(crate) fn is_open(&self) -> bool {
		self.open
	}

	/// Hide without moving focus; the Files toggle uses this when it replaces
	/// the panel.
	pub(crate) fn hide(&mut self) {
		self.open = false;
		self.loading = false;
		self.request = None;
		self.body_request = None;
	}

	fn reset_scope(&mut self) {
		self.fields.clear();
		self.messages.clear();
		self.next_cursor.clear();
		self.loading = false;
		self.error.clear();
		self.request = None;
		self.body_request = None;
		self.body = None;
		self.expanded = None;
		self.retry_mode = PageMode::Open;
	}

	fn field(&self, label: &str) -> Option<&str> {
		self
			.fields
			.iter()
			.find(|field| field.id == label)
			.map(|field| field.value.as_str())
	}

	/// Claim the next page request and return the cursor and request id the
	/// worker must answer.
	fn begin_page(&mut self, mode: PageMode) -> Option<(String, String)> {
		if self.request.is_some() {
			return None;
		}
		let cursor = match mode {
			PageMode::Open => String::new(),
			PageMode::More => {
				if self.next_cursor.is_empty() {
					return None;
				}
				self.next_cursor.clone()
			},
			PageMode::Refresh if !self.next_cursor.is_empty() => self.next_cursor.clone(),
			PageMode::Refresh => self
				.messages
				.last()
				.map_or_else(String::new, |last| format!("{}:{}", self.messages.len(), last.id)),
		};
		self.seq = self.seq.wrapping_add(1);
		let id = format!("context-view:{}", self.seq);
		self.request = Some(PageRequest { id: id.clone(), mode });
		self.retry_mode = mode;
		self.loading = true;
		self.error.clear();
		Some((cursor, id))
	}

	fn begin_body(&mut self, message: &str) -> Option<(String, String)> {
		if self.body_request.is_some() {
			return None;
		}
		if self
			.body
			.as_ref()
			.is_some_and(|body| body.id == message && body.error.is_empty())
		{
			return None;
		}
		self.seq = self.seq.wrapping_add(1);
		let id = format!("context-body:{}", self.seq);
		self.body_request = Some(BodyRequest { id: id.clone(), message: message.to_owned() });
		Some((message.to_owned(), id))
	}
}

/// Fold one worker answer into the panel. A request that was superseded by a
/// refresh, close, or session change is ignored.
pub(crate) fn apply_page(panel: &mut Panel, page: DesktopContextPage) {
	let Some(request) = panel.request.take() else {
		return;
	};
	if request.id != page.request_id {
		panel.request = Some(request);
		return;
	}
	panel.loading = false;
	panel.error = page.error;
	if !panel.error.is_empty() {
		return;
	}
	panel.fields = page.fields;
	if request.mode == PageMode::Open || page.reset {
		panel.messages = page.messages;
		panel.body = None;
		panel.body_request = None;
		panel.expanded = None;
	} else {
		panel.messages.extend(page.messages);
	}
	panel.next_cursor = page.next_cursor;
}

pub(crate) fn apply_body(panel: &mut Panel, body: DesktopContextBody) {
	let Some(request) = panel.body_request.take() else {
		return;
	};
	if request.id != body.request_id || request.message != body.id {
		panel.body_request = Some(request);
		return;
	}
	let (text, truncated) = if body.error.is_empty() {
		bounded_preview(body.text)
	} else {
		(String::new(), false)
	};
	panel.body = Some(Preview { id: body.id, text, error: body.error, truncated });
}

fn bounded_preview(text: String) -> (String, bool) {
	let Some((cut, _)) = text.char_indices().nth(PREVIEW_CHARS) else {
		return (text, false);
	};
	let mut text = text;
	text.truncate(cut);
	(text, true)
}

/// The header trigger. It stays compact: a ring for the fraction of the window
/// in use and the percentage (or the used token count when no window is known).
/// Hover and the accessible name carry the exact numbers.
pub(crate) fn button(s: &State, kit: &Kit) -> El {
	let usage = &s.context_usage;
	let fraction = fraction(usage);
	let compact = compact_label(usage);
	let label = usage_label(usage);
	let tone = usage_tone(usage, kit);
	let item = navigation::button(kit, TRIGGER)
		.h(28.0)
		.px(7.0)
		.gap(6.0)
		.label(label.clone())
		.help(label)
		.child(
			ProgressCircle::new(fraction)
				.size(16.0)
				.build(kit)
				.a11y_hidden(),
		)
		.child(text(compact).font(UI).color(tone))
		.on_press_tx(|s: &mut State, tx| toggle(s, tx));
	if s.context_panel.is_open() {
		item.fill(kit.c.layer_01).current(Current::Page)
	} else {
		item
	}
}

pub(crate) fn view(s: &State, kit: &Kit, width: f32) -> Option<El> {
	if !s.context_panel.is_open() {
		return None;
	}
	let pad = if width < 340.0 { 8.0 } else { 12.0 };
	let compact = width < 340.0;
	Some(
		col()
			.key("context-pane")
			.role("region")
			.label_static("Context")
			.w_full()
			.h_full()
			.grow(1.0)
			.min_w(0.0)
			.min_h(0.0)
			.fill(kit.c.bg_base)
			.child(header(kit, pad))
			.child(rule(kit))
			.child(body(s, kit, pad, compact))
			.on_key_preview(|s: &mut State, event, tx| {
				if event.key != Key::Escape || tx.key_repeat() {
					return false;
				}
				close(s, tx);
				true
			}),
	)
}

fn header(kit: &Kit, pad: f32) -> El {
	let head = row()
		.key("context-header")
		.w_full()
		.h(44.0)
		.px(pad)
		.gap(4.0)
		.center_y()
		.child(text("Context").font(UI_MED).color(kit.c.text_base))
		.child(spacer());
	head
		.child(
			navigation::button(kit, EXPORT)
				.h(28.0)
				.px(7.0)
				.gap(6.0)
				.label("Export session")
				.help("Export the active branch as raw JSONL")
				.child(
					icon(&icons::DOWNLOAD, 14.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(text("Export").font(UI).color(kit.c.text_muted))
				.on_press_tx(export),
		)
		.child(
			navigation::button(kit, CLOSE)
				.size(28.0, 28.0)
				.center()
				.label_static("Close")
				.help("Close context")
				.child(
					icon(&icons::CLOSE, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(close),
		)
}

fn body(s: &State, kit: &Kit, pad: f32, compact: bool) -> El {
	let pane = &s.context_panel;
	let mut content = col()
		.key("context-content")
		.w_full()
		.gap(0.0)
		.child(summary(s, kit, pad))
		.children((!pane.fields.is_empty()).then(|| stats(s, kit, pad, compact)));
	content = content.child(rule(kit)).child(messages(s, kit, pad));
	kit.scroll_bar(
		col()
			.key(DETAILS)
			.role("document")
			.label_static("Context details")
			.w_full()
			.grow(1.0)
			.min_h(0.0)
			.scroll(ScrollSpec::default())
			.scroll_edge_fade(12.0)
			.focusable(true)
			.focus_ring(2.0, -2.0, kit.c.border_focus)
			.child(content),
	)
}

fn summary(s: &State, kit: &Kit, pad: f32) -> El {
	let usage = &s.context_usage;
	let fraction = fraction(usage);
	let title = if usage.used.is_some() || usage.limit.is_some() {
		"Context window"
	} else {
		"Context usage"
	};
	let detail = summary_detail(usage);
	let help = detail.clone();
	let percent = usage
		.used
		.and(usage.limit)
		.filter(|limit| *limit > 0)
		.map(|_| format!("{}%", (fraction * 100.0).round() as u32));
	row()
		.key("context-summary")
		.w_full()
		.min_h(57.0)
		.px(pad)
		.py(12.0)
		.gap(10.0)
		.center_y()
		.child(
			ProgressCircle::new(fraction)
				.size(30.0)
				.label("Context usage")
				.build(kit),
		)
		.child(
			col()
				.grow(1.0)
				.min_w(0.0)
				.gap(2.0)
				.child(text(title).font(SMALL).color(kit.c.text_faint))
				.child(
					text(detail)
						.font(UI)
						.color(kit.c.text_base)
						.w_full()
						.truncate()
						.help(help),
				),
		)
		.children(percent.map(|value| text(value).font(UI_MED).color(usage_tone(usage, kit))))
}

fn stats(s: &State, kit: &Kit, pad: f32, compact: bool) -> El {
	let fields = &s.context_panel.fields;
	let session: Vec<&DesktopAnswer> = fields
		.iter()
		.filter(|field| !is_token_field(&field.id))
		.collect();
	let tokens: Vec<&DesktopAnswer> = fields
		.iter()
		.filter(|field| is_token_field(&field.id))
		.collect();
	let session_height = stat_column_height(session.len());
	let tokens_height = stat_column_height(tokens.len());
	let content_height = if compact {
		session_height + tokens_height + 10.0
	} else {
		session_height.max(tokens_height)
	};
	let mut root = col()
		.key("context-stats")
		.w_full()
		.min_h(content_height + 12.0)
		.px(pad)
		.pt(2.0)
		.pb(10.0)
		.gap(10.0);
	if compact {
		root = root
			.child(stat_column(kit, "Session", &session))
			.child(stat_column(kit, "Tokens", &tokens));
	} else {
		root = root.child(
			row()
				.key("context-stat-columns")
				.w_full()
				.gap(16.0)
				.items_start()
				.child(stat_column(kit, "Session", &session))
				.child(stat_column(kit, "Tokens", &tokens)),
		);
	}
	root
}

fn stat_column(kit: &Kit, title: &'static str, fields: &[&DesktopAnswer]) -> El {
	let mut column = col()
		.key(format!("context-stat-column:{title}"))
		.grow(1.0)
		.min_w(0.0)
		.min_h(stat_column_height(fields.len()))
		.gap(STAT_GAP)
		.child(
			text(title)
				.font(SMALL)
				.color(kit.c.text_muted)
				.a11y_hidden(),
		);
	for field in fields {
		column = column.child(
			col()
				.key(format!("context-stat:{}", field.id))
				.w_full()
				.min_w(0.0)
				.min_h(STAT_ITEM_H)
				.gap(1.0)
				.child(text(field.id.clone()).font(SMALL).color(kit.c.text_faint))
				.child(
					text(if field.value.is_empty() {
						"—"
					} else {
						field.value.as_str()
					})
					.font(UI)
					.color(kit.c.text_base)
					.w_full()
					.min_w(0.0)
					.truncate()
					.help(field.value.clone()),
				),
		);
	}
	column
}

fn stat_column_height(fields: usize) -> f32 {
	let fields = fields as f32;
	SMALL.line_height + fields * (STAT_ITEM_H + STAT_GAP)
}

fn messages(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.context_panel;
	let total = pane.field("Raw entries");
	let count = total.map_or_else(
		|| format!("{} shown", pane.messages.len()),
		|total| format!("{} shown of {total}", pane.messages.len()),
	);
	let mut section = col()
		.key("context-messages")
		.w_full()
		.px(pad)
		.pt(12.0)
		.pb(16.0)
		.gap(2.0)
		.child(
			row()
				.w_full()
				.h(28.0)
				.gap(8.0)
				.center_y()
				.child(text("Raw messages").font(UI_MED).color(kit.c.text_base))
				.child(spacer())
				.child(text(count).font(SMALL).color(kit.c.text_faint)),
		);
	if !pane.error.is_empty() {
		section = section.child(error_row(kit, &pane.error, retry));
	}
	if pane.messages.is_empty() {
		if pane.loading {
			section = section.child(
				row().w_full().h(28.0).center_y().child(
					text("Loading raw messages…")
						.role("status")
						.font(UI)
						.color(kit.c.text_muted),
				),
			);
		} else if pane.error.is_empty() {
			section = section.child(
				row().w_full().py(16.0).child(
					text("No entries on the active branch.")
						.font(UI)
						.color(kit.c.text_muted)
						.wrap(),
				),
			);
		}
	} else {
		for message in &pane.messages {
			let expanded = pane.expanded.as_deref() == Some(message.id.as_str());
			section = section.child(message_row(kit, message, expanded));
			if expanded {
				section = section.child(message_body(s, kit, message));
			}
		}
		if !pane.next_cursor.is_empty() {
			if pane.loading {
				section = section.child(
					row().w_full().h(32.0).center_y().child(
						text("Loading more…")
							.role("status")
							.font(UI)
							.color(kit.c.text_muted),
					),
				);
			} else {
				section = section.child(
					navigation::button(kit, MORE)
						.w_full()
						.h(32.0)
						.self_start()
						.px(8.0)
						.label("Load more messages")
						.help("Load the next page of raw entries")
						.child(text("Load more").font(UI).color(kit.c.text_muted))
						.on_press_tx(|s: &mut State, _| load_more(s)),
				);
			}
		}
	}
	section
}

fn message_row(kit: &Kit, message: &DesktopContextMessage, expanded: bool) -> El {
	let (tone, role) = role_presentation(kit, &message.role);
	let action = if expanded { "Hide" } else { "Show" };
	navigation::button(kit, format!("context-message:{}", message.id))
		.w_full()
		.min_h(30.0)
		.px(6.0)
		.gap(7.0)
		.center_y()
		.label(format!("{role}, {}, {}. {action} full entry", message.id, message.time))
		.help(format!("{}, {}", message.id, message.time))
		.child(
			icon(
				if expanded {
					&icons::CHEVRON_DOWN
				} else {
					&icons::CHEVRON_RIGHT
				},
				14.0,
			)
			.color(kit.c.icon_faint)
			.a11y_hidden(),
		)
		.child(
			text(role)
				.font(UI_MED)
				.color(tone)
				.min_w(0.0)
				.shrink()
				.truncate(),
		)
		.child(
			text(message.id.clone())
				.font(SMALL)
				.color(kit.c.text_faint)
				.max_w(132.0)
				.min_w(0.0)
				.shrink()
				.truncate()
				.help(message.id.clone())
				.a11y_hidden(),
		)
		.child(spacer())
		.child(
			text(message.time.clone())
				.font(SMALL)
				.color(kit.c.text_faint)
				.max_w(150.0)
				.shrink()
				.truncate()
				.a11y_hidden(),
		)
		.on_press_tx({
			let id = message.id.clone();
			move |s: &mut State, tx| toggle_message(s, &id, tx)
		})
}

fn message_body(s: &State, kit: &Kit, message: &DesktopContextMessage) -> El {
	let pane = &s.context_panel;
	let mut body = col()
		.key(format!("context-body:{}", message.id))
		.w_full()
		.ml(17.0)
		.mr(4.0)
		.mb(6.0)
		.px(10.0)
		.py(8.0)
		.gap(6.0)
		.radius(kit.radius.sm)
		.fill(kit.c.layer_01);
	let pending = pane
		.body_request
		.as_ref()
		.is_some_and(|request| request.message == message.id);
	let preview = pane
		.body
		.as_ref()
		.filter(|preview| preview.id == message.id);
	if pending && preview.is_none() {
		body = body.child(
			text("Loading entry…")
				.role("status")
				.font(UI)
				.color(kit.c.text_muted),
		);
	} else if let Some(preview) = preview {
		if !preview.error.is_empty() {
			body = body.child(
				text(preview.error.clone())
					.font(UI)
					.color(kit.c.warning.fg)
					.w_full()
					.wrap_anywhere(),
			);
			let id = message.id.clone();
			body = body.child(
				navigation::button(kit, "context-body-retry")
					.h(26.0)
					.self_start()
					.px(8.0)
					.label("Retry entry")
					.child(text("Retry").font(UI).color(kit.c.text_base))
					.on_press_tx(move |s: &mut State, _| retry_body(s, &id)),
			);
		} else {
			body = body.child(
				text(preview.text.clone())
					.font(RAW)
					.color(kit.c.text_muted)
					.w_full()
					.wrap_anywhere()
					.selectable(true),
			);
			if preview.truncated {
				body = body.child(
					text("Preview truncated. Export the session for the full entry.")
						.font(SMALL)
						.color(kit.c.warning.fg)
						.w_full()
						.wrap(),
				);
			}
		}
	}
	body
}

fn error_row(kit: &Kit, message: &str, retry: impl Fn(&mut State) + 'static) -> El {
	row()
		.w_full()
		.my(4.0)
		.px(8.0)
		.py(7.0)
		.gap(8.0)
		.items_start()
		.radius(kit.radius.sm)
		.fill(kit.c.layer_01)
		.border(0.5, kit.c.warning.border)
		.child(
			icon(&icons::WARNING, 16.0)
				.mt(1.0)
				.color(kit.c.warning.fg)
				.a11y_hidden(),
		)
		.child(
			col()
				.grow(1.0)
				.min_w(0.0)
				.gap(4.0)
				.child(
					text(message.to_owned())
						.font(UI)
						.color(kit.c.warning.fg)
						.w_full()
						.wrap_anywhere(),
				)
				.child(
					navigation::button(kit, RETRY)
						.h(26.0)
						.self_start()
						.px(8.0)
						.label_static("Retry")
						.child(text("Retry").font(UI).color(kit.c.text_base))
						.on_press_tx(move |s: &mut State, _| retry(s)),
				),
		)
}

fn rule(kit: &Kit) -> El {
	el().w_full().h(1.0).fill(kit.c.border_muted).a11y_hidden()
}

pub(crate) fn toggle(s: &mut State, tx: &mut Tx) {
	if s.closing || s.switching {
		return;
	}
	if s.context_panel.is_open() {
		close(s, tx);
		return;
	}
	if !can_open(s) {
		return;
	}
	super::browser::hide(s);
	s.side_questions.hide();
	s.find.visible = false;
	s.navigation.overlay = None;
	s.picker = None;
	s.context_panel.reset_scope();
	s.context_panel.open = true;
	request_page(s, PageMode::Open);
	tx.focus_when_shown(DETAILS, tx.by_keys());
}

/// Dismiss the panel and give focus back to the composer.
pub(crate) fn close(s: &mut State, tx: &mut Tx) {
	if !s.context_panel.is_open() {
		return;
	}
	s.context_panel.hide();
	tx.focus_when_shown("composer", tx.by_keys());
}

/// Invalidate every loaded row and pending answer when the active session (or
/// its project) changes. The window calls `refresh` afterwards when open.
pub(crate) fn session_changed(s: &mut State) {
	let open = s.context_panel.open;
	s.context_panel.reset_scope();
	s.context_panel.open = open;
}

/// Keep a refresh queued until an earlier page has settled.
pub(crate) fn refresh(s: &mut State) -> bool {
	if !s.context_panel.is_open() {
		return true;
	}
	request_page(s, PageMode::Refresh)
}

fn can_open(s: &State) -> bool {
	!s.navigation.home
		&& s.navigation.overlay.is_none()
		&& s.settings.is_none()
		&& s.palette.is_none()
		&& s.picker.is_none()
		&& s.dialog.is_none()
		&& !s.navigation.project_dialog_active()
}

fn request_page(s: &mut State, mode: PageMode) -> bool {
	let Some((cursor, request_id)) = s.context_panel.begin_page(mode) else {
		return false;
	};
	let mut answers = vec![DesktopAnswer { id: "requestId".to_owned(), value: request_id }];
	if mode == PageMode::Refresh && !s.context_panel.next_cursor.is_empty() {
		answers.push(DesktopAnswer { id: "summaryOnly".to_owned(), value: "true".to_owned() });
	}
	s.emit("context-view", cursor, answers);
	true
}

fn load_more(s: &mut State) {
	request_page(s, PageMode::More);
}

fn retry(s: &mut State) {
	request_page(s, s.context_panel.retry_mode);
}

fn toggle_message(s: &mut State, id: &str, _tx: &mut Tx) {
	if s.context_panel.expanded.as_deref() == Some(id) {
		s.context_panel.expanded = None;
		return;
	}
	s.context_panel.expanded = Some(id.to_owned());
	if s
		.context_panel
		.body
		.as_ref()
		.is_some_and(|body| body.id == id && body.error.is_empty())
	{
		return;
	}
	// A new selection supersedes an entry still loading: keeping the old
	// request would leave the newly expanded row blank.
	if s
		.context_panel
		.body_request
		.as_ref()
		.is_some_and(|request| request.message != id)
	{
		s.context_panel.body_request = None;
	}
	request_body(s, id);
}

fn request_body(s: &mut State, id: &str) {
	let Some((message, request_id)) = s.context_panel.begin_body(id) else {
		return;
	};
	s.emit("context-body", message, vec![DesktopAnswer {
		id:    "requestId".to_owned(),
		value: request_id,
	}]);
}

fn retry_body(s: &mut State, id: &str) {
	s.context_panel.body = None;
	s.context_panel.body_request = None;
	s.context_panel.expanded = Some(id.to_owned());
	request_body(s, id);
}

fn export(s: &mut State, tx: &mut Tx) {
	let scope = s.timeline_scope;
	let stem = export_stem(s);
	let options = FileDialogOptions {
		title: "Export session as JSONL".to_owned(),
		file_name: Some(format!("{stem}.jsonl")),
		..Default::default()
	};
	tx.save_file(options, move |s: &mut State, result, tx| {
		// A native dialog can outlive a session switch; an answer from that
		// dialog must never export the session now in front of the user.
		if s.switching || s.timeline_scope != scope {
			return;
		}
		match result {
			Ok(Some(path)) => match path.into_os_string().into_string() {
				Ok(path) => {
					s.context_panel.error.clear();
					s.emit("context-export", String::new(), vec![DesktopAnswer {
						id:    "path".to_owned(),
						value: path,
					}]);
				},
				// No usable native path: the host's absolute-path fallback asks.
				Err(_) => s.emit("context-export", String::new(), Vec::new()),
			},
			Ok(None) => tx.focus_when_shown(EXPORT, tx.by_keys()),
			// The platform has no Save dialog: the host presents its path field.
			Err(_) => s.emit("context-export", String::new(), Vec::new()),
		}
	});
}

fn export_stem(s: &State) -> String {
	let title = if s.workspace.title.is_empty() {
		"session"
	} else {
		s.workspace.title.as_str()
	};
	let stem: String = title
		.chars()
		.take(80)
		.map(|character| match character {
			'/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
			character if character.is_control() => '-',
			character => character,
		})
		.collect();
	let stem = stem.trim().trim_matches('.').trim();
	if stem.is_empty() {
		"session".to_owned()
	} else {
		stem.to_owned()
	}
}

fn fraction(usage: &DesktopContextUsage) -> f32 {
	match (usage.used, usage.limit) {
		(Some(used), Some(limit)) if limit > 0 => (used as f32 / limit as f32).clamp(0.0, 1.0),
		_ => 0.0,
	}
}

fn usage_tone(usage: &DesktopContextUsage, kit: &Kit) -> rune::Color {
	let fraction = fraction(usage);
	if fraction >= 1.0 {
		kit.c.danger.fg
	} else if fraction >= 0.9 {
		kit.c.warning.fg
	} else {
		kit.c.text_base
	}
}

fn compact_label(usage: &DesktopContextUsage) -> String {
	match usage.used {
		Some(used) => compact_tokens(used),
		None => "—".to_owned(),
	}
}

fn compact_tokens(value: u32) -> String {
	let (unit, suffix) = if value < 1_000 {
		return value.to_string();
	} else if value < 999_500 {
		(100.0, "k")
	} else {
		(100_000.0, "m")
	};
	let tenths = (value as f32 / unit).round() as u32;
	if tenths % 10 == 0 {
		format!("{}{suffix}", tenths / 10)
	} else {
		format!("{}.{}{suffix}", tenths / 10, tenths % 10)
	}
}

fn usage_label(usage: &DesktopContextUsage) -> String {
	match (usage.used, usage.limit) {
		(Some(used), Some(limit)) if limit > 0 => format!(
			"Context: {} of {} tokens ({}%)",
			exact_tokens(used),
			exact_tokens(limit),
			(fraction(usage) * 100.0).round() as u32
		),
		(Some(used), _) => format!("Context: {} tokens used", exact_tokens(used)),
		(_, Some(limit)) => format!("Context: {} token window", exact_tokens(limit)),
		_ => "Context: usage unavailable".to_owned(),
	}
}

fn summary_detail(usage: &DesktopContextUsage) -> String {
	match (usage.used, usage.limit) {
		(Some(used), Some(limit)) if limit > 0 => {
			format!("{} of {} tokens", exact_tokens(used), exact_tokens(limit))
		},
		(Some(used), _) => format!("{} tokens used", exact_tokens(used)),
		(_, Some(limit)) => format!("{} token window", exact_tokens(limit)),
		_ => "Usage unavailable".to_owned(),
	}
}

fn exact_tokens(value: u32) -> String {
	let digits = value.to_string();
	let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
	for (index, character) in digits.chars().enumerate() {
		if index > 0 && (digits.len() - index) % 3 == 0 {
			grouped.push(',');
		}
		grouped.push(character);
	}
	grouped
}

fn is_token_field(id: &str) -> bool {
	matches!(
		id,
		"Context used"
			| "Context limit"
			| "Input"
			| "Output"
			| "Cache read"
			| "Cache write"
			| "Reasoning"
			| "Total tokens"
	)
}

fn role_presentation(kit: &Kit, role: &str) -> (rune::Color, String) {
	match role {
		"user" => (kit.c.info.fg, "User".to_owned()),
		"assistant" => (kit.c.text_base, "Assistant".to_owned()),
		"tool" | "toolResult" | "tool_result" => (kit.c.warning.fg, "Tool result".to_owned()),
		"" => (kit.c.text_muted, "Entry".to_owned()),
		other => (kit.c.text_muted, other.to_owned()),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn answer(id: &str, value: &str) -> DesktopAnswer {
		DesktopAnswer { id: id.to_owned(), value: value.to_owned() }
	}

	fn message(id: &str, role: &str) -> DesktopContextMessage {
		DesktopContextMessage {
			id:   id.to_owned(),
			role: role.to_owned(),
			time: "2026-12-02T10:00:00.000Z".to_owned(),
		}
	}

	fn page(request: &str, entries: Vec<DesktopContextMessage>, next: &str) -> DesktopContextPage {
		DesktopContextPage {
			request_id:  request.to_owned(),
			fields:      vec![answer("Model", "anthropic/claude")],
			messages:    entries,
			next_cursor: next.to_owned(),
			reset:       false,
			error:       String::new(),
		}
	}

	#[test]
	fn a_stale_page_answer_is_ignored() {
		let mut panel = Panel::default();
		let (_, request) = panel.begin_page(PageMode::Open).unwrap();
		apply_page(&mut panel, page("older", vec![message("a", "user")], ""));
		assert!(panel.messages.is_empty());
		assert!(panel.request.is_some());
		apply_page(&mut panel, page(&request, vec![message("a", "user")], ""));
		assert_eq!(panel.messages.len(), 1);
		assert!(panel.request.is_none());
	}

	#[test]
	fn loading_more_appends_the_next_page() {
		let mut panel = Panel::default();
		let (_, first) = panel.begin_page(PageMode::Open).unwrap();
		apply_page(&mut panel, page(&first, vec![message("a", "user")], "1:a"));
		let (cursor, second) = panel.begin_page(PageMode::More).unwrap();
		assert_eq!(cursor, "1:a");
		apply_page(&mut panel, page(&second, vec![message("b", "assistant")], "2:b"));
		assert_eq!(
			panel
				.messages
				.iter()
				.map(|entry| entry.id.as_str())
				.collect::<Vec<_>>(),
			["a", "b"]
		);
		assert_eq!(panel.next_cursor, "2:b");
	}

	#[test]
	fn a_tail_refresh_appends_entries_written_since_the_loaded_page() {
		let mut panel = Panel::default();
		let (_, first) = panel.begin_page(PageMode::Open).unwrap();
		apply_page(&mut panel, page(&first, vec![message("a", "user")], ""));
		let (cursor, tail) = panel.begin_page(PageMode::Refresh).unwrap();
		assert_eq!(cursor, "1:a");
		apply_page(&mut panel, page(&tail, vec![message("b", "assistant")], ""));
		assert_eq!(
			panel
				.messages
				.iter()
				.map(|entry| entry.id.as_str())
				.collect::<Vec<_>>(),
			["a", "b"]
		);
	}

	#[test]
	fn a_refresh_updates_fields_but_keeps_loaded_rows() {
		let mut panel = Panel::default();
		let (_, first) = panel.begin_page(PageMode::Open).unwrap();
		apply_page(&mut panel, page(&first, vec![message("a", "user")], "1:a"));
		let (_, refresh) = panel.begin_page(PageMode::Refresh).unwrap();
		let mut next = page(&refresh, vec![], "1:a");
		next.fields = vec![answer("Context used", "42")];
		apply_page(&mut panel, next);
		assert_eq!(panel.messages.len(), 1);
		assert_eq!(panel.messages[0].id, "a");
		assert_eq!(panel.field("Context used"), Some("42"));
	}

	#[test]
	fn a_rewind_replaces_loaded_rows_and_disregards_the_old_message_preview() {
		let mut panel = Panel { open: true, ..Panel::default() };
		let (_, first) = panel.begin_page(PageMode::Open).unwrap();
		apply_page(&mut panel, page(&first, vec![message("old", "user")], ""));
		panel.expanded = Some("old".to_owned());
		let (_, body) = panel.begin_body("old").unwrap();
		let (_, refresh) = panel.begin_page(PageMode::Refresh).unwrap();
		let mut new_branch = page(&refresh, vec![message("new", "user")], "");
		new_branch.reset = true;
		apply_page(&mut panel, new_branch);
		apply_body(&mut panel, DesktopContextBody {
			request_id: body,
			id:         "old".to_owned(),
			text:       "Abandoned prompt".to_owned(),
			error:      String::new(),
		});
		assert_eq!(panel.messages[0].id, "new");
		assert!(panel.expanded.is_none());
		assert!(panel.body.is_none());
	}

	#[test]
	fn a_turn_finishing_during_a_page_read_updates_the_stats_after_that_page() {
		use rune::{Env, Runtime};

		use super::super::{Command, apply_window_requests, view as root_view};

		let mut state = State::default();
		state.context_panel.open = true;
		let (_, first) = state.context_panel.begin_page(PageMode::Open).unwrap();
		let mut rt = Runtime::new(state, root_view, (720.0, 660.0), Env::new(true, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.update(|s, _| s.apply(Command::TurnFinished(false)));
		rt.frame(0.0);
		rt.update(|s, _| {
			s.apply(Command::ContextPage(Box::new(page(&first, vec![message("a", "user")], ""))));
		});
		rt.frame(0.0);
		let request = &rt
			.state
			.context_panel
			.request
			.as_ref()
			.expect("refresh after page")
			.id;
		let mut next = page(request, vec![message("b", "assistant")], "");
		next.fields = vec![answer("Context used", "42")];
		rt.update(|s, _| s.apply(Command::ContextPage(Box::new(next))));
		rt.frame(0.0);
		assert_eq!(rt.state.context_panel.field("Context used"), Some("42"));
		assert_eq!(rt.state.context_panel.messages.last().unwrap().id, "b");
	}

	#[test]
	fn an_entry_preview_is_bounded_and_stale_answers_are_ignored() {
		let mut panel = Panel::default();
		let (_, request) = panel.begin_body("a").unwrap();
		apply_body(&mut panel, DesktopContextBody {
			request_id: "older".to_owned(),
			id:         "a".to_owned(),
			text:       "old".to_owned(),
			error:      String::new(),
		});
		assert!(panel.body.is_none());
		assert!(panel.body_request.is_some());
		apply_body(&mut panel, DesktopContextBody {
			request_id: request,
			id:         "a".to_owned(),
			text:       "x".repeat(PREVIEW_CHARS + 10),
			error:      String::new(),
		});
		let body = panel.body.unwrap();
		assert!(body.truncated);
		assert_eq!(body.text.chars().count(), PREVIEW_CHARS);
	}

	#[test]
	fn exact_token_counts_are_grouped_and_compact_counts_stay_short() {
		assert_eq!(exact_tokens(1234567), "1,234,567");
		assert_eq!(compact_tokens(950), "950");
		assert_eq!(compact_tokens(24_300), "24.3k");
		assert_eq!(compact_tokens(220_000), "220k");
		assert_eq!(compact_tokens(1_500_000), "1.5m");
		assert_eq!(compact_label(&DesktopContextUsage { used: None, limit: Some(200_000) }), "—");
		assert_eq!(
			compact_label(&DesktopContextUsage { used: Some(24_300), limit: Some(200_000) }),
			"24.3k"
		);
	}

	#[test]
	fn summary_stats_and_raw_messages_stack_without_overlap() {
		use rune::{Env, Runtime};

		use super::super::view as root_view;

		let mut state = State {
			context_usage: DesktopContextUsage { used: Some(12_405), limit: Some(131_072) },
			..State::default()
		};
		state.context_panel.open = true;
		state.context_panel.fields = vec![
			answer("Model", "Fixture Fast"),
			answer("Provider", "Fixture"),
			answer("Session", "Compiler notes and profiling"),
			answer("Session Created", "Dec 2, 2026, 2:44 PM"),
			answer("Last Activity", "Dec 2, 2026, 2:53 PM"),
			answer("Raw entries", "67"),
			answer("Messages", "64"),
			answer("User messages", "32"),
			answer("Assistant messages", "32"),
			answer("Tool calls", "0"),
			answer("Tool results", "0"),
			answer("Context used", "12,405"),
			answer("Context limit", "131,072"),
			answer("Input", "13,440"),
			answer("Output", "7,200"),
			answer("Cache read", "380,160"),
			answer("Cache write", "3,360"),
			answer("Total tokens", "404,160"),
		];
		state.context_panel.messages = (0..64)
			.map(|index| {
				message(&format!("entry-{index}"), if index % 2 == 0 { "user" } else { "assistant" })
			})
			.collect();
		let mut rt = Runtime::new(state, root_view, (1_420.0, 930.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let summary = rt.presented("context-summary").expect("summary").0;
		let stats = rt.presented("context-stats").expect("stats").0;
		let last = rt
			.presented("context-stat:Tool results")
			.expect("last session stat")
			.0;
		let first_raw = rt
			.presented("context-message:entry-0")
			.expect("first raw row")
			.0;
		assert!(
			stats[1] >= summary[1] + summary[3] - 0.5,
			"stats must start below the summary: summary={summary:?} stats={stats:?}"
		);
		assert!(
			stats[3] >= 300.0,
			"a constrained panel must keep the stats' content height instead of shrinking: \
			 stats={stats:?}"
		);
		assert!(
			last[1] + last[3] <= stats[1] + stats[3] + 0.5,
			"stat rows must stay inside the stats block: stats={stats:?} last={last:?}"
		);
		assert!(
			first_raw[1] >= last[1] + last[3] - 0.5,
			"the first raw row must start below the last stat: last={last:?} raw={first_raw:?}"
		);
	}

	#[test]
	fn the_meter_and_panel_draw_the_real_numbers_and_an_export_control() {
		use rune::{Env, Runtime};

		use super::super::view as root_view;

		let mut state = State {
			context_usage: DesktopContextUsage { used: Some(2_400), limit: Some(128_000) },
			..State::default()
		};
		state.context_panel.open = true;
		state.context_panel.fields = vec![
			answer("Model", "anthropic/claude-sonnet-4"),
			answer("Context used", "2,400"),
			answer("Context limit", "128,000"),
		];
		state.context_panel.messages = vec![message("entry-1", "user")];
		let mut rt = Runtime::new(state, root_view, (720.0, 600.0), Env::new(true, 1.0));
		rt.frame(0.0);
		assert!(rt.find("context-pane").is_some());
		assert!(rt.find(EXPORT).is_some());
		assert!(
			rt.elements()
				.iter()
				.any(|element| element.text.as_deref() == Some("2%"))
		);
		assert!(
			rt.elements()
				.iter()
				.any(|element| element.text.as_deref() == Some("anthropic/claude-sonnet-4"))
		);
		assert!(
			rt.elements()
				.iter()
				.any(|element| element.text.as_deref() == Some("entry-1"))
		);
		let (x, y) = rt.find("context-message:entry-1").expect("raw entry row");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		rt.update(|state, _| assert!(state.context_panel.body_request.is_some()));
		let (x, y) = rt.find(CLOSE).expect("context close");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find("context-pane").is_none());
	}

	#[test]
	fn hiding_drops_pending_requests_without_taking_focus() {
		let mut panel = Panel { open: true, ..Panel::default() };
		panel.begin_page(PageMode::Open).unwrap();
		panel.begin_body("a").unwrap();
		panel.hide();
		assert!(!panel.is_open());
		assert!(panel.request.is_none());
		assert!(panel.body_request.is_none());
	}
}
