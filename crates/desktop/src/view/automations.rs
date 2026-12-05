use rune::{Current, El, ScrollSpec, TextEdit, Tx, col, icon, row, spacer, text, text_input};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	State, navigation,
	style::{UI, UI_MED},
};
use crate::{DesktopAnswer, DesktopAutomationRow, DesktopAutomationsDashboard};

pub(super) const BACK: &str = "automations-back";
const ADD: &str = "automations-add";
const WHEN: &str = "automation-when";
const REPEAT: &str = "automation-repeat";
const PROMPT: &str = "automation-prompt";
const CRON: &str = "automation-cron";
const ZONE: &str = "automation-zone";
const EVENT_SERVER: &str = "automation-event-server";
const EVENT: &str = "automation-event";
const EVENT_ARGS: &str = "automation-event-args";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trigger {
	Time,
	Cron,
	Event,
}

impl Trigger {
	fn key(self) -> &'static str {
		match self {
			Self::Time => "time",
			Self::Cron => "cron",
			Self::Event => "event",
		}
	}

	fn first_field(self) -> &'static str {
		match self {
			Self::Time => WHEN,
			Self::Cron => CRON,
			Self::Event => EVENT_SERVER,
		}
	}
}

struct Draft {
	target:  String,
	trigger: Trigger,
	when:    TextEdit,
	repeat:  TextEdit,
	cron:    TextEdit,
	zone:    TextEdit,
	server:  TextEdit,
	event:   TextEdit,
	args:    TextEdit,
	events:  Vec<String>,
	prompt:  TextEdit,
}

pub(super) struct Screen {
	return_focus:   &'static str,
	snapshot:       DesktopAutomationsDashboard,
	selected:       Option<(String, String)>,
	draft:          Option<Draft>,
	confirm_cancel: bool,
	pending:        Option<String>,
	notice:         Option<(String, bool)>,
}

pub(super) fn open(s: &mut State, tx: &mut Tx, source: &'static str) {
	if navigation::transition_blocked(s) {
		return;
	}
	s.dismiss_settings();
	s.navigation.overlay = None;
	if s.automations.is_none() {
		s.automations = Some(Screen {
			return_focus:   source,
			snapshot:       DesktopAutomationsDashboard { loading: true, ..Default::default() },
			selected:       None,
			draft:          None,
			confirm_cancel: false,
			pending:        None,
			notice:         None,
		});
		s.emit_simple("automations-open");
	}
	tx.focus_when_shown(BACK, tx.by_keys());
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
	if let Some(screen) = s.dismiss_automations() {
		tx.focus_when_shown(screen.return_focus, tx.by_keys());
	}
}

pub(super) fn apply(s: &mut State, mut snapshot: DesktopAutomationsDashboard) {
	let Some(screen) = &mut s.automations else {
		return;
	};
	if screen.pending.as_deref() == Some(snapshot.request_id.as_str()) {
		screen.pending = None;
		if snapshot.error {
			screen.notice = Some((std::mem::take(&mut snapshot.message), true));
			if let Some((error, _)) = &screen.notice
				&& screen.draft.is_some()
			{
				s.pending_focus = if error.starts_with("Repeat every:") {
					Some(REPEAT)
				} else if error.starts_with("First run:") {
					Some(WHEN)
				} else if error.starts_with("Cron:") {
					Some(CRON)
				} else if error.starts_with("Time zone:") {
					Some(ZONE)
				} else if error.starts_with("Event arguments") {
					Some(EVENT_ARGS)
				} else {
					None
				};
			}
		} else if let Some(names) = snapshot.event_names.take() {
			if let Some(draft) = screen.draft.as_mut() {
				draft.events = names;
				if draft.events.len() == 1 {
					draft.event = TextEdit::new(&draft.events[0]);
				}
				s.pending_focus = Some(EVENT);
			}
		} else if screen.draft.take().is_some() {
			screen.notice = Some(("Automation scheduled.".into(), false));
			s.pending_focus = Some(ADD);
		}
	}
	if let Some((target, id)) = &screen.selected
		&& !snapshot
			.rows
			.iter()
			.any(|row| row.key == *target && row.id == *id)
	{
		screen.selected = None;
		screen.confirm_cancel = false;
	}
	screen.snapshot = snapshot;
}

fn action(kit: &Kit, key: impl Into<String>, label: &str) -> El {
	navigation::button(kit, key)
		.min_h(34.0)
		.px(10.0)
		.fill(kit.c.layer_02)
		.label(label.to_owned())
		.child(text(label.to_owned()).font(UI).color(kit.c.text_base))
}

fn body(kit: &Kit, value: impl Into<String>) -> El {
	text(value.into()).font(UI).color(kit.c.text_muted).wrap()
}

fn heading(kit: &Kit, value: &str) -> El {
	text(value.to_owned())
		.font(UI_MED)
		.role("heading")
		.color(kit.c.text_base)
		.wrap()
}

fn card(kit: &Kit) -> El {
	col()
		.w_full()
		.min_w(0.0)
		.gap(10.0)
		.padding(14.0)
		.radius(kit.radius.lg)
		.fill(kit.c.layer_01)
		.border(1.0, kit.c.border_muted)
}

fn status_label(row: &DesktopAutomationRow) -> &'static str {
	if row.status == "running" {
		"Running"
	} else if row.paused {
		if row.status == "blocked" {
			return "Needs attention";
		}
		"Paused"
	} else if let Some(state) = &row.event_state {
		match state.as_str() {
			"listening" if !row.due.is_empty() => "Queued",
			"listening" => "Listening",
			"reconnecting" => "Reconnecting",
			_ => "Connecting",
		}
	} else if row.background {
		match row.status.as_str() {
			"failed" => "Failed",
			"blocked" => "Needs attention",
			"completed" if row.due.is_empty() => "Completed",
			_ => "Scheduled",
		}
	} else if row.open {
		"Scheduled"
	} else if row.live {
		"Not armed"
	} else {
		"Session closed"
	}
}

fn schedule_row(kit: &Kit, item: &DesktopAutomationRow, selected: bool, pending: bool) -> El {
	let target = item.key.clone();
	let id = item.id.clone();
	let timing = if item.due.is_empty() {
		item.cadence.clone()
	} else {
		format!("{} · Next {}", item.cadence, item.due)
	};
	let entry = navigation::button(kit, format!("automation-{target}-{id}"))
		.w_full()
		.min_h(52.0)
		.px(10.0)
		.gap(10.0)
		.min_w(0.0)
		.label(format!("{}, {}, {}", item.text, item.title, status_label(item)))
		.disabled(pending)
		.child(
			col()
				.grow(1.0)
				.min_w(0.0)
				.gap(2.0)
				.child(
					text(item.text.clone())
						.font(UI_MED)
						.color(kit.c.text_base)
						.truncate(),
				)
				.child(
					text(format!("{} / {} · {timing}", item.project, item.title))
						.font(UI)
						.color(kit.c.text_muted)
						.truncate(),
				),
		)
		.child(text(status_label(item)).font(UI).color(
			if item.status == "failed" || item.status == "blocked" {
				kit.c.danger.fg
			} else if item.status == "running" || (item.open && !item.paused) {
				kit.c.success.fg
			} else {
				kit.c.text_muted
			},
		))
		.on_press_tx(move |s: &mut State, tx| {
			if let Some(screen) = &mut s.automations {
				screen.selected = Some((target.clone(), id.clone()));
				screen.draft = None;
				screen.notice = None;
				screen.confirm_cancel = false;
				tx.focus_when_shown("automation-inspect-open", tx.by_keys());
			}
		});
	if selected {
		entry.fill(kit.c.hover).current(Current::Page)
	} else {
		entry
	}
}

fn inspector(kit: &Kit, item: &DesktopAutomationRow, confirm: bool, pending: bool) -> El {
	let target = item.key.clone();
	let is_open = item.live;
	let change = if item.paused { "resume" } else { "pause" };
	let ongoing = item.event_state.is_some() || !item.due.is_empty();
	let finished = item.background && !ongoing && item.status != "running";
	let copy = if item.paused {
		"Resume to allow future runs."
	} else if item.event_state.is_some() {
		"Runs with the chat closed. Bursts are grouped into one run; event data stays out of the \
		 chat."
	} else if item.background {
		"Runs with the chat closed. Requests that need your approval are declined in the background."
	} else if !item.live {
		"Open this chat to run the prompt."
	} else if !item.open {
		"Select a model in this chat to run the prompt."
	} else {
		"This prompt runs while its chat is open, even when you switch tabs."
	};
	let mut panel = card(kit)
		.key("automation-inspector")
		.child(heading(kit, status_label(item)))
		.child(body(kit, format!("{} / {} · {}", item.project, item.title, item.cadence)))
		.children((!item.due.is_empty()).then(|| body(kit, format!("Next run: {}", item.due))))
		.children(
			(!item.last_run.is_empty()).then(|| body(kit, format!("Last run: {}", item.last_run))),
		)
		.child(
			text(item.text.clone())
				.font(UI)
				.color(kit.c.text_base)
				.wrap_anywhere(),
		)
		.children((!item.detail.is_empty()).then(|| body(kit, &item.detail)))
		.children((!finished).then(|| body(kit, copy)));
	let controls = if confirm {
		row()
			.gap(6.0)
			.flex_wrap()
			.child(
				action(
					kit,
					"automation-confirm-cancel",
					if finished {
						"Remove automation"
					} else {
						"Cancel schedule"
					},
				)
				.disabled(pending)
				.on_press(|s: &mut State| change_schedule(s, "cancel")),
			)
			.child(
				action(kit, "automation-keep", "Keep automation")
					.disabled(pending)
					.on_press_tx(|s: &mut State, tx| {
						if let Some(screen) = &mut s.automations {
							screen.confirm_cancel = false;
						}
						tx.focus_when_shown("automation-cancel", tx.by_keys());
					}),
			)
	} else {
		row()
			.gap(6.0)
			.flex_wrap()
			.child(action(kit, "automation-inspect-open", "Open chat").on_press_tx(
				move |s: &mut State, tx| {
					if is_open {
						navigation::select_tab(s, tx, &target);
					} else {
						navigation::resume(s, tx, &target);
					}
				},
			))
			.children(ongoing.then(|| {
				action(kit, "automation-toggle", if item.paused { "Resume" } else { "Pause" })
					.disabled(pending)
					.on_press(move |s: &mut State| change_schedule(s, change))
			}))
			.child(
				action(kit, "automation-cancel", if finished { "Remove…" } else { "Cancel…" })
					.disabled(pending)
					.on_press_tx(|s: &mut State, tx| {
						if let Some(screen) = &mut s.automations {
							screen.confirm_cancel = true;
						}
						tx.focus_when_shown("automation-confirm-cancel", tx.by_keys());
					}),
			)
	};
	if confirm {
		panel = panel.child(body(
			kit,
			if finished {
				"Remove this automation from the dashboard? Its chat history stays."
			} else {
				"Cancel future runs? Any run already in progress will finish."
			},
		));
	}
	panel.child(controls)
}

fn begin(s: &mut State, tx: &mut Tx) {
	let Some(screen) = &mut s.automations else {
		return;
	};
	let selected = screen
		.snapshot
		.targets
		.iter()
		.find(|target| s.workspace.tab_id.as_deref() == Some(target.key.as_str()))
		.or_else(|| screen.snapshot.targets.first());
	if let Some(target) = selected {
		screen.draft = Some(Draft {
			target:  target.key.clone(),
			trigger: Trigger::Time,
			when:    TextEdit::new(""),
			repeat:  TextEdit::new(""),
			cron:    TextEdit::new(""),
			zone:    TextEdit::new(""),
			server:  TextEdit::new(""),
			event:   TextEdit::new(""),
			args:    TextEdit::new(""),
			events:  Vec::new(),
			prompt:  TextEdit::new(""),
		});
		screen.selected = None;
		screen.notice = None;
		tx.focus_when_shown(WHEN, tx.by_keys());
	}
}

fn target_answers(key: String, id: String, request_id: String) -> Vec<DesktopAnswer> {
	vec![
		DesktopAnswer { id: "target".into(), value: key },
		DesktopAnswer { id: "sessionId".into(), value: id },
		DesktopAnswer { id: "requestId".into(), value: request_id },
	]
}

fn submit(s: &mut State) {
	send_draft(s, false);
}

fn send_draft(s: &mut State, discover: bool) {
	let Some(screen) = &mut s.automations else {
		return;
	};
	if screen.pending.is_some() {
		return;
	}
	let Some(draft) = &screen.draft else { return };
	let Some(target) = screen
		.snapshot
		.targets
		.iter()
		.find(|target| target.key == draft.target)
	else {
		screen.notice = Some(("Choose an open chat.".into(), true));
		return;
	};
	let when = match draft.trigger {
		Trigger::Time => draft.when.text.trim(),
		Trigger::Cron => draft.cron.text.trim(),
		Trigger::Event => "",
	};
	let error = if discover && draft.server.text.trim().is_empty() {
		"Enter an MCP server ID."
	} else if discover {
		""
	} else if draft.prompt.text.trim().is_empty() {
		"Write the prompt to run."
	} else if draft.trigger == Trigger::Time && when.is_empty() {
		"Enter the first run time."
	} else if draft.trigger == Trigger::Cron && when.is_empty() {
		"Enter a cron expression."
	} else if draft.trigger == Trigger::Event
		&& (draft.server.text.trim().is_empty() || draft.event.text.trim().is_empty())
	{
		"Enter an MCP server ID and choose an event."
	} else {
		""
	};
	if !error.is_empty() {
		screen.notice = Some((error.into(), true));
		return;
	}
	s.prompt_request = s.prompt_request.wrapping_add(1);
	let id = s.prompt_request.to_string();
	let mut answers = target_answers(target.key.clone(), target.session_id.clone(), id.clone());
	let server = DesktopAnswer { id: "server".into(), value: draft.server.text.trim().into() };
	answers.push(server);
	if !discover {
		for (id, value) in [
			("trigger", draft.trigger.key()),
			("when", when),
			("repeat", draft.repeat.text.trim()),
			("zone", draft.zone.text.trim()),
			("event", draft.event.text.trim()),
			("eventArgs", draft.args.text.trim()),
			("text", draft.prompt.text.trim()),
		] {
			answers.push(DesktopAnswer { id: id.into(), value: value.into() });
		}
	}
	screen.pending = Some(id);
	screen.notice = None;
	s.emit(
		if discover {
			"automation-events"
		} else {
			"automation-add"
		},
		"",
		answers,
	);
}

fn change_schedule(s: &mut State, operation: &str) {
	let Some(screen) = &mut s.automations else {
		return;
	};
	if screen.pending.is_some() {
		return;
	}
	let Some((target, id)) = &screen.selected else {
		return;
	};
	let Some(row) = screen
		.snapshot
		.rows
		.iter()
		.find(|row| row.key == *target && row.id == *id)
	else {
		return;
	};
	let value = row.id.clone();
	s.prompt_request = s.prompt_request.wrapping_add(1);
	let request_id = s.prompt_request.to_string();
	let mut answers = target_answers(row.key.clone(), row.session_id.clone(), request_id.clone());
	answers.push(DesktopAnswer { id: "operation".into(), value: operation.to_owned() });
	screen.pending = Some(request_id);
	screen.notice = None;
	screen.confirm_cancel = false;
	s.emit("automation-change", value, answers);
}

fn draft_view(kit: &Kit, screen: &Screen, draft: &Draft) -> El {
	let pending = screen.pending.is_some();
	let catalog_query = if draft.events.contains(&draft.event.text) {
		""
	} else {
		draft.event.text.trim()
	};
	let field = |key: &'static str, label: &'static str, hint: &'static str, edit: &TextEdit| {
		text_input(edit, UI)
			.key(key)
			.label_static(label)
			.w_full()
			.min_h(34.0)
			.px(9.0)
			.py(7.0)
			.radius(kit.radius.md)
			.color(kit.c.text_base)
			.caret(kit.c.text_base, kit.selection())
			.fill(kit.c.bg_base)
			.border(1.0, kit.c.border_base)
			.focus_ring(2.0, -2.0, kit.c.border_focus)
			.disabled(pending)
			.placeholder(hint, kit.c.text_faint)
	};
	card(kit)
		.key("automation-draft")
		.child(heading(kit, "Schedule a prompt"))
		.child(body(kit, "Runs in the selected chat, even when the chat or app is closed."))
		.child(text("Chat").font(UI_MED).color(kit.c.text_base))
		.child(
			row()
				.gap(5.0)
				.flex_wrap()
				.children(screen.snapshot.targets.iter().map(|target| {
					let key = target.key.clone();
					let label = format!("{} / {}", target.project, target.title);
					let selected = key == draft.target;
					let item = navigation::button(kit, format!("automation-target-{key}"))
						.min_h(34.0)
						.max_w(320.0)
						.min_w(0.0)
						.px(8.0)
						.fill(kit.c.layer_02)
						.label(label.clone())
						.child(text(label).font(UI).color(kit.c.text_base).truncate())
						.disabled(pending)
						.on_press(move |s: &mut State| {
							if let Some(draft) = s
								.automations
								.as_mut()
								.and_then(|screen| screen.draft.as_mut())
							{
								draft.target.clone_from(&key);
							}
						});
					if selected {
						item.fill(kit.c.hover).current(Current::Page)
					} else {
						item
					}
				})),
		)
		.child(text("Trigger").font(UI_MED).color(kit.c.text_base))
		.child(
			row().gap(5.0).flex_wrap().children(
				[(Trigger::Time, "Time"), (Trigger::Cron, "Cron"), (Trigger::Event, "MCP event")]
					.into_iter()
					.map(|(trigger, label)| {
						let button = action(kit, format!("automation-trigger-{}", trigger.key()), label)
							.disabled(pending)
							.on_press_tx(move |s: &mut State, tx| {
								if let Some(draft) = s
									.automations
									.as_mut()
									.and_then(|screen| screen.draft.as_mut())
								{
									draft.trigger = trigger;
									tx.focus_when_shown(trigger.first_field(), tx.by_keys());
								}
							});
						if draft.trigger == trigger {
							button.fill(kit.c.hover).current(Current::Page)
						} else {
							button
						}
					}),
			),
		)
		.child(match draft.trigger {
			Trigger::Time => col()
				.gap(8.0)
				.child(text("First run").font(UI_MED).color(kit.c.text_base))
				.child(
					field(WHEN, "First run", "30m, 14:30, or reset", &draft.when)
						.single_line()
						.on_edit(|s: &mut State| {
							&mut s.automations.as_mut().unwrap().draft.as_mut().unwrap().when
						}),
				)
				.child(
					text("Repeat every (optional)")
						.font(UI_MED)
						.color(kit.c.text_base),
				)
				.child(
					field(REPEAT, "Repeat every", "2h or 1d; blank runs once", &draft.repeat)
						.single_line()
						.on_edit(|s: &mut State| {
							&mut s
								.automations
								.as_mut()
								.unwrap()
								.draft
								.as_mut()
								.unwrap()
								.repeat
						}),
				),
			Trigger::Cron => col()
				.gap(8.0)
				.child(text("Cron expression").font(UI_MED).color(kit.c.text_base))
				.child(
					field(CRON, "Cron expression", "0 9 * * MON-FRI", &draft.cron)
						.single_line()
						.on_edit(|s: &mut State| {
							&mut s.automations.as_mut().unwrap().draft.as_mut().unwrap().cron
						}),
				)
				.child(body(kit, "Minute, hour, day of month, month, weekday."))
				.child(text("Time zone").font(UI_MED).color(kit.c.text_base))
				.child(
					field(ZONE, "Time zone", "System time zone", &draft.zone)
						.single_line()
						.on_edit(|s: &mut State| {
							&mut s.automations.as_mut().unwrap().draft.as_mut().unwrap().zone
						}),
				),
			Trigger::Event => col()
				.gap(8.0)
				.child(text("MCP server ID").font(UI_MED).color(kit.c.text_base))
				.child(
					field(EVENT_SERVER, "MCP server ID", "From Settings → Extensions", &draft.server)
						.single_line()
						.on_edit(|s: &mut State| {
							let draft = s.automations.as_mut().unwrap().draft.as_mut().unwrap();
							draft.events.clear();
							&mut draft.server
						}),
				)
				.child(
					action(kit, "automation-event-discover", "Find events")
						.disabled(pending || draft.server.text.trim().is_empty())
						.on_press(|s: &mut State| send_draft(s, true)),
				)
				.child(text("Event name").font(UI_MED).color(kit.c.text_base))
				.child(
					field(EVENT, "Event name", "Choose a push event or enter its name", &draft.event)
						.single_line()
						.on_edit(|s: &mut State| {
							&mut s
								.automations
								.as_mut()
								.unwrap()
								.draft
								.as_mut()
								.unwrap()
								.event
						}),
				)
				.children((!draft.events.is_empty()).then(|| {
					row().gap(5.0).flex_wrap().children(
						draft
							.events
							.iter()
							.filter(|name| name.contains(catalog_query))
							.take(12)
							.enumerate()
							.map(|(index, name)| {
								let selection = name.clone();
								let button = action(kit, format!("automation-event-option-{index}"), name)
									.max_w(272.0)
									.min_w(0.0)
									.disabled(pending)
									.on_press(move |s: &mut State| {
										if let Some(draft) = s
											.automations
											.as_mut()
											.and_then(|screen| screen.draft.as_mut())
										{
											draft.event = TextEdit::new(&selection);
										}
									});
								if *name == draft.event.text {
									button.fill(kit.c.hover).current(Current::Page)
								} else {
									button
								}
							}),
					)
				}))
				.child(
					text("Event arguments (optional)")
						.font(UI_MED)
						.color(kit.c.text_base),
				)
				.child(
					field(EVENT_ARGS, "Event arguments", "JSON object, e.g. {}", &draft.args)
						.min_h(52.0)
						.max_h(108.0)
						.on_edit(|s: &mut State| {
							&mut s.automations.as_mut().unwrap().draft.as_mut().unwrap().args
						}),
				)
				.child(body(
					kit,
					"Only enabled profile servers with push events can run prompts. Event data is not \
					 sent to the model.",
				)),
		})
		.child(text("Prompt").font(UI_MED).color(kit.c.text_base))
		.child(
			field(PROMPT, "Prompt", "What should OMP do?", &draft.prompt)
				.min_h(94.0)
				.max_h(240.0)
				.on_edit(|s: &mut State| {
					&mut s
						.automations
						.as_mut()
						.unwrap()
						.draft
						.as_mut()
						.unwrap()
						.prompt
				}),
		)
		.child(
			row()
				.gap(6.0)
				.flex_wrap()
				.child(
					action(
						kit,
						"automation-submit",
						if draft.trigger == Trigger::Event {
							"Add trigger"
						} else {
							"Schedule"
						},
					)
					.disabled(pending)
					.on_press(submit),
				)
				.child(
					action(kit, "automation-discard", "Discard")
						.disabled(pending)
						.on_press_tx(|s: &mut State, tx| {
							if let Some(screen) = &mut s.automations {
								screen.draft = None;
								screen.notice = None;
							}
							tx.focus_when_shown(ADD, tx.by_keys());
						}),
				),
		)
}

pub(super) fn view(screen: &Screen, kit: &Kit, width: f32) -> El {
	let pending = screen.pending.is_some();
	let compact = width < 800.0;
	let top = row()
		.w_full()
		.center_y()
		.gap(8.0)
		.flex_wrap()
		.child(
			navigation::button(kit, BACK)
				.size(32.0, 34.0)
				.center()
				.label_static("Back to app")
				.help("Back to app")
				.child(
					icon(&icons::ARROW_LEFT, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.on_press_tx(close),
		)
		.child(heading(kit, "Automations"))
		.child(spacer())
		.child(
			action(kit, "automations-refresh", "Refresh")
				.disabled(pending || screen.snapshot.loading)
				.on_press(|s: &mut State| s.emit_simple("automations-open")),
		)
		.child(
			action(kit, ADD, "Schedule prompt…")
				.disabled(pending || screen.snapshot.targets.is_empty())
				.on_press_tx(begin),
		);
	let mut list = card(kit)
		.key("automations-list")
		.child(heading(kit, &format!("Automations · {}", screen.snapshot.rows.len())));
	if screen.snapshot.rows.is_empty() {
		list = list.child(body(
			kit,
			if screen.snapshot.loading {
				"Looking for scheduled prompts…"
			} else {
				"No automations yet."
			},
		));
	} else {
		list = list.child(
			col()
				.w_full()
				.gap(3.0)
				.children(screen.snapshot.rows.iter().map(|item| {
					let selected = screen
						.selected
						.as_ref()
						.is_some_and(|(key, id)| *key == item.key && *id == item.id);
					schedule_row(kit, item, selected, pending)
				})),
		);
	}
	let details = screen
		.draft
		.as_ref()
		.map(|draft| draft_view(kit, screen, draft))
		.or_else(|| {
			let (key, id) = screen.selected.as_ref()?;
			let item = screen
				.snapshot
				.rows
				.iter()
				.find(|row| row.key == *key && row.id == *id)?;
			Some(inspector(kit, item, screen.confirm_cancel, pending))
		});
	let layout = if compact {
		col()
			.key("automations-layout")
			.w_full()
			.gap(12.0)
			.children(details)
			.child(list)
	} else {
		row()
			.key("automations-layout")
			.w_full()
			.min_w(0.0)
			.gap(14.0)
			.child(list.w(0.0).grow(1.0))
			.children(details.map(|details| details.w(336.0)))
	};
	let notice = screen
		.notice
		.as_ref()
		.map(|(message, error)| (message.as_str(), *error))
		.or_else(|| {
			(!screen.snapshot.message.is_empty())
				.then_some((screen.snapshot.message.as_str(), screen.snapshot.error))
		})
		.or_else(|| pending.then_some(("Working…", false)));
	let content = col()
		.w_full()
		.min_w(0.0)
		.max_w(1060.0)
		.gap(14.0)
		.px(if compact { 14.0 } else { 24.0 })
		.py(20.0)
		.child(top)
		.child(body(
			kit,
			"Run prompts on a schedule or when an MCP event arrives. Prompts set with /schedule \
			 still need an open chat.",
		))
		.children(notice.map(|(value, error)| {
			text(value.to_owned())
				.role("status")
				.font(UI)
				.color(if error {
					kit.c.danger.fg
				} else {
					kit.c.text_muted
				})
				.wrap()
		}))
		.child(layout);
	kit.scroll_bar(
		col()
			.key("automations-page")
			.w_full()
			.grow(1.0)
			.min_h(0.0)
			.min_w(0.0)
			.items_center()
			.scroll(ScrollSpec::default())
			.child(content),
	)
}
