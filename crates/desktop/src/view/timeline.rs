use rune::{El, Key, ScrollSpec, col, icon, row, spacer, text};
use rune_kit::{Kit, Markdown, MarkdownStyle};
use rune_theme_opencode::icons;

use super::{
	State,
	style::{BODY, CODE, CONTENT_W, UI, UI_MED, avatar},
};
use crate::DesktopRow;

pub(super) fn header(s: &State, kit: &Kit) -> El {
	let w = &s.workspace;
	let project = w.project_name.as_str();
	let title = if w.title.is_empty() {
		"Session"
	} else {
		&w.title
	};
	let status = if !s.status.trim().is_empty() {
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
			.child(text("/").font(UI).color(kit.c.icon_muted).a11y_hidden());
	}
	header = header.child(
		text(title)
			.font(UI_MED)
			.color(kit.c.text_base)
			.min_w(0.0)
			.shrink()
			.truncate(),
	);
	if !status.is_empty() {
		header = header.child(spacer()).child(
			text(status)
				.key("status")
				.font(UI)
				.color(kit.c.text_muted)
				.help(status)
				.max_w(240.0)
				.min_w(0.0)
				.shrink()
				.truncate(),
		);
	}
	header
}

pub(super) fn view(s: &State, kit: &Kit) -> El {
	let mut content = col()
		.key("timeline-content")
		.w_full()
		.max_w(CONTENT_W)
		.min_w(0.0)
		.gap(12.0);
	if s.rows.is_empty() {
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
	}
	for (index, item) in s.rows.iter().enumerate() {
		let key = item
			.id
			.as_deref()
			.map_or_else(|| format!("row-{index}"), |id| format!("message-{id}"));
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
			"assistant" => Markdown::new(item.text.as_str())
				.style(
					MarkdownStyle::from_kit(kit)
						.body_font(BODY)
						.code_block_font(CODE)
						.code_block(kit.c.bg_base, kit.c.border_muted)
						.code_block_radius(6.0)
						.code_block_padding(12.0, 10.0),
				)
				.wrap_anywhere(true)
				.wrap_code(true)
				.scroll_wide(true)
				.selectable(true)
				.build(kit)
				.w_full()
				.min_w(0.0),
			"tool" | "toolResult" | "toolError" => tool(s, kit, item),
			"thinking" => text(item.text.as_str())
				.font(UI)
				.color(kit.c.text_muted)
				.w_full()
				.wrap_anywhere()
				.selectable(true),
			_ => notice(kit, item),
		};
		content = content.child(entry.key(key));
	}
	col()
		.key(format!("transcript-{}", s.workspace.active_session_id))
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.scroll(ScrollSpec::stick_bottom())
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

fn tool(s: &State, kit: &Kit, item: &DesktopRow) -> El {
	let id = item.id.as_deref();
	let pending = item.kind == "tool";
	let failed = item.kind == "toolError";
	let summary = item.summary.as_deref().unwrap_or("");
	let result = item.text.as_str();
	let expandable = id.is_some() && (!summary.is_empty() || !result.is_empty());
	let open = expandable && id.is_some_and(|id| s.expanded_tools.contains(id));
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
			if !s.expanded_tools.remove(&id) {
				s.expanded_tools.insert(id.clone());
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
