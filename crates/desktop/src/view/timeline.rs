use std::collections::HashSet;

use rune::{El, GrowthSpec, Key, ScrollSpec, col, icon, memo, row, spacer, text};
use rune_kit::{Kit, Markdown, MarkdownStyle};
use rune_theme_opencode::icons;

use super::{
	State, browser, commands, context, extensions, navigation, search, settings, side_questions,
	style::{BODY, CODE, CONTENT_W, UI, UI_MED, avatar},
	terminal, workspace,
};
use crate::DesktopRow;

const ROWS: &str = "timeline-content";

pub(super) fn header(s: &State, kit: &Kit, draft: bool) -> El {
	let w = &s.workspace;
	let preview = s.chat_preview.as_ref().map(|p| &p.snapshot);
	let draft = draft && preview.is_none();
	let (project, title) = preview.map_or((w.project_name.as_str(), w.title.as_str()), |chat| {
		(chat.project.as_str(), chat.title.as_str())
	});
	let title = if title.is_empty() { "Session" } else { title };
	let status = if preview.is_some() {
		""
	} else if s.switching {
		"Switching chats…"
	} else if !s.status.trim().is_empty() {
		s.status.as_str()
	} else if s.busy {
		"Working…"
	} else {
		""
	};
	let mut header = row()
		.key("session-header")
		.w_full()
		.h(48.0)
		.px(16.0)
		.gap(8.0)
		.center_y();
	if !project.is_empty() {
		header = header
			.child(avatar(kit, project))
			.child(
				text(project)
					.font(UI)
					.color(kit.c.text_muted)
					.max_w(168.0)
					.min_w(0.0)
					.shrink()
					.truncate(),
			)
			.children((!draft).then(|| text("/").font(UI).color(kit.c.icon_muted).a11y_hidden()));
		if preview.is_none()
			&& let Some(remote) = &w.remote
		{
			header = header.child(
				text(remote.alias.clone())
					.font(UI)
					.color(kit.c.text_muted)
					.help(format!("{} · {}", remote.alias, remote.project))
					.max_w(110.0)
					.min_w(0.0)
					.shrink()
					.truncate(),
			);
		}
	}
	if !draft {
		header = header
			.child(
				text(title)
					.font(UI_MED)
					.color(kit.c.text_base)
					.min_w(0.0)
					.shrink()
					.truncate(),
			)
			.children(
				(!s.switching && s.dialog.is_none()).then(|| navigation::session_actions(s, kit)),
			);
	}
	header = header.child(spacer());
	if !status.is_empty() {
		header = header.child(
			text(status)
				.key(if s.switching {
					"switching-status"
				} else {
					"status"
				})
				.role("status")
				.font(UI)
				.color(kit.c.text_muted)
				.help(status)
				.max_w(240.0)
				.min_w(0.0)
				.shrink()
				.truncate(),
		);
	}
	if s.resume_cancelable {
		header = header.child(
			navigation::button(kit, "cancel-resume")
				.h(28.0)
				.px(8.0)
				.center_y()
				.label_static("Cancel opening chat")
				.help("Cancel opening chat (Esc)")
				.child(
					text("Cancel")
						.font(UI)
						.color(kit.c.text_muted)
						.a11y_hidden(),
				)
				.on_press(State::cancel_resume),
		);
	}
	if !s.switching && s.dialog.is_none() {
		header = header.child(
			row()
				.gap(2.0)
				.center_y()
				.children(search::trigger(s, kit))
				.children(w.remote.is_none().then(|| terminal::button(s, kit)))
				.children(w.remote.is_none().then(|| browser::button(s, kit)))
				.child(commands::button(s, kit))
				.children(w.remote.is_none().then(|| side_questions::button(s, kit)))
				.children(w.remote.is_none().then(|| context::button(s, kit)))
				.children(w.remote.is_none().then(|| extensions::button(s, kit)))
				.children(
					w.remote
						.is_none()
						.then(|| settings::pairing_indicator(s, kit))
						.flatten(),
				)
				.children(w.remote.is_none().then(|| workspace::controls(s, kit)))
				.children(
					w.remote
						.as_ref()
						.and_then(|_| commands::active_session_link(s))
						.map(|link| {
							navigation::button(kit, "remote-session-link")
								.size(28.0, 28.0)
								.center()
								.label_static("Copy session link")
								.help("Copy session link")
								.child(
									icon(&icons::LINK, 16.0)
										.color(kit.c.icon_muted)
										.a11y_hidden(),
								)
								.on_press_tx(move |_s: &mut State, tx| tx.copy(link.as_str()))
						}),
				),
		);
	}
	header
}

pub(super) fn row_key(index: usize, item: &DesktopRow) -> String {
	item
		.id
		.as_deref()
		.map_or_else(|| format!("row-{index}"), |id| format!("message-{id}"))
}

pub(super) fn scroll_key(s: &State) -> String {
	format!("transcript-{}", s.timeline_scope)
}

pub(super) struct Reading {
	first_visible:  Option<String>,
	at_bottom:      bool,
	expanded_tools: HashSet<String>,
}

impl Default for Reading {
	fn default() -> Self {
		Self { first_visible: None, at_bottom: true, expanded_tools: HashSet::new() }
	}
}

// The recent window can move while a tab is offscreen. Restore by message id,
// not row index.
pub(super) fn restore_reading_place(s: &State, tx: &mut rune::Tx) {
	if !s.reading.at_bottom
		&& let Some(id) = s.reading.first_visible.as_deref()
		&& let Some(item) = s.rows.iter().find(|row| row.id.as_deref() == Some(id))
	{
		tx.scroll_key_to(format!("{}/{ROWS}/{}", scroll_key(s), row_key(0, item)), 0.0);
	}
}

fn reading(s: &mut State) -> &mut Reading {
	s.chat_preview
		.as_mut()
		.map_or(&mut s.reading, |p| &mut p.reading)
}

fn transcript_rows(s: &State) -> &[DesktopRow] {
	s.chat_preview
		.as_ref()
		.map_or(s.rows.as_slice(), |chat| chat.snapshot.rows.as_slice())
}

pub(super) fn view(s: &State, kit: &Kit) -> El {
	let rows = transcript_rows(s);
	let scroll = if let Some(preview) = &s.chat_preview {
		format!("preview-transcript-{}", preview.snapshot.session_id)
	} else {
		scroll_key(s)
	};
	let mut content = col()
		.key(ROWS)
		.w_full()
		.max_w(CONTENT_W)
		.min_w(0.0)
		.gap(12.0);
	if rows.is_empty() {
		content = content.child(
			text(if s.busy {
				"Working…"
			} else {
				"Send a prompt to start the conversation."
			})
			.font(BODY)
			.color(kit.c.text_muted)
			.wrap(),
		);
	} else {
		let dark = kit.dark;
		content = content
			.growth(GrowthSpec::default())
			.virtual_rows(
				rows.len(),
				96.0,
				|s: &State, index| row_key(index, &transcript_rows(s)[index]).into(),
				move |s: &State, index| message_row(s, index, dark),
			)
			.virtual_rows_version(s.row_keys_version)
			.virtual_rows_append_only()
			.virtual_overscan(1.0, 0.4)
			.on_visible_rows(|s: &mut State, visible| {
				let next = transcript_rows(s)
					.get(visible)
					.and_then(|rows| rows.iter().find_map(|row| row.id.as_ref()));
				let bookmark = s.chat_preview.as_ref().map_or(&s.reading, |p| &p.reading);
				if bookmark.first_visible.as_ref() != next {
					let next = next.cloned();
					reading(s).first_visible = next;
				}
				false
			});
	}
	col()
		.key(scroll)
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.scroll(ScrollSpec::stick_bottom())
		.on_at_bottom_if(|s: &mut State, at_bottom| {
			reading(s).at_bottom = at_bottom;
			false
		})
		.scroll_edge_fade(16.0)
		.child(
			row()
				.w_full()
				.justify_center()
				.px(24.0)
				.pt(16.0)
				.pb(48.0)
				.child(content),
		)
}

fn message_row(s: &State, index: usize, dark: bool) -> El {
	let item = &transcript_rows(s)[index];
	let preview = s.chat_preview.is_some();
	let active = !preview
		&& (s.find.active() == Some(index)
			|| s
				.highlighted_prompt
				.as_ref()
				.is_some_and(|id| item.id.as_ref() == Some(id)));
	let open = item.id.as_ref().is_some_and(|id| {
		s.chat_preview
			.as_ref()
			.map_or(&s.reading, |p| &p.reading)
			.expanded_tools
			.contains(id)
	});
	let revision = s.row_revisions.get(index).copied().unwrap_or(0);
	let wrap_code = s.workspace.preferences.wrap_code;
	let open_links = s.browser.open_links();
	memo(
		row_key(index, item),
		(s.row_keys_version, revision, active, open, dark, wrap_code, open_links),
		|| {
			let kit = rune_theme_opencode::kit(dark);
			let entry = match item.kind.as_str() {
				"user" => row().w_full().justify_end().pl(24.0).pt(8.0).pb(4.0).child(
					text(item.text.as_str())
						.font(BODY)
						.color(kit.c.text_base)
						.min_w(0.0)
						.shrink()
						.wrap_anywhere()
						.selectable(true)
						.max_w(480.0)
						.px(12.0)
						.py(8.0)
						.radius(10.0)
						.fill(kit.c.layer_02),
				),
				"assistant" => {
					let markdown = Markdown::new(item.text.as_str())
						.style(
							MarkdownStyle::from_kit(kit)
								.body_font(BODY)
								.code_block_font(CODE)
								.code_block(kit.c.bg_base, kit.c.border_muted)
								.code_block_radius(6.0)
								.code_block_padding(12.0, 10.0),
						)
						.wrap_anywhere(true)
						.wrap_code(wrap_code)
						.scroll_wide(true)
						.selectable(true)
						.on_link_tx(move |s: &mut State, url, tx| {
							if s.switching {
								return;
							}
							if commands::is_session_link(url) {
								s.open_session_reference("session-open-link", url);
							} else if open_links {
								browser::open_link(s, url, tx);
							}
						});
					markdown.build(kit).w_full().min_w(0.0)
				},
				"tool" | "toolResult" | "toolError" => tool(kit, item, active || open),
				"thinking" => text(item.text.as_str())
					.font(UI)
					.color(kit.c.text_muted)
					.w_full()
					.wrap_anywhere()
					.selectable(true),
				_ => notice(kit, item),
			};
			if active {
				entry.radius(6.0).border(1.0, kit.c.border_focus)
			} else {
				entry
			}
		},
	)
}

fn notice(kit: &Kit, item: &DesktopRow) -> El {
	let error = item.kind == "error";
	let glyph = if error { &icons::WARNING } else { &icons::INFO };
	let ink = if error {
		kit.c.danger.fg
	} else {
		kit.c.text_muted
	};
	let mut words = col().grow(1.0).min_w(0.0).gap(2.0);
	if !item.label.is_empty() || error {
		words = words.child(
			text(if item.label.is_empty() {
				"Error"
			} else {
				&item.label
			})
			.font(UI_MED)
			.color(ink)
			.wrap_anywhere(),
		);
	}
	if !item.text.is_empty() {
		words = words.child(
			text(item.text.as_str())
				.font(UI)
				.color(ink)
				.w_full()
				.wrap_anywhere()
				.selectable(true),
		);
	}
	row()
		.w_full()
		.gap(8.0)
		.items_start()
		.child(icon(glyph, 16.0).mt(2.0).color(ink).a11y_hidden())
		.child(words)
}

fn tool(kit: &Kit, item: &DesktopRow, expanded: bool) -> El {
	let id = item.id.as_deref();
	let pending = item.kind == "tool";
	let failed = item.kind == "toolError";
	let summary = item.summary.as_deref().unwrap_or("");
	let result = item.text.as_str();
	let expandable = id.is_some() && (!summary.is_empty() || !result.is_empty());
	let open = expandable && expanded;
	let label = if item.label.is_empty() {
		"Tool"
	} else {
		&item.label
	};
	let status = if failed {
		"Failed"
	} else if pending {
		"Running…"
	} else {
		"Completed"
	};
	let ink = if failed {
		kit.c.danger.fg
	} else {
		kit.c.text_muted
	};
	let glyph = if failed {
		&icons::WARNING
	} else {
		&icons::TERMINAL
	};
	let mut head = row()
		.key("tool-heading")
		.w_full()
		.gap(8.0)
		.min_h(26.0)
		.py(2.0)
		.center_y()
		.radius(4.0)
		.child(icon(glyph, 16.0).color(ink).a11y_hidden())
		.child(
			row()
				.max_w(180.0)
				.center_y()
				.child(text(label).font(UI_MED).color(kit.c.text_base).truncate()),
		)
		.child(text(status).font(UI).color(ink));
	if let Some(line) = summary.lines().next().filter(|line| !line.is_empty()) {
		head = head.child(
			text(line)
				.font(CODE)
				.color(kit.c.text_muted)
				.min_w(0.0)
				.shrink()
				.truncate(),
		);
	}
	if let Some(id) = id.filter(|_| expandable) {
		let id = id.to_owned();
		let activate = move |s: &mut State| {
			let expanded_tools = &mut reading(s).expanded_tools;
			if !expanded_tools.remove(&id) {
				expanded_tools.insert(id.clone());
			}
		};
		head = head
			.role("button")
			.label(format!("{label}: {status}"))
			.expanded(open)
			.focusable(true)
			.focus_ring(2.0, 2.0, kit.c.border_focus)
			.hover_fill(kit.c.hover)
			.on_press(activate.clone())
			.on_key(move |s: &mut State, event, _| {
				if activation_key(&event.key) {
					activate(s);
					true
				} else {
					false
				}
			})
			.child(
				icon(
					if open {
						&icons::CHEVRON_DOWN
					} else {
						&icons::CHEVRON_RIGHT
					},
					14.0,
				)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
			);
	}
	let mut tool = col().w_full().child(head);
	if open {
		let mut details = col().key("tool-details").w_full().pl(24.0).pt(4.0).gap(6.0);
		for (key, value, color) in [("summary", summary, kit.c.text_muted), ("result", result, ink)] {
			if !value.is_empty() {
				details = details.child(
					text(value)
						.key(key)
						.font(CODE)
						.color(color)
						.w_full()
						.wrap_anywhere()
						.selectable(true),
				);
			}
		}
		tool = tool.child(details);
	}
	tool
}

pub(super) fn activation_key(key: &Key) -> bool {
	matches!(key, Key::Enter) || matches!(key, Key::Text(value) if value == " ")
}
