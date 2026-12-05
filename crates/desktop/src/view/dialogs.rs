use rune::{
	El, InputMode, Key, KeyEvent, Mods, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer, text,
};
use rune_kit::{Button, ButtonVariant, Kit, Markdown, MarkdownStyle, TextArea, TextInput};
use rune_theme_opencode::icons;

use super::{
	State,
	style::{CODE, DOCK_W, UI, UI_MED},
	timeline::activation_key,
};
use crate::{DesktopChoice, DesktopDialog, DesktopField};

pub(super) fn dock(s: &State, kit: &Kit) -> Option<El> {
	let dialog = s.dialog.as_ref()?;
	let panel = match dialog.fields.as_slice() {
		[preview, decision] if preview.kind == "markdown" && decision.id == "decision" => {
			plan_panel(s, kit, dialog, preview, decision)
		},
		[decision]
			if dialog.title == "Approve tool call"
				&& decision.id == "decision"
				&& decision.kind == "select" =>
		{
			permission_panel(s, kit, dialog, decision)
		},
		_ => question_panel(s, kit, dialog),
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

/// A field the question dock can focus and take Enter on.
fn focusable_field(field: &DesktopField) -> bool {
	field.kind != "markdown"
		&& (!matches!(field.kind.as_str(), "select" | "multi") || !field.options.is_empty())
}

/// Fields that can take keyboard focus, in display order.
fn focusable_field_indexes(dialog: &DesktopDialog) -> Vec<usize> {
	dialog
		.fields
		.iter()
		.enumerate()
		.filter(|(_, field)| focusable_field(field))
		.map(|(index, _)| index)
		.collect()
}

fn submits_on_enter(s: &State) -> bool {
	s.workspace.preferences.question_submit != "mod-enter"
}

#[derive(Clone, Copy)]
enum QuestionEnter {
	Advance,
	Submit,
}

/// The desktop convention: Enter advances; the primary shortcut submits.
/// Shift+Enter stays with the field for a line break.
fn question_enter_action(event: &KeyEvent) -> Option<QuestionEnter> {
	if event.key != Key::Enter {
		return None;
	}
	let mods = event.mods;
	if mods == Mods::default() {
		Some(QuestionEnter::Advance)
	} else if (mods.cmd || mods.ctrl) && !mods.shift && !mods.alt {
		Some(QuestionEnter::Submit)
	} else {
		None
	}
}

/// The control key the next Enter should focus for a field.
fn field_control_key(
	s: &State,
	dialog: &DesktopDialog,
	field_index: usize,
	initial: Option<usize>,
) -> String {
	let Some(field) = dialog.fields.get(field_index) else {
		return "dialog-initial".to_owned();
	};
	if initial == Some(field_index) {
		return "dialog-initial".to_owned();
	}
	match field.kind.as_str() {
		"select" | "multi" => {
			let option = field
				.options
				.iter()
				.find(|option| s.chosen(&field.id, &option.id))
				.or_else(|| field.options.first());
			option.map_or_else(
				|| format!("field-{}", field.id),
				|option| format!("option-{}-{}", field.id, option.id),
			)
		},
		"checkbox" => format!("checkbox-{}", field.id),
		_ => format!("input-{}", field.id),
	}
}

/// Plain Enter selects the focused radio or multi option so the last field
/// submits its displayed value. A standalone checkbox only changes through
/// Space or a click; the primary shortcut submits current values without
/// activating anything.
fn question_activate(s: &mut State, field_index: usize, focused: Option<&str>) {
	let action = {
		let Some(dialog) = s.dialog.as_ref() else {
			return;
		};
		let Some(field) = dialog.fields.get(field_index) else {
			return;
		};
		match field.kind.as_str() {
			"select" | "multi" => {
				let prefix = format!("option-{}-", field.id);
				focused
					.and_then(|key| {
						if key == "dialog-initial" {
							field.options.first().map(|option| option.id.clone())
						} else {
							key.strip_prefix(&prefix).map(str::to_owned)
						}
					})
					.filter(|option| field.options.iter().any(|choice| choice.id == *option))
					.map(|option| (field.id.clone(), option))
			},
			_ => None,
		}
	};
	if let Some((field, option)) = action
		&& !s.chosen(&field, &option)
	{
		s.toggle_option(&field, &option);
	}
}

fn question_advance(s: &mut State, tx: &mut Tx, field_index: usize) {
	let (next, submit) = {
		let Some(dialog) = s.dialog.as_ref() else {
			return;
		};
		let focusable = focusable_field_indexes(dialog);
		let Some(position) = focusable.iter().position(|index| *index == field_index) else {
			return;
		};
		let next = focusable.get(position + 1).copied();
		let submit = next.is_none() && submits_on_enter(s);
		let key = next.map(|index| field_control_key(s, dialog, index, focusable.first().copied()));
		(key, submit)
	};
	if submit {
		s.submit_dialog();
	} else if let Some(key) = next {
		tx.focus(key, true);
	}
}

fn question_key(s: &mut State, event: &KeyEvent, tx: &mut Tx, field_index: usize) -> bool {
	let Some(action) = question_enter_action(event) else {
		return false;
	};
	if !tx.key_repeat() {
		match action {
			QuestionEnter::Submit => s.submit_dialog(),
			QuestionEnter::Advance => {
				let focused = tx.focused().map(str::to_owned);
				question_activate(s, field_index, focused.as_deref());
				question_advance(s, tx, field_index);
			},
		}
	}
	true
}

fn question_panel(s: &State, kit: &Kit, dialog: &DesktopDialog) -> El {
	let mut content = col().w_full().gap(12.0).padding(12.0);
	let initial = dialog.fields.iter().position(focusable_field);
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
		content =
			content.child(field_view(s, kit, field, index, initial, field.label != dialog.title));
	}
	let actions = if dialog.fields.iter().all(|field| field.kind == "markdown") {
		footer(kit).justify_end().child(button(
			kit,
			"dialog-cancel",
			"Close",
			ButtonVariant::Neutral,
			State::cancel_dialog,
		))
	} else {
		let cancel =
			button(kit, "dialog-cancel", "Dismiss", ButtonVariant::Ghost, State::cancel_dialog);
		footer(kit).child(cancel).child(spacer()).child(button(
			kit,
			"dialog-submit",
			"Submit",
			ButtonVariant::Submit,
			State::submit_dialog,
		))
	};
	panel(
		kit,
		col()
			.w_full()
			.child(scrolling_body(dialog, content))
			.children(error(s, kit)),
		actions,
	)
}

fn plan_panel(
	s: &State,
	kit: &Kit,
	dialog: &DesktopDialog,
	preview: &DesktopField,
	decision: &DesktopField,
) -> El {
	let heading = col()
		.key("dialog-initial")
		.focusable(true)
		.tab_index(-1)
		.focus_ring(2.0, 1.0, kit.c.border_focus)
		.labelled_by("dialog-title")
		.w_full()
		.padding(12.0)
		.gap(4.0)
		.child(title(&dialog.title, kit))
		.child(
			text(preview.label.as_str())
				.font(CODE)
				.color(kit.c.text_muted)
				.w_full()
				.wrap_anywhere(),
		);
	let markdown = Markdown::new(preview.value.as_str())
		.style(
			MarkdownStyle::from_kit(kit)
				.body_font(UI)
				.code_block_font(CODE),
		)
		.wrap_anywhere(true)
		.wrap_code(true)
		.scroll_wide(true)
		.selectable(true)
		.build(kit)
		.w_full()
		.min_w(0.0);
	let body = col()
		.w_full()
		.child(heading)
		.child(
			scrolling_body(dialog, col().w_full().px(12.0).pb(12.0).child(markdown))
				.focusable(true)
				.label_static("Plan preview")
				.focus_ring(2.0, 1.0, kit.c.border_focus),
		)
		.children(error(s, kit));
	let actions = footer(kit)
		.child(spacer())
		.children(decision.options.iter().map(|option| {
			let approve = option.id == "approve";
			button(
				kit,
				if approve {
					"dialog-submit"
				} else {
					"dialog-cancel"
				},
				&option.label,
				if approve {
					ButtonVariant::Submit
				} else {
					ButtonVariant::Ghost
				},
				decide(dialog, option),
			)
		}));
	panel(kit, body, actions)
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
			.focus_selected(checked)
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

fn field_view(
	s: &State,
	kit: &Kit,
	field: &DesktopField,
	field_index: usize,
	initial: Option<usize>,
	show_label: bool,
) -> El {
	let id = &field.id;
	let first_control = initial == Some(field_index);
	let mut view = col()
		.key(format!("field-{id}"))
		.w_full()
		.min_w(0.0)
		.gap(6.0);
	if show_label && !field.label.is_empty() && field.kind != "checkbox" {
		view = view.child(
			text(field.label.as_str())
				.font(UI_MED)
				.color(kit.c.text_base)
				.w_full()
				.wrap_anywhere(),
		);
	}
	let key = |prefix: &str| {
		if first_control {
			"dialog-initial".to_owned()
		} else {
			format!("{prefix}-{id}")
		}
	};
	let interactive = focusable_field(field);
	let control = match field.kind.as_str() {
		"markdown" => Markdown::new(field.value.as_str())
			.style(
				MarkdownStyle::from_kit(kit)
					.body_font(UI)
					.code_block_font(CODE),
			)
			.wrap_anywhere(true)
			.wrap_code(true)
			.selectable(true)
			.build(kit)
			.w_full()
			.min_w(0.0),
		"select" | "multi" => {
			let multi = field.kind == "multi";
			let mut options = col()
				.key("options")
				.role(if multi { "group" } else { "radiogroup" })
				.label(field.label.clone())
				.w_full()
				.gap(6.0)
				.focus_group()
				.child(
					text(if multi {
						"Select all that apply"
					} else {
						"Select one answer"
					})
					.font(UI)
					.color(kit.c.text_muted),
				);
			for (option_index, option) in field.options.iter().enumerate() {
				let option_key = if first_control && option_index == 0 {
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
		"textarea" => {
			let empty = TextEdit::new("");
			let field_id = id.clone();
			TextArea::new(s.editor(id).unwrap_or(&empty))
				.width(None)
				.auto_grow(2, 6)
				.label(field.label.clone())
				.on_edit(move |s: &mut State| s.editor_mut(&field_id))
				.on_change(|s: &mut State, _| s.emit_edit())
				.on_submit(|s: &mut State, _| s.submit_dialog())
				.build(kit)
				.key(key("input"))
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
	let view = if interactive {
		view.on_key_preview(move |s: &mut State, event, tx| question_key(s, event, tx, field_index))
	} else {
		view
	};
	view.child(control)
}

#[cfg(test)]
mod tests {
	use rune::{Env, Key, KeyEvent, Mods, Runtime};

	use super::*;

	fn field(id: &str, label: &str, kind: &str) -> DesktopField {
		DesktopField {
			id: id.into(),
			label: label.into(),
			kind: kind.into(),
			..DesktopField::default()
		}
	}

	fn question(fields: Vec<DesktopField>) -> DesktopDialog {
		DesktopDialog { id: "question".into(), title: "Deploy".into(), fields }
	}

	fn runtime(state: State) -> Runtime<State> {
		let mut rt = Runtime::new(state, super::super::view, (720.0, 640.0), Env::new(true, 1.0));
		rt.poll = Some(super::super::apply_window_requests);
		rt.frame(0.0);
		rt
	}

	fn press(rt: &mut Runtime<State>, key: Key) {
		rt.key(KeyEvent { key, mods: Mods::default() });
		rt.frame(0.0);
	}

	#[test]
	fn enter_from_a_focused_text_field_submits_the_last_question_field() {
		let mut state = State::default();
		state.set_dialog(Some(question(vec![DesktopField {
			required: true,
			..field("branch", "Branch", "text")
		}])));
		let mut rt = runtime(state);
		press(&mut rt, Key::Enter);
		assert_eq!(rt.state.dialog_error, "Branch is required.");
	}

	#[test]
	fn enter_advances_through_fields_before_submitting_the_last() {
		let mut state = State::default();
		state.set_dialog(Some(question(vec![
			DesktopField { required: true, ..field("first", "First", "text") },
			DesktopField { required: true, ..field("second", "Second", "text") },
		])));
		let mut rt = runtime(state);
		press(&mut rt, Key::Text("one".into()));
		assert_eq!(rt.state.editor("first").unwrap().text, "one");
		press(&mut rt, Key::Enter);
		assert!(rt.state.dialog_error.is_empty(), "the first field advances");
		press(&mut rt, Key::Enter);
		assert_eq!(rt.state.dialog_error, "Second is required.");
	}

	#[test]
	fn mod_enter_mode_requires_the_primary_shortcut() {
		let mut state = State::default();
		state.workspace.preferences.question_submit = "mod-enter".into();
		state.set_dialog(Some(question(vec![DesktopField {
			required: true,
			..field("branch", "Branch", "text")
		}])));
		let mut rt = runtime(state);
		press(&mut rt, Key::Enter);
		assert!(rt.state.dialog_error.is_empty(), "plain Return only advances");
		rt.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ..Mods::default() } });
		rt.frame(0.0);
		assert_eq!(rt.state.dialog_error, "Branch is required.");
	}

	#[test]
	fn a_choice_takes_space_and_enter_without_an_accidental_submit() {
		let mut state = State::default();
		state.set_dialog(Some(question(vec![
			DesktopField {
				options: vec![DesktopChoice { id: "a".into(), label: "Alpha".into() }, DesktopChoice {
					id:    "b".into(),
					label: "Beta".into(),
				}],
				required: true,
				..field("choice", "Choice", "select")
			},
			DesktopField { required: true, ..field("note", "Note", "text") },
		])));
		let mut rt = runtime(state);
		press(&mut rt, Key::Text(" ".into()));
		assert!(rt.state.chosen("choice", "a"), "Space selects the focused option");
		assert!(rt.state.dialog_error.is_empty(), "Space never submits");
		press(&mut rt, Key::Enter);
		assert!(rt.state.dialog_error.is_empty(), "Enter selects and advances");
		press(&mut rt, Key::Enter);
		assert_eq!(rt.state.dialog_error, "Note is required.");
	}

	#[test]
	fn enter_selects_the_focused_choice_before_advancing() {
		let mut state = State::default();
		state.set_dialog(Some(question(vec![
			DesktopField {
				options: vec![DesktopChoice { id: "a".into(), label: "Alpha".into() }, DesktopChoice {
					id:    "b".into(),
					label: "Beta".into(),
				}],
				required: true,
				..field("choice", "Choice", "multi")
			},
			DesktopField { required: true, ..field("note", "Note", "text") },
		])));
		let mut rt = runtime(state);
		press(&mut rt, Key::Enter);
		assert!(rt.state.chosen("choice", "a"), "Enter takes the focused option");
		assert!(rt.state.dialog_error.is_empty(), "Enter advances instead of submitting");
	}

	#[test]
	fn enter_does_not_consent_through_a_checkbox() {
		let mut state = State::default();
		state.set_dialog(Some(question(vec![
			DesktopField { ..field("consent", "Consent", "checkbox") },
			DesktopField { required: true, ..field("note", "Note", "text") },
		])));
		let mut rt = runtime(state);
		rt.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ..Mods::default() } });
		rt.frame(0.0);
		assert!(!rt.state.checked("consent"), "Ctrl+Enter submits without checking");
		assert_eq!(rt.state.dialog_error, "Note is required.");

		rt.state.dialog_error.clear();
		rt.update(|_, tx| tx.focus("dialog-initial", true));
		rt.frame(0.0);
		press(&mut rt, Key::Enter);
		assert!(!rt.state.checked("consent"), "Enter only advances");
		assert!(rt.state.dialog_error.is_empty());

		rt.update(|_, tx| tx.focus("dialog-initial", true));
		rt.frame(0.0);
		press(&mut rt, Key::Text(" ".into()));
		assert!(rt.state.checked("consent"), "Space is the deliberate toggle");
	}

	#[test]
	fn shift_enter_keeps_a_line_break_in_a_textarea_question() {
		let mut state = State::default();
		state.set_dialog(Some(question(vec![
			DesktopField { required: true, ..field("notes", "Notes", "textarea") },
			DesktopField { required: true, ..field("note", "Note", "text") },
		])));
		let mut rt = runtime(state);
		press(&mut rt, Key::Text("a".into()));
		rt.key(KeyEvent { key: Key::Enter, mods: Mods { shift: true, ..Mods::default() } });
		rt.frame(0.0);
		press(&mut rt, Key::Text("b".into()));
		assert_eq!(rt.state.editor("notes").unwrap().text, "a\nb");
		assert!(rt.state.dialog_error.is_empty());
		press(&mut rt, Key::Enter);
		assert!(rt.state.dialog_error.is_empty(), "Enter advances from the textarea");
		press(&mut rt, Key::Enter);
		assert_eq!(rt.state.dialog_error, "Note is required.");
	}
}
