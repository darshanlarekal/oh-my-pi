use rune::{El, InputMode, ScrollSpec, TextEdit, col, el, icon, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};
use rune_theme_opencode::icons;

use super::{
	State,
	style::{CODE, DOCK_W, UI, UI_MED},
	timeline::activation_key,
};
use crate::{DesktopChoice, DesktopDialog, DesktopField};

pub(super) fn dock(s: &State, kit: &Kit) -> Option<El> {
	let dialog = s.dialog.as_ref()?;
	let permission = match dialog.fields.as_slice() {
		[field]
			if dialog.title == "Approve tool call"
				&& field.id == "decision"
				&& field.kind == "select" =>
		{
			Some(field)
		},
		_ => None,
	};
	let panel = match permission {
		Some(decision) => permission_panel(s, kit, dialog, decision),
		None => question_panel(s, kit, dialog),
	};
	Some(
		row()
			.key("dialog-focus")
			.role("region")
			.labelled_by("dialog-title")
			.w_full()
			.justify_center()
			.px(12.0)
			.pb(12.0)
			.child(panel),
	)
}

fn panel(kit: &Kit, body: El, footer: El) -> El {
	col()
		.key("dialog-panel")
		.w_full()
		.max_w(DOCK_W)
		.min_w(0.0)
		.radius(12.0)
		.fill(kit.c.bg_base)
		.border(1.0, kit.c.border_base)
		.clip_rounded(12.0)
		.child(body)
		.child(footer)
}

fn scrolling_body(dialog: &DesktopDialog, content: El) -> El {
	col()
		.key(format!("dialog-fields-{}", dialog.id))
		.w_full()
		.max_h(300.0)
		.min_h(0.0)
		.scroll(ScrollSpec::default())
		.scroll_edge_fade(8.0)
		.child(content)
}

fn footer(kit: &Kit) -> El {
	row()
		.key("dialog-actions")
		.w_full()
		.gap(8.0)
		.padding(8.0)
		.center_y()
		.flex_wrap()
		.fill(kit.c.layer_02)
}

fn error(s: &State, kit: &Kit) -> Option<El> {
	(!s.dialog_error.is_empty()).then(|| {
		text(s.dialog_error.as_str())
			.key("dialog-error")
			.role("alert")
			.font(UI)
			.color(kit.c.danger.fg)
			.w_full()
			.wrap_anywhere()
			.px(12.0)
			.py(6.0)
	})
}

fn title(value: &str, kit: &Kit) -> El {
	text(value)
		.key("dialog-title")
		.font(UI_MED)
		.color(kit.c.text_base)
		.min_w(0.0)
		.wrap_anywhere()
}

fn question_panel(s: &State, kit: &Kit, dialog: &DesktopDialog) -> El {
	let mut content = col().w_full().gap(12.0).padding(12.0);
	let initial = dialog
		.fields
		.iter()
		.position(|f| !matches!(f.kind.as_str(), "select" | "multi") || !f.options.is_empty());
	let heading = title(
		if dialog.title.is_empty() {
			"Question"
		} else {
			&dialog.title
		},
		kit,
	);
	content = content.child(if initial.is_none() {
		row()
			.key("dialog-initial")
			.focusable(true)
			.tab_index(-1)
			.focus_ring(2.0, 1.0, kit.c.border_focus)
			.role("group")
			.labelled_by("dialog-title")
			.child(heading)
	} else {
		heading
	});
	for (index, field) in dialog.fields.iter().enumerate() {
		content = content.child(field_view(
			s,
			kit,
			field,
			initial == Some(index),
			field.label != dialog.title,
		));
	}
	let cancel = button(kit, "dialog-cancel", "Dismiss", ButtonVariant::Ghost, State::cancel_dialog);
	let actions = footer(kit).child(cancel).child(spacer()).child(button(
		kit,
		"dialog-submit",
		"Submit",
		ButtonVariant::Submit,
		State::submit_dialog,
	));
	panel(
		kit,
		col()
			.w_full()
			.child(scrolling_body(dialog, content))
			.children(error(s, kit)),
		actions,
	)
}

fn permission_panel(s: &State, kit: &Kit, dialog: &DesktopDialog, decision: &DesktopField) -> El {
	let mut content = col()
		.w_full()
		.padding(12.0)
		.gap(10.0)
		.child(
			row()
				.key("dialog-initial")
				.w_full()
				.gap(8.0)
				.center_y()
				.focusable(true)
				.tab_index(-1)
				.focus_ring(2.0, 1.0, kit.c.border_focus)
				.role("group")
				.labelled_by("dialog-title")
				.child(
					icon(&icons::WARNING, 18.0)
						.color(kit.c.warning.icon)
						.a11y_hidden(),
				)
				.child(title("Permission required", kit)),
		)
		.child(
			text(decision.label.as_str())
				.font(CODE)
				.color(kit.c.text_base)
				.pl(26.0)
				.w_full()
				.wrap_anywhere()
				.selectable(true),
		);
	let grants = decision
		.options
		.iter()
		.filter(|option| !matches!(option.id.as_str(), "deny" | "session" | "once"));
	let mut grants = grants.peekable();
	if grants.peek().is_some() {
		let mut group = col()
			.key("permission-grants")
			.role("group")
			.label("Scoped permissions")
			.w_full()
			.gap(4.0)
			.pl(26.0)
			.child(
				text("Scoped permissions")
					.font(UI_MED)
					.color(kit.c.text_muted),
			);
		for option in grants {
			group = group.child(pressable(
				row()
					.key(option.id.clone())
					.role("button")
					.label(option.label.clone())
					.w_full()
					.min_h(28.0)
					.px(8.0)
					.py(4.0)
					.radius(6.0)
					.border(1.0, kit.c.border_muted)
					.center_y()
					.child(
						text(option.label.as_str())
							.font(UI)
							.color(kit.c.text_base)
							.w_full()
							.wrap_anywhere()
							.a11y_hidden(),
					),
				kit,
				decide(dialog, option),
			));
		}
		content = content.child(group);
	}
	let mut actions = footer(kit).justify_end();
	for (id, variant, key) in [
		("deny", ButtonVariant::Ghost, "dialog-cancel"),
		("session", ButtonVariant::Neutral, "permission-session"),
		("once", ButtonVariant::Submit, "permission-once"),
	] {
		if let Some(option) = decision.options.iter().find(|option| option.id == id) {
			actions = actions.child(button(kit, key, &option.label, variant, decide(dialog, option)));
		}
	}
	panel(
		kit,
		col()
			.w_full()
			.child(scrolling_body(dialog, content))
			.children(error(s, kit)),
		actions,
	)
}

fn decide(dialog: &DesktopDialog, option: &DesktopChoice) -> impl Fn(&mut State) + Clone + 'static {
	let id = dialog.id.clone();
	let decision = option.id.clone();
	move |s| {
		if s.dialog.as_ref().is_some_and(|dialog| dialog.id == id) {
			s.toggle_option("decision", &decision);
			s.submit_dialog();
		}
	}
}

fn button(
	kit: &Kit,
	key: &str,
	label: &str,
	variant: ButtonVariant,
	activate: impl Fn(&mut State) + Clone + 'static,
) -> El {
	Button::new(label)
		.variant(variant)
		.on_press(activate.clone())
		.build(kit)
		.key(key)
		.on_key(move |s: &mut State, event, _| {
			if activation_key(&event.key) {
				activate(s);
				true
			} else {
				false
			}
		})
}

fn pressable(node: El, kit: &Kit, activate: impl Fn(&mut State) + Clone + 'static) -> El {
	node
		.focusable(true)
		.focus_ring(2.0, 1.0, kit.c.border_focus)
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
}

fn choice_row(
	kit: &Kit,
	label: &str,
	checked: bool,
	multi: bool,
	key: String,
	activate: impl Fn(&mut State) + Clone + 'static,
) -> El {
	let radius = if multi { 4.0 } else { 8.0 };
	let mut marker = el()
		.size(16.0, 16.0)
		.radius(radius)
		.center()
		.a11y_hidden()
		.border(
			1.0,
			if checked {
				kit.c.text_base
			} else {
				kit.c.border_strong
			},
		);
	if checked {
		marker = marker.child(
			el()
				.size(8.0, 8.0)
				.radius(radius / 2.0)
				.fill(kit.c.text_base),
		);
	}
	pressable(
		row()
			.key(key)
			.role(if multi { "checkbox" } else { "radio" })
			.label(label)
			.checked(checked)
			.w_full()
			.min_h(34.0)
			.px(8.0)
			.py(6.0)
			.gap(8.0)
			.center_y()
			.radius(6.0)
			.border(
				1.0,
				if checked {
					kit.c.border_strong
				} else {
					kit.c.border_muted
				},
			)
			.fill(if checked {
				kit.c.layer_02
			} else {
				kit.c.bg_base
			})
			.child(marker)
			.child(
				text(label)
					.font(UI)
					.color(kit.c.text_base)
					.grow(1.0)
					.min_w(0.0)
					.wrap_anywhere()
					.a11y_hidden(),
			),
		kit,
		activate,
	)
}

fn field_view(s: &State, kit: &Kit, field: &DesktopField, initial: bool, show_label: bool) -> El {
	let id = &field.id;
	let mut view = col()
		.key(format!("field-{id}"))
		.w_full()
		.min_w(0.0)
		.gap(6.0);
	if show_label && field.kind != "checkbox" {
		view = view.child(
			text(field.label.as_str())
				.font(UI_MED)
				.color(kit.c.text_base)
				.w_full()
				.wrap_anywhere(),
		);
	}
	let key = |prefix: &str| {
		if initial {
			"dialog-initial".to_owned()
		} else {
			format!("{prefix}-{id}")
		}
	};
	let control = match field.kind.as_str() {
		"select" | "multi" => {
			let multi = field.kind == "multi";
			let mut options = col()
				.key("options")
				.role(if multi { "group" } else { "radiogroup" })
				.label(field.label.clone())
				.w_full()
				.gap(6.0)
				.child(
					text(if multi {
						"Select all that apply"
					} else {
						"Select one answer"
					})
					.font(UI)
					.color(kit.c.text_muted),
				);
			for (index, option) in field.options.iter().enumerate() {
				let option_key = if initial && index == 0 {
					"dialog-initial".to_owned()
				} else {
					format!("option-{id}-{}", option.id)
				};
				let checked = s.chosen(id, &option.id);
				let field_id = id.clone();
				let option_id = option.id.clone();
				options = options.child(choice_row(
					kit,
					&option.label,
					checked,
					multi,
					option_key,
					move |s| s.toggle_option(&field_id, &option_id),
				));
			}
			options
		},
		"checkbox" => {
			let field_id = id.clone();
			choice_row(kit, &field.label, s.checked(id), true, key("checkbox"), move |s| {
				s.toggle_checkbox(&field_id)
			})
		},
		_ => {
			let empty = TextEdit::new("");
			let field_id = id.clone();
			let mut input = TextInput::new(s.editor(id).unwrap_or(&empty))
				.width(None)
				.label(field.label.clone())
				.on_edit(move |s: &mut State| s.editor_mut(&field_id))
				.on_change(|s: &mut State, _| s.emit_edit())
				.on_submit(|s: &mut State, _| s.submit_dialog());
			if field.kind == "password" {
				input = input.secure();
			} else if field.kind == "number" {
				input = input.input_mode(InputMode::Decimal);
			}
			input.build(kit).key(key("input"))
		},
	};
	view.child(control)
}
