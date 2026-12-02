use rune::{El, Key, Mods, Tx, auto_grow, col, el, icon, row, spacer, text, text_input};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons;

use super::{
	State, picker,
	style::{self, BODY, DOCK_W, DRAFT_W, UI},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Picker {
	Model,
	Effort,
}

impl Picker {
	pub(super) const fn trigger(self) -> &'static str {
		match self {
			Self::Model => "composer-model",
			Self::Effort => "composer-effort",
		}
	}
}

pub(super) fn draft(
	s: &State,
	kit: &Kit,
	panel_height: f32,
	available_width: f32,
	layer: &mut Vec<El>,
) -> El {
	picker::mount(s, kit, layer);
	col()
		.key("draft")
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.items_center()
		.px(24.0)
		.child(el().h((panel_height * 0.25375).max(0.0)).shrink())
		.child(style::wordmark(kit, available_width))
		.child(
			col()
				.mt(32.0)
				.w_full()
				.max_w(DRAFT_W)
				.child(prompt(s, kit))
				.children(location(s, kit))
				.children((!s.status.trim().is_empty()).then(|| {
					text(s.status.as_str())
						.key("status")
						.role("status")
						.font(UI)
						.color(kit.c.text_muted)
						.wrap()
						.mt(4.0)
						.px(14.0)
				})),
		)
}

pub(super) fn view(s: &State, kit: &Kit, layer: &mut Vec<El>) -> El {
	picker::mount(s, kit, layer);
	col()
		.key("composer-dock")
		.w_full()
		.items_center()
		.px(12.0)
		.pb(12.0)
		.child(prompt(s, kit).max_w(DOCK_W))
}

fn location(s: &State, kit: &Kit) -> Option<El> {
	let w = &s.workspace;
	if w.project_name.is_empty() && w.project_path.is_empty() && w.branch.is_empty() {
		return None;
	}
	let mut tray = row()
		.key("draft-location")
		.w_full()
		.mt(8.0)
		.px(14.0)
		.h(30.0)
		.center_y()
		.gap(18.0);
	if !w.project_name.is_empty() {
		tray = tray.child(
			row()
				.center_y()
				.gap(6.0)
				.shrink()
				.min_w(0.0)
				.child(style::avatar(kit, &w.project_name))
				.child(
					text(w.project_name.clone())
						.font(UI)
						.color(kit.c.text_muted)
						.truncate()
						.shrink()
						.min_w(0.0),
				),
		);
	}
	if !w.project_path.is_empty() || !w.branch.is_empty() {
		let branch = if w.branch.is_empty() {
			"No branch"
		} else {
			&w.branch
		};
		tray = tray.child(
			row()
				.center_y()
				.gap(6.0)
				.shrink()
				.min_w(0.0)
				.child(
					icon(&icons::BRANCH, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(
					text(branch)
						.font(UI)
						.color(kit.c.text_muted)
						.truncate()
						.shrink()
						.min_w(0.0),
				),
		);
	}
	Some(
		tray
			.child(spacer())
			.children((!w.project_path.is_empty()).then(|| {
				text(w.project_path.clone())
					.font(UI)
					.color(kit.c.text_faint)
					.truncate()
					.shrink()
					.min_w(0.0)
			})),
	)
}

fn ready(s: &State) -> bool {
	!s.workspace.model_id.is_empty() && !s.closing && !s.switching
}

fn submit(s: &mut State, _: &mut Tx) {
	if ready(s) {
		s.send();
	}
}

fn retry_available(s: &State) -> bool {
	ready(s)
		&& !s.busy
		&& s
			.rows
			.iter()
			.rev()
			.find(|r| matches!(r.kind.as_str(), "error" | "assistant" | "user"))
			.is_some_and(|r| r.kind == "error")
		&& s.status != "Nothing to retry."
}

fn retry(s: &mut State, _: &mut Tx) {
	if retry_available(s) {
		s.emit_simple("retry");
	}
}

fn stop(s: &mut State, _: &mut Tx) {
	if s.busy && !s.closing {
		s.emit_simple("stop");
	}
}

fn prompt(s: &State, kit: &Kit) -> El {
	let w = &s.workspace;
	let starting = w.project_name.is_empty()
		&& w.project_path.is_empty()
		&& w.models.is_empty()
		&& w.model_id.is_empty();
	let placeholder = if s.switching {
		"Switching sessions…"
	} else if starting {
		if s.status.starts_with("Startup failed") {
			"Session could not start"
		} else {
			"Starting…"
		}
	} else if !ready(s) {
		if w.models.is_empty() {
			"No models available"
		} else {
			"Select a model to send"
		}
	} else {
		"Ask anything…"
	};
	let input = text_input(&s.composer, BODY.lh(20.0))
		.key("composer")
		.label_static("Prompt")
		.color(kit.c.text_base)
		.placeholder(placeholder, kit.c.text_faint)
		.caret(kit.c.text_base, kit.selection())
		.w_full()
		.wrap_anywhere()
		.dir(rune::Direction::Auto)
		.dir_by_paragraph()
		.on_edit(|s: &mut State| &mut s.composer)
		.on_input_key(|s: &mut State, event, tx| {
			if event.key != Key::Enter || event.mods != Mods::default() {
				return false;
			}
			if !tx.key_repeat() {
				submit(s, tx);
			}
			true
		});
	let input = auto_grow(input, 1, 7).px(16.0);
	let current_model = if !w.model_label.is_empty() {
		&w.model_label
	} else {
		&w.model_id
	};
	let model_label = if current_model.is_empty() {
		"Select model"
	} else {
		current_model
	};
	let mut model_content = row().min_w(0.0).shrink().center_y().gap(4.0);
	if !w.model_provider.is_empty() {
		model_content = model_content
			.child(
				text(w.model_provider.clone())
					.font(UI)
					.color(kit.c.text_faint)
					.truncate()
					.shrink()
					.min_w(0.0),
			)
			.child(text("/").font(UI).color(kit.c.text_faint));
	}
	model_content = model_content.child(
		text(model_label)
			.font(UI)
			.color(kit.c.text_muted)
			.truncate()
			.shrink()
			.min_w(0.0),
	);
	let model_title = if w.model_provider.is_empty() {
		format!("Model: {model_label}")
	} else {
		format!("Model: {} / {model_label}", w.model_provider)
	};
	let model = trigger(
		s,
		kit,
		Picker::Model,
		model_title,
		model_content,
		!s.closing && !s.switching && !starting,
	);
	let mut toolbar = row()
		.key("composer-toolbar")
		.w_full()
		.center_y()
		.px(8.0)
		.gap(4.0)
		.child(model);
	if !w.efforts.is_empty() {
		let effort = w.efforts.iter().find(|e| e.id == w.effort_id);
		let label = effort.map_or("Effort", |e| e.label.as_str());
		let title =
			effort.map_or_else(|| "Select effort".to_owned(), |e| format!("Effort: {}", e.label));
		toolbar = toolbar.child(trigger(
			s,
			kit,
			Picker::Effort,
			title,
			text(label)
				.font(UI)
				.color(kit.c.text_muted)
				.truncate()
				.shrink()
				.min_w(0.0),
			ready(s),
		));
	}
	let (key, title, glyph, enabled, action): (_, _, _, _, fn(&mut State, &mut Tx)) = if s.busy {
		("stop", "Stop", &icons::STOP, !s.closing, stop)
	} else {
		("send", "Send", &icons::ARROW_UP, ready(s) && !s.composer.text.trim().is_empty(), submit)
	};
	let button = IconButton::new(glyph)
		.variant(IconButtonVariant::Submit)
		.control_size(ControlSize::Large)
		.help(title)
		.disabled(!enabled)
		.on_press_tx(action)
		.build(kit)
		.key(key)
		.size(28.0, 28.0);
	let button = if enabled {
		enter(button, action)
	} else {
		button
	};
	toolbar = toolbar.child(spacer());
	if retry_available(s) {
		let retry_button = kit
			.interactive(
				row()
					.key("retry")
					.role("button")
					.label_static("Retry")
					.h(28.0)
					.px(8.0)
					.radius(6.0)
					.center_y()
					.focusable(true)
					.focus_ring(1.0, 1.0, kit.c.border_focus)
					.child(text("Retry").font(UI).color(kit.c.text_muted).a11y_hidden()),
			)
			.on_press_tx(retry);
		toolbar = toolbar.child(enter(retry_button, retry));
	}
	kit.elevate(
		col()
			.key("composer-box")
			.role("form")
			.w_full()
			.min_h(88.0)
			.radius(10.0)
			.fill(style::composer_fill(kit))
			.pt(16.0)
			.pb(8.0)
			.gap(16.0)
			.child(input)
			.child(toolbar.child(button)),
		&kit.elevation.raised,
	)
}

fn trigger(s: &State, kit: &Kit, picker: Picker, label: String, content: El, enabled: bool) -> El {
	let is_open = s.picker == Some(picker);
	let button = row()
		.key(picker.trigger())
		.role("button")
		.label(label)
		.expanded(is_open)
		.h(28.0)
		.px(8.0)
		.gap(4.0)
		.center_y()
		.radius(6.0)
		.min_w(0.0)
		.shrink()
		.child(content.a11y_hidden())
		.child(
			icon(&icons::CHEVRON_DOWN, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		);
	if enabled {
		let open = move |s: &mut State, tx: &mut Tx| picker::open(s, picker, tx);
		enter(
			kit.interactive(
				button
					.focusable(true)
					.focus_ring(1.0, 1.0, kit.c.border_focus),
			)
			.on_press_tx(open),
			open,
		)
	} else {
		button.disabled(true).opacity(0.6)
	}
}

fn enter(el: El, action: impl Fn(&mut State, &mut Tx) + 'static) -> El {
	el.on_key(move |s: &mut State, event, tx| {
		if event.key != Key::Enter || event.mods != Mods::default() {
			return false;
		}
		if !tx.key_repeat() {
			action(s, tx);
		}
		true
	})
}
