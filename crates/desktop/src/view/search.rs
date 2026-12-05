use rune::{El, Icon, Key, KeyEvent, TextEdit, Tx, icon, row, text, text_input};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{State, navigation, style::UI, timeline};
use crate::DesktopRow;

pub(super) const INPUT: &str = "session-search";
const TRIGGER: &str = "find-trigger";

#[derive(Default)]
pub(super) struct Find {
	pub(super) visible: bool,
	query:              TextEdit,
	needle:             String,
	hits:               Vec<usize>,
	current:            usize,
	return_focus:       &'static str,
}

impl Find {
	pub(super) fn refresh(&mut self, rows: &[DesktopRow]) {
		self.hits.clear();
		if !self.needle.is_empty() {
			self.hits.extend(
				rows
					.iter()
					.enumerate()
					.filter_map(|(index, row)| matches(row, &self.needle).then_some(index)),
			);
		}
		self.current = self.current.min(self.hits.len().saturating_sub(1));
	}

	pub(super) fn update_row(&mut self, index: usize, row: &DesktopRow) {
		if self.needle.is_empty() {
			return;
		}
		match (self.hits.binary_search(&index), matches(row, &self.needle)) {
			(Ok(position), false) => {
				self.hits.remove(position);
				self.current = if position < self.current {
					self.current - 1
				} else {
					self.current.min(self.hits.len().saturating_sub(1))
				};
			},
			(Err(position), true) => {
				if !self.hits.is_empty() && position <= self.current {
					self.current += 1;
				}
				self.hits.insert(position, index);
			},
			_ => {},
		}
	}

	pub(super) fn active(&self) -> Option<usize> {
		self
			.visible
			.then(|| self.hits.get(self.current).copied())
			.flatten()
	}
}

fn matches(row: &DesktopRow, needle: &str) -> bool {
	[Some(row.label.as_str()), row.summary.as_deref(), Some(row.text.as_str())]
		.into_iter()
		.flatten()
		.any(|value| value.to_lowercase().contains(needle))
}

pub(super) fn open(s: &mut State, tx: &mut Tx) {
	if s.navigation.home || s.settings.is_some() || s.rows.is_empty() {
		return;
	}
	super::browser::hide(s);
	if !s.find.visible {
		s.find.refresh(&s.rows);
		s.find.visible = true;
		s.find.return_focus = if tx.focus_within(TRIGGER) {
			TRIGGER
		} else {
			"composer"
		};
		select(s, tx, 0);
	}
	tx.focus_when_shown(INPUT, tx.by_keys());
}

fn close(s: &mut State, tx: &mut Tx) {
	s.find.visible = false;
	tx.focus_when_shown(s.find.return_focus, tx.by_keys());
}

fn query_changed(s: &mut State, tx: &mut Tx) {
	s.find.needle = s.find.query.text.trim().to_lowercase();
	s.find.current = 0;
	s.find.refresh(&s.rows);
	select(s, tx, 0);
}

fn select(s: &mut State, tx: &mut Tx, offset: isize) {
	let len = s.find.hits.len();
	if len != 0 {
		s.find.current = (s.find.current as isize + offset).rem_euclid(len as isize) as usize;
		let index = s.find.hits[s.find.current];
		tx.scroll_into_view(timeline::row_key(index, &s.rows[index]));
	}
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	match event.key {
		Key::Enter => select(s, tx, if event.mods.shift { -1 } else { 1 }),
		Key::Escape => close(s, tx),
		_ => return false,
	}
	true
}

fn button(kit: &Kit, key: &str, label: &'static str, glyph: &'static Icon) -> El {
	navigation::button(kit, key)
		.size(30.0, 30.0)
		.center()
		.label_static(label)
		.help(label)
		.child(icon(glyph, 16.0).color(kit.c.icon_muted).a11y_hidden())
}

pub(super) fn trigger(s: &State, kit: &Kit) -> Option<El> {
	(!s.rows.is_empty() && s.dialog.is_none()).then(|| {
		button(kit, TRIGGER, "Find in session", &icons::MAGNIFYING_GLASS)
			.expanded(s.find.visible)
			.on_press_tx(|s: &mut State, tx| {
				if s.find.visible {
					close(s, tx)
				} else {
					open(s, tx)
				}
			})
	})
}

pub(super) fn view(s: &State, kit: &Kit) -> Option<El> {
	if !s.find.visible || s.dialog.is_some() {
		return None;
	}
	let count = s.find.hits.len();
	let no_matches = count == 0;
	let status = if s.find.needle.is_empty() {
		String::new()
	} else if no_matches {
		"No matching entries".to_owned()
	} else {
		format!("{} of {}", s.find.current + 1, count)
	};
	let query = text_input(&s.find.query, UI)
		.key(INPUT)
		.single_line()
		.label_static("Find in session")
		.grow(1.0)
		.shrink()
		.min_w(0.0)
		.color(kit.c.text_base)
		.placeholder("Find in session", kit.c.text_faint)
		.caret(kit.c.text_base, kit.selection())
		.on_edit(|s: &mut State| &mut s.find.query)
		.on_input_change(query_changed)
		.on_input_key(on_key);
	Some(
		row()
			.key("session-find-bar")
			.w_full()
			.h(40.0)
			.px(14.0)
			.gap(4.0)
			.center_y()
			.fill(kit.c.layer_01)
			.child(
				icon(&icons::MAGNIFYING_GLASS, 16.0)
					.color(kit.c.icon_muted)
					.a11y_hidden(),
			)
			.child(query)
			.child(
				text(status)
					.role("status")
					.font(UI)
					.color(kit.c.text_muted)
					.px(5.0),
			)
			.child(
				button(kit, "find-previous", "Previous match", &icons::ARROW_UP)
					.disabled(no_matches)
					.opacity(if no_matches { 0.5 } else { 1.0 })
					.on_press_tx(|s: &mut State, tx| select(s, tx, -1)),
			)
			.child(
				button(kit, "find-next", "Next match", &icons::CHEVRON_DOWN)
					.disabled(no_matches)
					.opacity(if no_matches { 0.5 } else { 1.0 })
					.on_press_tx(|s: &mut State, tx| select(s, tx, 1)),
			)
			.child(button(kit, "find-close", "Close find", &icons::CLOSE).on_press_tx(close)),
	)
}
