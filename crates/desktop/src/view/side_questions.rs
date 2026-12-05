use std::collections::HashSet;

use rune::{
	Current, El, GrowthSpec, Icon, Key, Mods, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer,
	text, text_input,
};
use rune_kit::{Kit, Markdown, MarkdownStyle};
use rune_theme_opencode::icons;

use super::{
	State, browser, navigation,
	style::{BODY, UI, UI_MED},
	workspace,
};
use crate::{
	DesktopAnswer, DesktopSideQuestionTopic, DesktopSideQuestionTurn, DesktopSideQuestionUpdate,
};

const TRIGGER: &str = "side-questions-trigger";
const INPUT: &str = "side-question-input";
const TOPICS: &str = "side-question-topics";

pub(super) struct Pane {
	open:     bool,
	loaded:   bool,
	loading:  bool,
	browse:   bool,
	sending:  bool,
	input:    TextEdit,
	selected: Option<String>,
	running:  Option<String>,
	unread:   HashSet<String>,
	topics:   Vec<DesktopSideQuestionTopic>,
	error:    String,
}

impl Default for Pane {
	fn default() -> Self {
		Self {
			open:     false,
			loaded:   false,
			loading:  false,
			browse:   false,
			sending:  false,
			input:    TextEdit::new(""),
			selected: None,
			running:  None,
			unread:   HashSet::new(),
			topics:   Vec::new(),
			error:    String::new(),
		}
	}
}

impl Pane {
	pub(super) fn is_open(&self) -> bool {
		self.open
	}

	pub(super) fn is_running(&self) -> bool {
		self.sending || self.running.is_some()
	}

	pub(super) fn is_unread(&self) -> bool {
		!self.unread.is_empty()
	}

	pub(super) fn hide(&mut self) {
		self.open = false;
	}

	fn mark_read(&mut self) {
		if self.open
			&& !self.browse
			&& let Some(id) = &self.selected
		{
			self.unread.remove(id);
		}
	}

	fn select(&mut self, id: Option<String>) {
		self.selected = id;
		self.browse = false;
		self.error.clear();
	}

	fn accept(&mut self, topic: DesktopSideQuestionTopic, visible: bool) {
		let running = topic
			.turns
			.last()
			.is_some_and(|turn| turn.status == "running");
		if running {
			self.running = Some(topic.id.clone());
		} else if self.running.as_ref() == Some(&topic.id) {
			self.running = None;
			let seen =
				visible && self.open && !self.browse && self.selected.as_ref() == Some(&topic.id);
			if !seen
				&& topic
					.turns
					.last()
					.is_some_and(|turn| turn.status != "cancelled" || !turn.answer.is_empty())
			{
				self.unread.insert(topic.id.clone());
			}
		}
		if let Some(slot) = self.topics.iter_mut().find(|old| old.id == topic.id) {
			*slot = topic;
		} else {
			self.topics.insert(0, topic);
		}
	}
}

fn visible(s: &State) -> bool {
	s.focused
		&& s.settings.is_none()
		&& s.automations.is_none()
		&& !s.navigation.home
		&& s.dialog.is_none()
		&& !s.find.visible
		&& s.palette.is_none()
}

pub(super) fn mark_read(s: &mut State) {
	if visible(s) {
		s.side_questions.mark_read();
	}
}

pub(super) fn apply(s: &mut State, tab: &str, update: DesktopSideQuestionUpdate) {
	let current = s.workspace.tab_id.as_deref() == Some(tab);
	let visible = current && visible(s);
	let pane = if current {
		&mut s.side_questions
	} else if let Some(draft) = s.drafts.get_mut(tab) {
		&mut draft.side_questions
	} else {
		return;
	};
	match update.kind.as_str() {
		"history" => {
			pane.loading = false;
			if let Some(error) = update.error {
				pane.error = error;
				return;
			}
			for topic in update.topics.unwrap_or_default() {
				if !pane.topics.iter().any(|live| live.id == topic.id) {
					pane.topics.push(topic);
				}
			}
			if !pane.loaded && pane.selected.is_none() {
				pane.selected = pane.topics.first().map(|topic| topic.id.clone());
			}
			pane.loaded = true;
		},
		"topic" => {
			if let Some(topic) = update.topic {
				pane.accept(topic, visible);
			}
		},
		"delta" => {
			if pane.running == update.topic_id
				&& let (Some(id), Some(delta)) = (update.topic_id, update.text)
				&& let Some(turn) = pane
					.topics
					.iter_mut()
					.find(|topic| topic.id == id)
					.and_then(|topic| topic.turns.last_mut())
			{
				turn.answer.push_str(&delta);
			}
		},
		"submitted" => {
			pane.sending = false;
			if let Some(error) = update.error {
				pane.error = error;
			} else {
				pane.input.replace_text("");
				pane.select(update.topic_id);
			}
		},
		"open" => {
			if update.topic_id.is_some() {
				pane.select(update.topic_id);
			}
			pane.open = true;
			if current && !s.navigation.home && s.settings.is_none() && s.automations.is_none() {
				reveal(s);
				if visible {
					s.pending_focus = Some(INPUT);
				}
			}
		},
		"notice" => pane.error = update.error.unwrap_or_default(),
		"reset" => *pane = Pane::default(),
		"stopped" => {
			pane.sending = false;
			pane.loading = false;
			if let Some(id) = pane.running.take()
				&& let Some(turn) = pane
					.topics
					.iter_mut()
					.find(|topic| topic.id == id)
					.and_then(|topic| topic.turns.last_mut())
			{
				turn.status = "error".into();
				turn.error.clone_from(&update.error);
			}
			pane.error = update.error.unwrap_or_default();
		},
		_ => {},
	}
}

pub(super) fn reveal(s: &mut State) {
	browser::hide(s);
	s.context_panel.hide();
	workspace::hide(s);
	s.find.visible = false;
	if !s.side_questions.loaded && !s.side_questions.loading {
		s.side_questions.loading = true;
		s.emit_simple("btw-history");
	}
	mark_read(s);
}

pub(super) fn open(s: &mut State, tx: &mut Tx) {
	if navigation::transition_blocked(s)
		|| s.workspace.remote.is_some()
		|| s.navigation.home
		|| s.settings.is_some()
	{
		return;
	}
	s.side_questions.open = true;
	reveal(s);
	tx.focus_when_shown(
		if s.side_questions.browse {
			TOPICS
		} else {
			INPUT
		},
		tx.by_keys(),
	);
}

fn close(s: &mut State, tx: &mut Tx) {
	s.side_questions.hide();
	tx.focus_when_shown(TRIGGER, tx.by_keys());
}

pub(super) fn button(s: &State, kit: &Kit) -> El {
	let pane = &s.side_questions;
	let label = if pane.is_unread() {
		"Side questions (unread)"
	} else {
		"Side questions"
	};
	let trigger = icon_button(kit, TRIGGER, label, &icons::COMMENT)
		.children(pane.is_unread().then(|| dot(kit).absolute(21.0, 5.0)))
		.expanded(pane.open)
		.controls("side-questions-pane")
		.on_press_tx(|s: &mut State, tx| {
			if s.side_questions.open {
				close(s, tx);
			} else {
				open(s, tx);
			}
		});
	navigation::transition_button(
		if pane.open {
			trigger.fill(kit.c.layer_01)
		} else {
			trigger
		},
		s,
	)
}

pub(super) fn view(s: &State, kit: &Kit, width: f32) -> Option<El> {
	let pane = &s.side_questions;
	if !pane.open {
		return None;
	}
	let pad = if width < 340.0 { 8.0 } else { 12.0 };
	let header = row()
		.w_full()
		.h(44.0)
		.px(pad)
		.gap(4.0)
		.center_y()
		.child(
			text("Side questions")
				.font(UI_MED)
				.color(kit.c.text_base)
				.shrink()
				.truncate(),
		)
		.child(spacer())
		.child(
			navigation::button(kit, TOPICS)
				.h(28.0)
				.px(8.0)
				.gap(5.0)
				.label_static("Browse side question topics")
				.expanded(pane.browse)
				.child(text("Topics").font(UI).color(kit.c.text_base))
				.children(pane.is_unread().then(|| dot(kit)))
				.on_press_tx(|s: &mut State, tx| {
					s.side_questions.browse = !s.side_questions.browse;
					if !s.side_questions.browse {
						mark_read(s);
						tx.focus_when_shown(INPUT, tx.by_keys());
					}
				}),
		)
		.child(
			icon_button(kit, "side-question-new", "New side question", &icons::PLUS)
				.disabled(pane.sending || pane.loading)
				.on_press_tx(|s: &mut State, tx| select(s, tx, None)),
		)
		.child(
			icon_button(kit, "side-question-close", "Close side questions", &icons::CLOSE)
				.on_press_tx(close),
		);
	let mut panel = col()
		.key("side-questions-pane")
		.role("region")
		.label_static("Side questions")
		.w_full()
		.min_h(0.0)
		.grow(1.0)
		.min_w(0.0)
		.fill(kit.c.bg_base)
		.child(header)
		.child(rule(kit));
	if pane.browse {
		panel = panel.child(topic_list(pane, kit, pad));
	} else {
		let topic = pane
			.selected
			.as_ref()
			.and_then(|id| pane.topics.iter().find(|topic| &topic.id == id));
		panel = panel
			.child(thread(topic, pane.loading, kit, pad, s.workspace.preferences.wrap_code))
			.child(rule(kit))
			.child(editor(s, kit, pad));
	}
	if !pane.error.is_empty() {
		let error = text(pane.error.as_str())
			.role("alert")
			.font(UI)
			.color(kit.c.warning.fg)
			.wrap_anywhere();
		panel = panel.child(col().px(pad).py(6.0).gap(4.0).child(error).children(
			(!pane.loaded && !pane.loading).then(|| {
				navigation::button(kit, "retry-side-history")
					.label_static("Retry loading side question topics")
					.self_start()
					.h(28.0)
					.px(7.0)
					.child(text("Retry loading topics").font(UI).color(kit.c.text_base))
					.on_press_tx(|s: &mut State, _| {
						s.side_questions.error.clear();
						reveal(s);
					})
			}),
		));
	}
	Some(panel.on_key_preview(|s: &mut State, event, tx| {
		if event.key != Key::Escape || event.mods != Mods::default() || tx.key_repeat() {
			return false;
		}
		close(s, tx);
		true
	}))
}

fn topic_list(pane: &Pane, kit: &Kit, pad: f32) -> El {
	let mut list = col()
		.key("side-question-topic-list")
		.w_full()
		.min_h(0.0)
		.grow(1.0)
		.padding(pad)
		.gap(2.0)
		.scroll(ScrollSpec::default());
	if pane.topics.is_empty() {
		return list.child(quiet(
			kit,
			if pane.loading {
				"Loading topics…"
			} else {
				"No side questions yet."
			},
		));
	}
	let dark = kit.dark;
	list = list.child(
		col()
			.key("side-question-topic-rows")
			.w_full()
			.gap(2.0)
			.growth(GrowthSpec::default())
			.virtual_rows(
				pane.topics.len(),
				36.0,
				|s: &State, index| {
					format!("side-question-topic:{}", s.side_questions.topics[index].id).into()
				},
				move |s: &State, index| {
					let pane = &s.side_questions;
					let topic = &pane.topics[index];
					let kit = rune_theme_opencode::kit(dark);
					let id = topic.id.as_str();
					let button = navigation::button(kit, format!("side-question-topic:{id}"))
						.w_full()
						.h(34.0)
						.px(8.0)
						.gap(6.0)
						.label(topic.title.as_str())
						.help(topic.title.as_str())
						.disabled(pane.sending)
						.children(pane.unread.contains(id).then(|| dot(kit)))
						.child(
							text(topic.title.as_str())
								.font(UI)
								.color(kit.c.text_base)
								.truncate()
								.shrink()
								.min_w(0.0),
						)
						.on_press_tx({
							let id = id.to_owned();
							move |s: &mut State, tx| select(s, tx, Some(id.clone()))
						});
					if pane.selected.as_deref() == Some(id) {
						button.fill(kit.c.hover).current(Current::Page)
					} else {
						button
					}
				},
			),
	);
	list
}

fn select(s: &mut State, tx: &mut Tx, id: Option<String>) {
	s.side_questions.select(id);
	mark_read(s);
	tx.focus_when_shown(INPUT, tx.by_keys());
}

fn thread(
	topic: Option<&DesktopSideQuestionTopic>,
	loading: bool,
	kit: &Kit,
	pad: f32,
	wrap_code: bool,
) -> El {
	let mut body = col()
		.key(topic.map_or_else(
			|| "side-question-blank".into(),
			|topic| format!("side-question-thread:{}", topic.id),
		))
		.w_full()
		.min_h(0.0)
		.min_w(0.0)
		.grow(1.0)
		.padding(pad)
		.gap(14.0)
		.scroll(ScrollSpec::stick_bottom());
	if let Some(topic) = topic {
		for turn in &topic.turns {
			body = body.child(turn_view(turn, kit, wrap_code));
		}
	} else {
		body = body.child(quiet(
			kit,
			if loading {
				"Loading topics…"
			} else {
				"Ask about this chat without adding to its conversation."
			},
		));
	}
	kit.scroll_bar(body)
}

fn turn_view(turn: &DesktopSideQuestionTurn, kit: &Kit, wrap_code: bool) -> El {
	let mut entry = col().gap(8.0).w_full().min_w(0.0).child(
		row().w_full().justify_end().child(
			text(turn.question.as_str())
				.font(BODY)
				.color(kit.c.text_base)
				.selectable(true)
				.wrap_anywhere()
				.shrink()
				.min_w(0.0)
				.px(10.0)
				.py(7.0)
				.radius(kit.radius.sm)
				.fill(kit.c.layer_02),
		),
	);
	if !turn.answer.is_empty() {
		entry = entry.child(
			Markdown::new(turn.answer.as_str())
				.style(MarkdownStyle::from_kit(kit).body_font(BODY))
				.wrap_anywhere(true)
				.wrap_code(wrap_code)
				.scroll_wide(true)
				.selectable(true)
				.build(kit)
				.w_full()
				.min_w(0.0),
		);
	}
	let status = match turn.status.as_str() {
		"running" if turn.answer.is_empty() => Some("Thinking…"),
		"cancelled" => Some("Stopped."),
		"interrupted" => Some("Interrupted."),
		"error" => turn.error.as_deref().or(Some("The side question failed.")),
		"complete" if turn.answer.is_empty() => Some("No answer returned."),
		_ => None,
	};
	entry.children(status.map(|message| quiet(kit, message)))
}

fn editor(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.side_questions;
	let running = pane.is_running();
	let placeholder = if s.is_draft() {
		"Start the main chat first"
	} else if s.workspace.model_id.is_empty() {
		"Select a model to ask"
	} else if pane.selected.is_some() {
		"Ask a follow-up…"
	} else {
		"Ask a side question…"
	};
	row()
		.key("side-question-editor")
		.w_full()
		.padding(pad)
		.gap(6.0)
		.center_y()
		.child(
			text_input(&pane.input, UI)
				.key(INPUT)
				.single_line()
				.label_static("Side question")
				.grow(1.0)
				.min_w(0.0)
				.px(8.0)
				.h(32.0)
				.radius(kit.radius.sm)
				.fill(kit.c.layer_01)
				.color(kit.c.text_base)
				.caret(kit.c.text_base, kit.selection())
				.placeholder(placeholder, kit.c.text_muted)
				.read_only(pane.sending)
				.on_edit(|s: &mut State| &mut s.side_questions.input)
				.on_input_key(|s: &mut State, event, tx| {
					if event.key != Key::Enter || event.mods != Mods::default() {
						return false;
					}
					if !tx.key_repeat() {
						submit(s);
					}
					true
				}),
		)
		.child(if running {
			icon_button(kit, "side-question-stop", "Stop side question", &icons::STOP).on_press_tx(
				|s: &mut State, tx| {
					s.emit_simple("btw-stop");
					tx.focus_when_shown(INPUT, tx.by_keys());
				},
			)
		} else {
			icon_button(kit, "side-question-send", "Send side question", &icons::ARROW_UP)
				.disabled(!can_send(s))
				.on_press_tx(|s: &mut State, tx| {
					submit(s);
					tx.focus_when_shown(INPUT, tx.by_keys());
				})
		})
}

fn can_send(s: &State) -> bool {
	!s.closing
		&& !s.switching
		&& !s.is_draft()
		&& !s.side_questions.loading
		&& !s.side_questions.is_running()
		&& !s.workspace.model_id.is_empty()
		&& !s.side_questions.input.text.trim().is_empty()
}

fn submit(s: &mut State) {
	if !can_send(s) {
		return;
	}
	let pane = &mut s.side_questions;
	let value = pane.input.text.trim().to_owned();
	let answers = pane
		.selected
		.as_ref()
		.map(|id| DesktopAnswer { id: "topic".into(), value: id.clone() })
		.into_iter()
		.collect();
	pane.sending = true;
	pane.error.clear();
	s.emit("btw-ask", value, answers);
}

fn quiet(kit: &Kit, label: &str) -> El {
	text(label)
		.role("status")
		.font(UI)
		.color(kit.c.text_muted)
		.w_full()
		.wrap_anywhere()
}

fn icon_button(kit: &Kit, key: &'static str, label: &'static str, glyph: &'static Icon) -> El {
	navigation::button(kit, key)
		.size(28.0, 28.0)
		.center()
		.label_static(label)
		.help(label)
		.child(icon(glyph, 16.0).color(kit.c.icon_muted).a11y_hidden())
}

fn dot(kit: &Kit) -> El {
	el()
		.size(5.0, 5.0)
		.radius(2.5)
		.fill(kit.c.text_base)
		.a11y_hidden()
}
fn rule(kit: &Kit) -> El {
	el().w_full().h(1.0).fill(kit.c.border_muted).a11y_hidden()
}

#[cfg(test)]
mod tests {
	use rune::{Env, KeyEvent, Runtime};

	use super::*;
	use crate::{Command, DesktopRow, DesktopTab, DesktopWorkspace};

	fn switch(s: &mut State, tab: &str) {
		s.apply(Command::Workspace(Box::new(DesktopWorkspace {
			tab_id: Some(tab.into()),
			project_path: format!("/project/{tab}"),
			model_id: "test/model".into(),
			..Default::default()
		})));
		s.apply(Command::Rows(vec![DesktopRow {
			kind: "user".into(),
			text: format!("Main {tab}"),
			..Default::default()
		}]));
	}

	fn topic(status: &str, answer: &str) -> DesktopSideQuestionUpdate {
		DesktopSideQuestionUpdate {
			kind: "topic".into(),
			topic: Some(DesktopSideQuestionTopic {
				id:    "side-a".into(),
				title: "Side alpha".into(),
				turns: vec![DesktopSideQuestionTurn {
					question: "Side alpha".into(),
					answer:   answer.into(),
					status:   status.into(),
					error:    None,
				}],
			}),
			..Default::default()
		}
	}

	#[test]
	fn a_compact_side_question_streams_in_its_own_tab_and_keeps_a_follow_up_draft() {
		let mut s = State::default();
		switch(&mut s, "a");
		s.tabs = ["a", "b"]
			.into_iter()
			.map(|id| DesktopTab { id: id.into(), ..Default::default() })
			.collect();
		let mut rt = Runtime::new(s, super::super::view, (740.0, 660.0), Env::new(true, 1.0));
		rt.poll = Some(super::super::apply_window_requests);
		rt.frame(0.0);
		let (x, y) = rt.find(TRIGGER).expect("side question trigger");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.update(|s, _| {
			apply(s, "a", DesktopSideQuestionUpdate { kind: "history".into(), ..Default::default() })
		});
		rt.frame(0.0);
		assert!(rt.find("composer").is_none(), "compact view has one composer");
		rt.key(KeyEvent { key: Key::Text("Side alpha".into()), mods: Mods::default() });
		rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
		rt.frame(0.0);
		assert!(rt.find("side-question-stop").is_some(), "Enter starts the side question");
		rt.update(|s, _| {
			apply(s, "a", topic("running", ""));
			apply(s, "a", DesktopSideQuestionUpdate {
				kind: "submitted".into(),
				topic_id: Some("side-a".into()),
				..Default::default()
			});
		});
		rt.frame(0.0);
		assert!(rt.find(INPUT).is_some(), "answer area leaves room for a follow-up");
		rt.key(KeyEvent { key: Key::Text("Follow-up draft".into()), mods: Mods::default() });
		rt.frame(0.0);
		assert_eq!(rt.state.side_questions.input.text, "Follow-up draft");
		rt.update(|s, _| {
			switch(s, "b");
			apply(s, "a", topic("complete", "Only visible in Alpha"));
		});
		rt.frame(0.0);
		assert!(rt.find("side-questions-pane").is_none());
		assert!(rt.find("composer").is_some());
		assert!(matches!(
			super::super::tabs::status(&rt.state, &rt.state.tabs[0]),
			Some(super::super::tabs::Status::Unread)
		));
		rt.update(|s, _| switch(s, "a"));
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.text.as_deref() == Some("Only visible in Alpha"))
		);
		assert_eq!(rt.state.side_questions.input.text, "Follow-up draft");
		assert!(!rt.state.side_questions.is_unread());
		assert!(
			!rt.state
				.rows
				.iter()
				.any(|row| row.text.contains("Side alpha"))
		);
	}
}
