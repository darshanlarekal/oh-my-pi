//! Pairing settings: a one-use, five-minute invitation for another device's
//! OMP web client to view or control this live chat. The worker owns the
//! encrypted collab room; this page only draws its safe snapshot and emits
//! start/stop/refresh gestures.

use rune::{Color, El, Pixels, Tx, col, el, memo, row, text};
use rune_kit::Kit;

use super::{
	super::style::{UI, UI_MED},
	State, action_button, card, note, section_heading,
};

// A QR symbol much larger than this won't fit at a readable module size.
const QR_MAX_MODULES: usize = 80;

pub(super) fn page(s: &State, kit: &Kit, stack: bool) -> El {
	let pairing = &s.pairing;
	let access = if pairing.access == "control" {
		"control"
	} else {
		"view"
	};
	let mut page = col().key("settings-pairing-page").w_full().gap(16.0);

	match pairing.state.as_str() {
		"starting" => {
			page = page.child(starting_card(kit)).child(stop_button(kit));
		},
		"waiting" => {
			page = page.child(waiting_card(kit, stack, access, pairing));
		},
		"paired" => {
			page = page.child(paired_card(kit, access, pairing));
		},
		"error" => {
			page = page.child(error_card(kit, pairing));
		},
		_ => {
			page = page.child(idle_card(kit, pairing));
		},
	}
	page
}

fn idle_card(kit: &Kit, pairing: &crate::DesktopPairing) -> El {
	let mut card = card(kit)
		.key("settings-pairing-idle")
		.padding(16.0)
		.gap(12.0)
		.child(section_heading(kit, "Pair this chat"))
		.child(sharing_note(kit, &pairing.title))
		.child(note(
			kit,
			"Another device opens the link in its OMP web client and joins this chat. Only this chat \
			 is shared; other chats, files on disk, and settings are not.",
		))
		.child(scope_note(kit, "view"))
		.child(scope_note(kit, "control"))
		.child(start_buttons(kit))
		.child(note(
			kit,
			"The invitation works once and expires after five minutes. Stopping ends the pairing \
			 immediately.",
		));
	if !pairing.message.is_empty() {
		card = card.child(
			text(pairing.message.clone())
				.font(UI.lh(20.0))
				.color(kit.c.text_muted)
				.wrap()
				.min_w(0.0)
				.role("status"),
		);
	}
	card
}

fn starting_card(kit: &Kit) -> El {
	card(kit)
		.key("settings-pairing-starting")
		.padding(16.0)
		.gap(10.0)
		.child(
			row()
				.w_full()
				.gap(8.0)
				.center_y()
				.child(section_heading(kit, "Starting pairing").grow(1.0))
				.child(status_tag(kit, "Starting", kit.c.warning.fg)),
		)
		.child(note(kit, "Connecting to the collab relay and creating the one-use invitation…"))
}

fn waiting_card(kit: &Kit, stack: bool, access: &str, pairing: &crate::DesktopPairing) -> El {
	// A narrow column gets smaller modules so the symbol still fits.
	let qr = qr_grid(&pairing.qr, if stack { 3 } else { 4 });
	let qr_invalid = !pairing.qr.is_empty() && qr.is_none();
	let mut details = col()
		.gap(10.0)
		.grow(1.0)
		.min_w(0.0)
		.child(
			row()
				.w_full()
				.gap(8.0)
				.center_y()
				.flex_wrap()
				.child(section_heading(kit, "Waiting for a device").grow(1.0))
				.child(status_tag(kit, "Waiting", kit.c.warning.fg)),
		)
		.child(scope_note(kit, access))
		.child(sharing_note(kit, &pairing.title));
	if let Some(qr) = qr {
		details = details.child(qr);
	} else if qr_invalid {
		details =
			details.child(note(kit, "The QR code is too large to draw here. Copy the link instead."));
	}
	if !pairing.link.is_empty() {
		details = details.child(link_actions(kit, &pairing.link));
	}
	details = details.child(note(
		kit,
		"The invitation works once and expires in five minutes. Stopping it revokes the link.",
	));
	details = details.child(stop_button(kit));
	card(kit)
		.key("settings-pairing-waiting")
		.padding(16.0)
		.child(details)
}

fn paired_card(kit: &Kit, access: &str, pairing: &crate::DesktopPairing) -> El {
	let device = if pairing.device.is_empty() {
		"The other device"
	} else {
		&pairing.device
	};
	card(kit)
		.key("settings-pairing-paired")
		.padding(16.0)
		.gap(10.0)
		.child(
			row()
				.w_full()
				.gap(8.0)
				.center_y()
				.flex_wrap()
				.child(section_heading(kit, "Paired").grow(1.0))
				.child(status_tag(kit, "Connected", kit.c.success.fg)),
		)
		.child(note(kit, &format!("{device} is connected to this chat.")))
		.child(sharing_note(kit, &pairing.title))
		.child(scope_note(kit, access))
		.child(note(
			kit,
			"The invitation link is no longer valid. The pairing ends when the device disconnects, \
			 when you stop it here, or when this chat changes.",
		))
		.child(stop_button(kit))
}

fn error_card(kit: &Kit, pairing: &crate::DesktopPairing) -> El {
	let mut card = card(kit)
		.key("settings-pairing-error")
		.padding(16.0)
		.gap(10.0)
		.child(
			row()
				.w_full()
				.gap(8.0)
				.center_y()
				.child(section_heading(kit, "Pairing needs attention").grow(1.0))
				.child(status_tag(kit, "Error", kit.c.danger.fg)),
		);
	if !pairing.message.is_empty() {
		card = card.child(
			text(pairing.message.clone())
				.font(UI.lh(20.0))
				.color(kit.c.danger.fg)
				.wrap()
				.min_w(0.0)
				.role("status"),
		);
	}
	card.child(start_buttons(kit))
}

fn start_buttons(kit: &Kit) -> El {
	row()
		.gap(8.0)
		.flex_wrap()
		.child(
			action_button(
				kit,
				"settings-pairing-start-view".to_owned(),
				"Create view-only link".to_owned(),
				kit.c.text_base,
			)
			.on_press(|s: &mut State| {
				s.clear_pairing_clipboard();
				s.emit("pairing-start", "view", Vec::new());
			}),
		)
		.child(
			action_button(
				kit,
				"settings-pairing-start-control".to_owned(),
				"Create control link".to_owned(),
				kit.c.text_base,
			)
			.on_press(|s: &mut State| {
				s.clear_pairing_clipboard();
				s.emit("pairing-start", "control", Vec::new());
			}),
		)
}

fn stop_button(kit: &Kit) -> El {
	action_button(
		kit,
		"settings-pairing-stop".to_owned(),
		"Stop pairing".to_owned(),
		kit.c.danger.fg,
	)
	.on_press(|s: &mut State| {
		s.clear_pairing_clipboard();
		s.emit_simple("pairing-stop");
	})
}

fn link_actions(kit: &Kit, link: &str) -> El {
	let copy_link = link.to_owned();
	let open_link = link.to_owned();
	row()
		.gap(8.0)
		.flex_wrap()
		.child(
			action_button(
				kit,
				"settings-pairing-copy".to_owned(),
				"Copy link".to_owned(),
				kit.c.text_base,
			)
			.on_press_tx(move |s: &mut State, tx: &mut Tx| {
				s.clear_pairing_clipboard();
				s.pairing_copy =
					Some(tx.copy_secret(copy_link.clone(), std::time::Duration::from_secs(300)));
			}),
		)
		.child(
			action_button(
				kit,
				"settings-pairing-open".to_owned(),
				"Open link".to_owned(),
				kit.c.text_base,
			)
			.on_press_tx(move |s: &mut State, tx: &mut Tx| {
				if tx.open_url(&open_link).is_err() {
					s.settings_status = "Could not open the pairing link. Copy it instead.".to_owned();
				}
			}),
		)
}

fn sharing_note(kit: &Kit, title: &str) -> El {
	row()
		.w_full()
		.gap(4.0)
		.flex_wrap()
		.child(text("Sharing:".to_owned()).font(UI).color(kit.c.text_muted))
		.child(
			text(title.to_owned())
				.font(UI_MED)
				.color(kit.c.text_base)
				.wrap_anywhere()
				.min_w(0.0),
		)
}

fn scope_note(kit: &Kit, access: &str) -> El {
	let (label, detail) = if access == "control" {
		(
			"Control",
			"This device can read the chat, send and steer prompts, and stop the current turn. \
			 Questions and approvals still appear only on this desktop.",
		)
	} else {
		(
			"View only",
			"This device can read the chat as it happens. It cannot send or steer prompts, stop the \
			 agent, or answer questions.",
		)
	};
	col()
		.w_full()
		.gap(2.0)
		.child(text(label.to_owned()).font(UI_MED).color(kit.c.text_base))
		.child(note(kit, detail))
}

fn status_tag(_kit: &Kit, label: &str, color: Color) -> El {
	row()
		.gap(4.0)
		.center_y()
		.child(el().size(6.0, 6.0).radius(3.0).fill(color).a11y_hidden())
		.child(text(label.to_owned()).font(UI).color(color))
}

fn qr_grid(rows: &[String], cell: usize) -> Option<El> {
	let size = rows.len();
	if size == 0 || size > QR_MAX_MODULES {
		return None;
	}
	if rows
		.iter()
		.any(|row| row.len() != size || !row.bytes().all(|module| module == b'0' || module == b'1'))
	{
		return None;
	}
	Some(memo("settings-pairing-qr", (rows, cell), || {
		let dimension = (size + 8) * cell;
		let mut image = vec![255; dimension * dimension * 4];
		for (y, modules) in rows.iter().enumerate() {
			for (x, module) in modules.bytes().enumerate() {
				if module != b'1' {
					continue;
				}
				let start_x = (x + 4) * cell;
				let start_y = (y + 4) * cell;
				for dy in 0..cell {
					let start = ((start_y + dy) * dimension + start_x) * 4;
					for pixel in image[start..start + cell * 4].chunks_exact_mut(4) {
						pixel[..3].fill(0);
					}
				}
			}
		}
		let pixels = Pixels::new();
		pixels.set(dimension as u32, dimension as u32, image);
		el()
			.size(dimension as f32, dimension as f32)
			.pixels(&pixels)
			.a11y_hidden()
	}))
}

#[cfg(test)]
mod tests {
	use rune::{Env, Runtime};

	use super::{super::Page, *};
	use crate::{Command, DesktopPairing, DesktopWorkspace};

	fn pairing_state(phase: &str, access: &str) -> State {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace::default())));
		state.settings =
			Some(super::super::Screen { page: Page::Pairing, ..super::super::Screen::default() });
		state.pairing = DesktopPairing {
			state: phase.to_owned(),
			access: access.to_owned(),
			title: "Fixture chat".to_owned(),
			..DesktopPairing::default()
		};
		state
	}

	fn runtime(state: State) -> Runtime<State> {
		let mut rt =
			Runtime::new(state, super::super::super::view, (980.0, 760.0), Env::new(false, 1.0));
		rt.poll = Some(super::super::super::apply_window_requests);
		rt.frame(0.0);
		rt
	}

	#[test]
	fn idle_offers_both_access_levels_and_states_the_control_scope() {
		let rt = runtime(pairing_state("idle", "view"));
		assert!(rt.find("settings-pairing-start-view").is_some());
		assert!(rt.find("settings-pairing-start-control").is_some());
		assert!(rt.find("settings-pairing-stop").is_none());
		let rendered: String = rt
			.elements()
			.into_iter()
			.filter_map(|element| element.text)
			.collect::<Vec<_>>()
			.join(" ");
		assert!(rendered.contains("Questions and approvals still appear only on this desktop."));
		assert!(rendered.contains("cannot send or steer prompts"));
	}

	#[test]
	fn consuming_an_invitation_clears_its_clipboard_copy_and_hides_the_qr() {
		const LINK: &str = "https://relay.example.com/#wss://relay.example.com/r/room.key";
		let mut state = pairing_state("waiting", "control");
		state.pairing.link = LINK.to_owned();
		state.pairing.qr = vec!["101".to_owned(), "010".to_owned(), "111".to_owned()];
		let mut rt = runtime(state);
		let clipboard = rune::clipboard::memory();
		rt.use_clipboard(&clipboard);
		assert!(rt.find("settings-pairing-qr").is_some());
		let (x, y) = rt.find("settings-pairing-copy").expect("copy invitation");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert_eq!(clipboard.text().as_deref().map(String::as_str), Some(LINK));

		rt.update(|s, _| {
			s.apply(Command::Pairing(Box::new(DesktopPairing {
				state: "paired".into(),
				device: "Pixel".into(),
				..DesktopPairing::default()
			})));
		});
		rt.frame(0.0);
		assert!(clipboard.text().is_none());
		assert!(rt.find("settings-pairing-qr").is_none());
		assert!(rt.find("settings-pairing-stop").is_some());
	}

	#[test]
	fn paired_names_the_device_and_keeps_stop_available() {
		let mut state = pairing_state("paired", "view");
		state.pairing.device = "Pixel".to_owned();
		let rt = runtime(state);
		assert!(rt.find("settings-pairing-stop").is_some());
		let rendered: String = rt
			.elements()
			.into_iter()
			.filter_map(|element| element.text)
			.collect::<Vec<_>>()
			.join(" ");
		assert!(rendered.contains("Pixel is connected to this chat."));
	}

	#[test]
	fn expired_invitation_reports_the_error_and_offers_a_new_link() {
		let mut state = pairing_state("error", "view");
		state.pairing.message = "The pairing link expired. Create a new one.".to_owned();
		let rt = runtime(state);
		assert!(rt.find("settings-pairing-start-view").is_some());
		let rendered: String = rt
			.elements()
			.into_iter()
			.filter_map(|element| element.text)
			.collect::<Vec<_>>()
			.join(" ");
		assert!(rendered.contains("The pairing link expired. Create a new one."));
	}

	#[test]
	fn malformed_qr_rows_are_not_drawn() {
		let mut state = pairing_state("waiting", "view");
		state.pairing.qr = vec!["101".to_owned(), "01".to_owned()];
		let rt = runtime(state);
		assert!(rt.find("settings-pairing-qr").is_none());
	}
}
