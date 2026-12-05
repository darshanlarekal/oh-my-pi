//! Server settings: the real per-user OMP daemon, its local endpoint, and the
//! units it manages for this project. Refreshing probes without starting the
//! daemon; only the explicit Start action reaches the shared client. Nothing
//! here starts OpenCode or opens a public HTTP listener.

use rune::{Color, El, TextEdit, col, el, icon, row, text, text_input};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	super::{
		navigation,
		style::{UI, UI_MED},
	},
	Screen, State, action_button, card, note,
};

/// What the page asked the host for and is still waiting on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
	Refresh,
	Start,
}

impl Pending {
	fn label(self) -> &'static str {
		match self {
			Self::Refresh => "Refreshing daemon status…",
			Self::Start => "Starting the OMP daemon…",
		}
	}
}

/// Page-local in-flight state; [`apply`] releases it when the host publishes
/// the result.
#[derive(Default)]
pub(super) struct Panel {
	pending: Option<Pending>,
	aliases: Option<TextEdit>,
}

/// Publish a host result and release the duplicate-action guard.
pub(super) fn apply(s: &mut State, next: crate::DesktopServer) {
	s.server = next;
	if let Some(screen) = &mut s.settings {
		screen.server.pending = None;
	}
}

pub(super) fn page(s: &State, screen: &Screen, kit: &Kit, stack: bool) -> El {
	let server = &s.server;
	let busy = screen.server.pending;
	let running = server.state == "running";
	let failed = server.state == "error";
	let checking = server.state.is_empty();
	let (state_label, state_color) = match busy {
		Some(_) => ("Working", kit.c.warning.fg),
		None => match server.state.as_str() {
			"running" => ("Running", kit.c.success.fg),
			"stopped" => ("Stopped", kit.c.text_muted),
			"error" => ("Error", kit.c.danger.fg),
			_ => ("Not checked", kit.c.text_muted),
		},
	};
	let mut summary = card(kit)
		.key("settings-server-summary")
		.padding(16.0)
		.gap(10.0);
	let mut facts = col().w_full().gap(4.0).child(
		row()
			.w_full()
			.gap(8.0)
			.center_y()
			.flex_wrap()
			.child(
				icon(&icons::SERVER, 16.0)
					.color(if running {
						kit.c.success.fg
					} else {
						kit.c.icon_muted
					})
					.a11y_hidden(),
			)
			.child(
				text("OMP daemon".to_owned())
					.font(UI_MED)
					.color(kit.c.text_base),
			)
			.child(status_tag(state_label, state_color)),
	);
	if let Some(pid) = server.pid {
		facts = facts.child(
			row()
				.w_full()
				.gap(8.0)
				.center_y()
				.flex_wrap()
				.child(
					text(format!("Process {pid}"))
						.font(UI)
						.color(kit.c.text_muted),
				)
				.child(copy_button_with_label(
					kit,
					"settings-server-copy-pid".to_owned(),
					"Copy process ID",
					pid.to_string(),
				)),
		);
	}
	if !server.endpoint.is_empty() {
		facts = facts.child(
			row()
				.w_full()
				.gap(6.0)
				.center_y()
				.flex_wrap()
				.child(
					text(server.endpoint.clone())
						.font(UI)
						.color(kit.c.text_muted)
						.wrap_anywhere()
						.min_w(0.0),
				)
				.child(copy_button_with_label(
					kit,
					"settings-server-copy-endpoint".to_owned(),
					"Copy endpoint",
					server.endpoint.clone(),
				)),
		);
	}
	facts = facts.child(note(
		kit,
		"The daemon is local to this user and machine. It manages project services and shared \
		 background tools for OMP sessions; it is not an OpenCode server.",
	));
	let mut refresh = action_button(
		kit,
		"settings-server-refresh".to_owned(),
		"Refresh status".to_owned(),
		kit.c.text_base,
	)
	.on_press(|s: &mut State| refresh(s));
	if busy.is_some() {
		refresh = refresh.disabled(true).opacity(0.55);
	}
	let mut actions = row().gap(8.0).center_y().flex_wrap().child(refresh);
	if !running {
		let mut start = action_button(
			kit,
			"settings-server-start".to_owned(),
			"Start OMP daemon".to_owned(),
			kit.c.text_base,
		)
		.on_press(|s: &mut State| start_server(s));
		if busy.is_some() {
			start = start.disabled(true).opacity(0.55);
		}
		actions = actions.child(start);
	}
	summary = summary.child(facts).child(actions);

	let mut page = col()
		.key("settings-server-page")
		.w_full()
		.gap(16.0)
		.child(session_servers(s, screen, kit))
		.child(summary);
	if failed || !server.message.is_empty() {
		let color = if failed {
			kit.c.danger.fg
		} else {
			kit.c.text_muted
		};
		page = page.child(
			text(server.message.clone())
				.font(UI.lh(20.0))
				.color(color)
				.wrap()
				.min_w(0.0)
				.role("status"),
		);
	}
	if let Some(pending) = busy {
		page = page.child(
			text(pending.label().to_owned())
				.font(UI.lh(20.0))
				.color(kit.c.text_muted)
				.wrap()
				.role("status"),
		);
		if checking {
			return page;
		}
	} else if checking {
		return page.child(
			note(kit, "Checking the OMP daemon…")
				.role("status")
				.w_full(),
		);
	}

	let count = server.units.len();
	page = page.child(
		row()
			.w_full()
			.center_y()
			.gap(8.0)
			.child(
				text("Project units".to_owned())
					.font(UI_MED)
					.color(kit.c.text_base)
					.role("heading")
					.grow(1.0),
			)
			.child(note(
				kit,
				&if count == 1 {
					"1 unit".to_owned()
				} else {
					format!("{count} units")
				},
			)),
	);
	if server.units.is_empty() {
		return page.child(
			card(kit).padding(16.0).child(
				note(
					kit,
					if running {
						"No services or shared units are managed for this project."
					} else {
						"Start the daemon to see and manage this project's services."
					},
				)
				.role("status"),
			),
		);
	}

	let rows = server.units.iter().map(|unit| {
		let state_color = match unit.state.as_str() {
			"ready" | "running" => kit.c.success.fg,
			"failed" => kit.c.danger.fg,
			"starting" | "restarting" | "stopping" => kit.c.warning.fg,
			_ => kit.c.text_muted,
		};
		let mut details = col().w_full().min_w(0.0).gap(4.0).child(
			row()
				.w_full()
				.gap(8.0)
				.center_y()
				.flex_wrap()
				.child(text(unit.label.clone()).font(UI_MED).color(kit.c.text_base))
				.child(status_tag(&unit.state, state_color))
				.child(note(kit, &unit.kind)),
		);
		if !unit.detail.is_empty() {
			details = details.child(
				text(unit.detail.clone())
					.font(UI)
					.color(kit.c.text_muted)
					.wrap_anywhere()
					.min_w(0.0),
			);
		}
		let copy = copy_button_with_label(
			kit,
			format!("settings-server-copy-unit-{}", unit.id),
			"Copy unit ID",
			unit.id.clone(),
		);
		let body = if stack {
			col().items_start().gap(8.0).child(details)
		} else {
			row().w_full().center_y().gap(12.0).child(details)
		};
		card(kit).px(16.0).py(4.0).child(
			row()
				.key(format!("settings-server-unit-{}", unit.id))
				.w_full()
				.center_y()
				.gap(12.0)
				.child(
					icon(&icons::SERVER, 14.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(body.grow(1.0).shrink().min_w(0.0))
				.child(copy),
		)
	});
	page.child(col().w_full().gap(8.0).children(rows))
}

fn session_servers(s: &State, screen: &Screen, kit: &Kit) -> El {
	let configured = s
		.workspace
		.session_servers
		.as_deref()
		.unwrap_or_default()
		.join(", ");
	let seed = screen
		.server
		.aliases
		.is_none()
		.then(|| TextEdit::new(configured.clone()));
	let value = screen.server.aliases.as_ref().or(seed.as_ref()).unwrap();
	card(kit)
		.key("settings-session-servers")
		.padding(16.0)
		.gap(10.0)
		.child(
			text("Session servers")
				.font(UI_MED)
				.color(kit.c.text_base)
				.role("heading"),
		)
		.child(note(
			kit,
			"Search and open chats on trusted SSH hosts. Each host needs OMP on its PATH and a host \
			 key you’ve already accepted with SSH.",
		))
		.child(note(
			kit,
			"Enter SSH aliases separated by commas. An empty list searches only this machine.",
		))
		.child(
			row()
				.w_full()
				.gap(8.0)
				.flex_wrap()
				.center_y()
				.child(
					text_input(value, UI)
						.key("settings-session-server-input")
						.label_static("SSH session servers")
						.single_line()
						.spellcheck(false)
						.grow(1.0)
						.min_w(180.0)
						.h(36.0)
						.px(8.0)
						.py(8.0)
						.radius(kit.radius.md)
						.fill(kit.c.bg_base)
						.border(1.0, kit.c.border_base)
						.focus_ring(2.0, -2.0, kit.c.border_focus)
						.color(kit.c.text_base)
						.caret(kit.c.text_base, kit.selection())
						.placeholder("workstation, lab", kit.c.text_faint)
						.on_edit(|s: &mut State| {
							let screen = s.settings.as_mut().expect("Server settings are open");
							screen.server.aliases.get_or_insert_with(|| {
								TextEdit::new(
									s.workspace
										.session_servers
										.as_deref()
										.unwrap_or_default()
										.join(", "),
								)
							})
						}),
				)
				.child(
					action_button(
						kit,
						"settings-session-servers-save".into(),
						"Save".into(),
						kit.c.text_base,
					)
					.disabled(value.text == configured)
					.on_press(|s: &mut State| {
						if let Some(value) = s
							.settings
							.as_ref()
							.and_then(|screen| screen.server.aliases.as_ref())
						{
							s.change_setting("sessionServers", &value.text);
						}
					}),
				),
		)
}

pub(super) fn refresh(s: &mut State) {
	if let Some(screen) = &mut s.settings {
		if screen.server.pending.is_some() {
			return;
		}
		screen.server.pending = Some(Pending::Refresh);
	}
	s.emit_simple("server-refresh");
}

fn start_server(s: &mut State) {
	if let Some(screen) = &mut s.settings {
		if screen.server.pending.is_some() {
			return;
		}
		screen.server.pending = Some(Pending::Start);
	}
	s.emit_simple("server-start");
}

fn status_tag(label: &str, color: Color) -> El {
	row()
		.gap(4.0)
		.center_y()
		.child(el().size(6.0, 6.0).radius(3.0).fill(color).a11y_hidden())
		.child(text(label.to_owned()).font(UI).color(color))
}

fn copy_button_with_label(kit: &Kit, key: String, label: &str, value: String) -> El {
	let label = label.to_owned();
	navigation::button(kit, key)
		.size(24.0, 24.0)
		.px(4.0)
		.center()
		.label(label.clone())
		.help(label)
		.child(
			icon(&icons::COPY, 13.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.on_press_tx(move |_s: &mut State, tx| tx.copy(value.as_str()))
}
