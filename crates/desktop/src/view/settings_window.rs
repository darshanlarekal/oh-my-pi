//! Detached Settings: a second Rune window sharing this app's event loop.
//!
//! Its state is a normal [`State`] that only receives the settings
//! publications. The window starts hidden and is shown by the Settings page's
//! "Open in separate window" affordance; closing it hides it and keeps the
//! chat in the main window running.

use std::sync::{Arc, Mutex};

use rune::{AppSpec, Key, KeyEvent, Tx, WindowOptions, WindowSpec};

use super::{State, apply_window_requests, picker, settings, view};
use crate::Emitter;

pub(super) fn spec(
	emitter: Emitter,
	window: Arc<Mutex<Option<rune::WindowHandle>>>,
) -> WindowSpec<State> {
	let app = rune::App::new(AppSpec {
		min_size: Some((720.0, 560.0)),
		fonts: rune_theme_opencode::FONTS,
		families: rune_theme_opencode::FAMILIES,
		poll: Some(apply_window_requests),
		on_key: Some(shortcut),
		..AppSpec::new("Settings", (1080.0, 800.0), State::default, view)
	})
	.args(Vec::new())
	.init(move || {
		let handle = window.lock().unwrap_or_else(|e| e.into_inner()).clone();
		let mut state = State::default();
		state.emitter = emitter;
		state.settings = Some(settings::Screen::default());
		state.settings_detached = true;
		state.pending_focus = Some(settings::FOCUS);
		state.settings_window = handle;
		state
	});
	WindowSpec::from_app("settings", app)
		.options(WindowOptions { visible: false, ..WindowOptions::default() })
}

/// Keys that belong to the window rather than the Settings page. Controls keep
/// their own typing and shortcut handling; Back and Escape close this window
/// without touching the main window's chat.
fn shortcut(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	match event.key {
		Key::Escape if s.picker.is_some() => {
			picker::close(s, tx);
			true
		},
		Key::Escape if s.provider_login.is_some() => {
			settings::cancel_provider_login(s);
			true
		},
		Key::Escape | Key::Command('w') | Key::Command(',') => {
			s.picker = None;
			tx.close_window();
			true
		},
		_ => false,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_settings_window_starts_hidden_before_the_affordance_opens_it() {
		let spec = spec(Arc::default(), Arc::new(Mutex::new(None)));
		assert_eq!(spec.key, "settings");
		assert!(!spec.options.visible, "opening Settings must not show a second window");
	}
}
