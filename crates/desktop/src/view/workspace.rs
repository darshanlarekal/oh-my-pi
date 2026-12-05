//! Project Files and Review, mounted beside the conversation or, when the
//! window is narrow, in place of the timeline.
//!
//! The pane is a browser-like Files list plus a working-tree Review: directory
//! navigation stays inside the active project, and a file press shows a bounded
//! text preview or the real staged/unstaged patch. Every read comes from a
//! `workspace-pane` action answered by the worker; this module only owns the
//! navigation state, request ordering, and presentation.

use std::borrow::Cow;

mod diff;

use diff::{Anchor, Side};
use rune::{
	Current, El, GrowthSpec, Icon, Key, KeyEvent, Mods, ScrollSpec, TextEdit, TextStyle, Tx,
	auto_grow, col, el, icon, row, spacer, text, text_input,
};
use rune_kit::{Button, ButtonVariant, Kit};
use rune_theme_opencode::{file_icons, icons};

use super::{
	State, navigation,
	style::{CODE, UI, UI_MED},
};
use crate::{DesktopAnswer, DesktopPane, DesktopPaneEntry};

const ROW_H: f32 = 32.0;
const LIST: &str = "workspace-list";
const BACK: &str = "workspace-back";
const REFRESH: &str = "workspace-refresh";
const CLOSE: &str = "workspace-close";
const COMMENT: &str = "workspace-comment";
const COMMENT_NOTE: &str = "workspace-comment-note";
const COMMENT_CANCEL: &str = "workspace-comment-cancel";
const COMMENT_ADD: &str = "workspace-comment-add";
const BADGE: TextStyle = TextStyle::new(11.0, 530.0).mono().lh(14.0);
const GUTTER: TextStyle = TextStyle::new(12.0, 440.0).mono().lh(20.0);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Section {
	#[default]
	Files,
	Review,
}

impl Section {
	fn key(self) -> &'static str {
		match self {
			Self::Files => "files",
			Self::Review => "review",
		}
	}

	fn action(self) -> &'static str {
		match self {
			Self::Files => "files",
			Self::Review => "changes",
		}
	}

	fn title(self) -> &'static str {
		match self {
			Self::Files => "Files",
			Self::Review => "Review",
		}
	}

	fn empty_list(self) -> &'static str {
		match self {
			Self::Files => "This folder is empty.",
			Self::Review => "No changes in the working tree.",
		}
	}
}

/// The line-comment gesture: selection follows the detail scroll's focus,
/// and the editor keeps the exact anchor it opened on so a refresh cannot
/// silently move the note to another line.
#[derive(Default)]
struct Comments {
	selecting: bool,
	selected:  Option<usize>,
	target:    Option<Anchor>,
	note:      TextEdit,
	stale:     bool,
}

/// Local navigation and content state for the Files/Review pane.
#[derive(Default)]
pub(crate) struct Pane {
	open:              bool,
	section:           Section,
	project:           String,
	dir:               String,
	file:              Option<String>,
	entries:           Vec<DesktopPaneEntry>,
	entries_revision:  u64,
	entries_truncated: bool,
	text:              String,
	line_starts:       Vec<usize>,
	anchors:           Vec<Anchor>,
	comments:          Comments,
	text_revision:     u64,
	text_truncated:    bool,
	error:             String,
	loading:           bool,
	pending:           Option<String>,
	seq:               u64,
}

impl Pane {
	pub(crate) fn is_open(&self) -> bool {
		self.open
	}

	fn can_back(&self) -> bool {
		self.file.is_some() || (self.section == Section::Files && !self.dir.is_empty())
	}

	fn shows_truncated(&self) -> bool {
		if self.file.is_some() {
			self.text_truncated
		} else {
			self.entries_truncated
		}
	}

	fn list_key(&self) -> String {
		format!("{LIST}:{}:{}", self.section.key(), self.dir)
	}

	fn detail_key(&self) -> String {
		format!("workspace-detail:{}:{}", self.section.key(), self.file.as_deref().unwrap_or(""))
	}

	fn reset_entries(&mut self) {
		self.entries.clear();
		self.entries_revision = self.entries_revision.wrapping_add(1);
		self.entries_truncated = false;
	}

	fn set_entries(&mut self, entries: Vec<DesktopPaneEntry>) {
		self.entries = entries;
		self.entries_revision = self.entries_revision.wrapping_add(1);
	}

	fn clear_text(&mut self) {
		self.drop_unstable_selection();
		self.text.clear();
		self.line_starts.clear();
		self.anchors.clear();
		self.text_revision = self.text_revision.wrapping_add(1);
		self.text_truncated = false;
		self.validate_comment();
	}

	fn set_text(&mut self, text: String, diff_prefix: &str, untracked: bool) {
		self.drop_unstable_selection();
		self.text = text;
		self.line_starts.clear();
		if !self.text.is_empty() {
			let length = self.text.len();
			self.line_starts.push(0);
			for (index, byte) in self.text.bytes().enumerate() {
				if byte == b'\n' && index + 1 < length {
					self.line_starts.push(index + 1);
				}
			}
		}
		self.rebuild_anchors(diff_prefix, untracked);
		self.text_revision = self.text_revision.wrapping_add(1);
	}

	/// A refresh while choosing a line has no note to validate, so start the
	/// choice again rather than letting the same row number select new text.
	fn drop_unstable_selection(&mut self) {
		if self.comments.target.is_none() && self.comments.selecting {
			self.comments.selecting = false;
			self.comments.selected = None;
		}
	}

	/// Anchors are rebuilt once per answer, not per rendered row: large
	/// patches stay a linear parse while scrolling only asks for the rows on
	/// screen.
	fn rebuild_anchors(&mut self, diff_prefix: &str, untracked: bool) {
		self.anchors = match self.file.as_deref() {
			Some(path) if !self.text.is_empty() => {
				if self.section == Section::Review {
					diff::parse(&self.text, diff_prefix, untracked.then_some(path))
				} else {
					let path = path.to_owned();
					(0..self.line_count())
						.map(|row| Anchor {
							row,
							path: path.clone(),
							side: Side::File,
							line: (row + 1) as u32,
							excerpt: self.line(row).to_owned(),
						})
						.collect()
				}
			},
			_ => Vec::new(),
		};
		self.validate_comment();
	}

	fn anchor_at(&self, row: usize) -> Option<&Anchor> {
		let index = self.anchors.partition_point(|anchor| anchor.row < row);
		self.anchors.get(index).filter(|anchor| anchor.row == row)
	}

	fn has_anchors(&self) -> bool {
		!self.anchors.is_empty()
	}

	fn comment_active(&self) -> bool {
		self.comments.selecting || self.comments.target.is_some()
	}

	fn discard_comment(&mut self) {
		let comments = &mut self.comments;
		comments.selecting = false;
		comments.selected = None;
		comments.target = None;
		comments.note.replace_text("");
		comments.stale = false;
	}

	/// A refresh can replace the patch under an open editor. Keep the note
	/// only while its path, side, line and excerpt still match an anchor;
	/// otherwise mark it stale so Add cannot attach it to different text.
	fn validate_comment(&mut self) {
		let Some(target) = self.comments.target.as_ref() else {
			return;
		};
		let found = self
			.anchors
			.iter()
			.find(|anchor| {
				anchor.path == target.path
					&& anchor.side == target.side
					&& anchor.line == target.line
					&& anchor.excerpt == target.excerpt
			})
			.cloned();
		if let Some(anchor) = found {
			self.comments.selected = Some(anchor.row);
			self.comments.target = Some(anchor);
			self.comments.stale = false;
		} else {
			self.comments.selected = None;
			self.comments.stale = true;
		}
	}

	fn start_comment(&mut self) -> Option<usize> {
		let row = self.anchors.first()?.row;
		self.comments.selecting = true;
		self.comments.selected = Some(row);
		self.comments.target = None;
		self.comments.note.replace_text("");
		self.comments.stale = false;
		Some(row)
	}

	fn move_comment(&mut self, forward: bool) -> Option<usize> {
		let length = self.anchors.len();
		if length == 0 {
			self.comments.selected = None;
			return None;
		}
		let current = self
			.comments
			.selected
			.and_then(|row| self.anchors.iter().position(|anchor| anchor.row == row));
		let index = current.unwrap_or(if forward { 0 } else { length - 1 });
		let next = if forward {
			(index + 1).min(length - 1)
		} else {
			index.saturating_sub(1)
		};
		let row = self.anchors[next].row;
		self.comments.selected = Some(row);
		self.comments.selecting = true;
		Some(row)
	}

	fn open_comment(&mut self, row: usize) -> Option<usize> {
		let anchor = self.anchor_at(row)?.clone();
		self.comments.selected = Some(anchor.row);
		self.comments.target = Some(anchor.clone());
		self.comments.note.replace_text("");
		self.comments.stale = false;
		self.comments.selecting = false;
		Some(anchor.row)
	}

	fn target_valid(&self) -> bool {
		let Some(target) = self.comments.target.as_ref() else {
			return false;
		};
		!self.comments.stale
			&& self.anchors.iter().any(|anchor| {
				anchor.path == target.path
					&& anchor.side == target.side
					&& anchor.line == target.line
					&& anchor.excerpt == target.excerpt
			})
	}

	fn line_count(&self) -> usize {
		if self.text.is_empty() {
			0
		} else {
			self.line_starts.len()
		}
	}

	fn line(&self, index: usize) -> &str {
		let Some(&start) = self.line_starts.get(index) else {
			return "";
		};
		let end = self.line_starts.get(index + 1).map_or_else(
			|| {
				self
					.text
					.len()
					.saturating_sub(usize::from(self.text.ends_with('\n')))
			},
			|next| next.saturating_sub(1),
		);
		let line = self.text.get(start..end).unwrap_or("");
		line.strip_suffix('\r').unwrap_or(line)
	}

	fn reset_scope(&mut self) {
		self.discard_comment();
		self.dir.clear();
		self.file = None;
		self.reset_entries();
		self.clear_text();
		self.error.clear();
		self.loading = false;
		self.pending = None;
	}
}

/// Fold one worker answer into the pane, dropping a response that was
/// superseded by newer navigation, a refresh, close, or project change.
pub(crate) fn apply(pane: &mut Pane, panel: DesktopPane) {
	if pane.pending.as_deref() != Some(panel.request_id.as_str()) {
		return;
	}
	pane.pending = None;
	pane.loading = false;
	pane.error = panel.error;
	match panel.kind.as_str() {
		"files" => {
			pane.discard_comment();
			pane.dir = panel.path;
			pane.file = None;
			pane.entries_truncated = panel.truncated;
			pane.set_entries(panel.entries);
			pane.clear_text();
		},
		"changes" => {
			pane.discard_comment();
			pane.file = None;
			pane.entries_truncated = panel.truncated;
			pane.set_entries(panel.entries);
			pane.clear_text();
		},
		"file" | "diff" => {
			if pane.file.as_deref() != Some(panel.path.as_str()) {
				pane.discard_comment();
			}
			pane.file = (!panel.path.is_empty()).then_some(panel.path);
			pane.text_truncated = panel.truncated;
			pane.set_text(
				panel.text,
				panel.diff_prefix.as_deref().unwrap_or(""),
				panel.diff_untracked.unwrap_or(false),
			);
		},
		_ => {},
	}
}

pub(crate) fn controls(s: &State, kit: &Kit) -> El {
	let pane = &s.workspace_panel;
	let visible = pane.open && !s.context_panel.is_open();
	row()
		.key("workspace-controls")
		.gap(2.0)
		.child(control(kit, Section::Files, visible && pane.section == Section::Files))
		.child(control(kit, Section::Review, visible && pane.section == Section::Review))
}

fn control(kit: &Kit, section: Section, active: bool) -> El {
	let glyph = match (section, active) {
		(Section::Review, true) => &icons::REVIEW_ACTIVE,
		(Section::Review, false) => &icons::REVIEW,
		(Section::Files, _) => &icons::FILE_TREE_ACTIVE,
	};
	let help = match section {
		Section::Files => "Project files (Ctrl+Shift+E)",
		Section::Review => "Review working-tree changes",
	};
	let item = navigation::button(kit, format!("workspace-control-{}", section.key()))
		.size(28.0, 28.0)
		.center()
		.label_static(section.title())
		.help(help)
		.child(
			icon(glyph, 16.0)
				.color(if active {
					kit.c.text_base
				} else {
					kit.c.icon_muted
				})
				.a11y_hidden(),
		)
		.on_press_tx(move |s: &mut State, tx| toggle_section(s, section, tx));
	if active {
		item.fill(kit.c.layer_01).current(Current::Page)
	} else {
		item
	}
}

pub(crate) fn view(s: &State, kit: &Kit, width: f32) -> Option<El> {
	if !s.workspace_panel.is_open() {
		return None;
	}
	let compact = width < 340.0;
	let pad = if compact { 8.0 } else { 12.0 };
	Some(
		col()
			.key("workspace-pane")
			.role("region")
			.label_static(match s.workspace_panel.section {
				Section::Files => "Project files",
				Section::Review => "Working-tree review",
			})
			.w_full()
			.h_full()
			.grow(1.0)
			.min_w(0.0)
			.min_h(0.0)
			.fill(kit.c.bg_base)
			.child(header(s, kit, pad))
			.child(rule(kit))
			.child(path_row(s, kit, pad))
			.child(body(s, kit, pad))
			.on_key_preview(|s: &mut State, event, tx| {
				if event.key != Key::Escape || tx.key_repeat() {
					return false;
				}
				if s.workspace_panel.comment_active() {
					cancel_comment(s, tx);
					return true;
				}
				let detail = s.workspace_panel.file.is_some();
				let can_up =
					s.workspace_panel.section == Section::Files && !s.workspace_panel.dir.is_empty();
				if detail || can_up {
					go_back(s, tx);
				} else {
					close(s, tx);
				}
				true
			}),
	)
}

fn header(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.workspace_panel;
	let mut head = row()
		.key("workspace-header")
		.w_full()
		.h(44.0)
		.px(pad)
		.gap(2.0)
		.center_y();
	if pane.can_back() {
		let help = if pane.file.is_some() {
			"Back to the file list"
		} else {
			"Up one folder"
		};
		head = head.child(
			icon_button(kit, BACK, "Back", help, &icons::ARROW_LEFT)
				.on_press_tx(|s: &mut State, tx| go_back(s, tx)),
		);
	}
	head
		.child(section_tab(kit, Section::Files, pane.section == Section::Files))
		.child(section_tab(kit, Section::Review, pane.section == Section::Review))
		.child(spacer())
		.child(
			icon_button(kit, REFRESH, "Refresh", "Refresh this view", &icons::REFRESH)
				.on_press_tx(|s: &mut State, _| reload(s)),
		)
		.child(
			icon_button(kit, CLOSE, "Close", "Close files and review", &icons::CLOSE)
				.on_press_tx(close),
		)
}

fn section_tab(kit: &Kit, section: Section, active: bool) -> El {
	let item = navigation::button(kit, format!("workspace-tab-{}", section.key()))
		.h(28.0)
		.px(8.0)
		.gap(6.0)
		.label_static(section.title())
		.help(format!("Show {}", section.title().to_lowercase()))
		.child(
			text(section.title())
				.font(if active { UI_MED } else { UI })
				.color(if active {
					kit.c.text_base
				} else {
					kit.c.text_muted
				}),
		)
		.on_press_tx(move |s: &mut State, tx| select_section(s, section, tx));
	if active {
		item.fill(kit.c.layer_01).current(Current::Page)
	} else {
		item
	}
}

fn path_row(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.workspace_panel;
	let detail = pane.file.is_some();
	let shown = if let Some(file) = &pane.file {
		file.clone()
	} else {
		let project = if s.workspace.project_name.is_empty() {
			"Project"
		} else {
			&s.workspace.project_name
		};
		if pane.dir.is_empty() {
			project.to_owned()
		} else {
			format!("{project} / {}", pane.dir.replace('/', " / "))
		}
	};
	let mut line = row()
		.key("workspace-path")
		.w_full()
		.h(32.0)
		.px(pad)
		.gap(4.0)
		.center_y()
		.child(
			text(shown.clone())
				.font(UI)
				.color(kit.c.text_muted)
				.min_w(0.0)
				.shrink()
				.truncate()
				.help(shown),
		);
	line = line.child(spacer());
	if detail {
		if pane.has_anchors() {
			line = line
				.child(comment_button(kit, pane.comments.selecting || pane.comments.target.is_some()));
		}
		line = line.child(
			small_icon_button(kit, "workspace-copy-path", "Copy path", "Copy path", &icons::COPY)
				.on_press_tx(|s: &mut State, tx| {
					if let Some(path) = s.workspace_panel.file.clone() {
						tx.copy(path);
					}
				}),
		);
		if !pane.text.is_empty() {
			let help = if pane.text_truncated {
				"Copy the shown preview"
			} else if pane.section == Section::Review {
				"Copy diff"
			} else {
				"Copy file content"
			};
			line = line.child(
				small_icon_button(kit, "workspace-copy-content", "Copy content", help, &icons::CODE)
					.on_press_tx(|s: &mut State, tx| tx.copy(s.workspace_panel.text.clone())),
			);
		}
	} else if !pane.entries.is_empty() {
		let count = pane.entries.len();
		let noun = match (pane.section, count) {
			(Section::Review, 1) => "change",
			(Section::Review, _) => "changes",
			(Section::Files, 1) => "item",
			(Section::Files, _) => "items",
		};
		line = line.child(
			text(format!("{count} {noun}"))
				.font(UI)
				.color(kit.c.text_muted),
		);
	}
	line
}

fn body(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.workspace_panel;
	let mut body = col()
		.key("workspace-body")
		.w_full()
		.grow(1.0)
		.min_w(0.0)
		.min_h(0.0);
	if pane.loading {
		body = body.child(
			row().w_full().h(26.0).px(pad).center_y().child(
				text("Loading…")
					.role("status")
					.font(UI)
					.color(kit.c.text_muted),
			),
		);
	}
	if !pane.error.is_empty() {
		body = body.child(error_row(kit, pad, &pane.error));
	}
	if pane.shows_truncated() {
		body = body.child(
			row().w_full().h(24.0).px(pad).center_y().child(
				text(if pane.file.is_some() {
					"Preview truncated to keep the panel responsive."
				} else {
					"Only the start of this list is shown."
				})
				.font(UI)
				.color(kit.c.warning.fg)
				.wrap_anywhere(),
			),
		);
	}
	if pane.file.is_some() {
		if pane.text.is_empty() {
			if pane.error.is_empty() && !pane.loading {
				body = body.child(empty_centered(
					kit,
					if pane.section == Section::Review {
						"No changes to show for this file."
					} else {
						"This file is empty."
					},
					pad,
				));
			}
		} else {
			body = body.child(detail_scroll(s, kit));
		}
		if let Some(panel) = comment_panel(s, kit, pad) {
			body = body.child(panel);
		}
	} else {
		body = body.child(entry_scroll(s, kit, pad));
	}
	body
}

fn entry_scroll(s: &State, kit: &Kit, pad: f32) -> El {
	let pane = &s.workspace_panel;
	let content = if pane.entries.is_empty() {
		let mut empty = col().w_full().min_w(0.0);
		if !pane.loading && pane.error.is_empty() {
			empty = empty.child(
				col().w_full().items_center().px(pad).pt(32.0).child(
					text(pane.section.empty_list())
						.font(UI)
						.color(kit.c.text_muted)
						.max_w(280.0)
						.wrap(),
				),
			);
		}
		empty
	} else {
		let row_kit = kit.clone();
		col()
			.key(format!("workspace-entry-rows:{}", pane.entries_revision))
			.w_full()
			.growth(GrowthSpec::default())
			.virtual_rows(
				pane.entries.len(),
				ROW_H,
				|s: &State, index| Cow::Owned(entry_key(&s.workspace_panel.entries[index].path)),
				move |s: &State, index| entry_row(s, &row_kit, index),
			)
			.virtual_rows_version(pane.entries_revision)
	};
	kit.scroll_bar(
		col()
			.key(pane.list_key())
			.role("list")
			.label_static(match pane.section {
				Section::Files => "Project files",
				Section::Review => "Working-tree changes",
			})
			.w_full()
			.grow(1.0)
			.min_h(0.0)
			.scroll(ScrollSpec::default())
			.scroll_edge_fade(12.0)
			.focusable(true)
			.focus_ring(2.0, -2.0, kit.c.border_focus)
			.on_key(|s: &mut State, event, tx| list_keypress(s, event, tx))
			.child(content),
	)
}

fn detail_scroll(s: &State, kit: &Kit) -> El {
	let pane = &s.workspace_panel;
	let diff = pane.section == Section::Review;
	let row_kit = kit.clone();
	let rows = col()
		.key(format!("workspace-text-rows:{}", pane.text_revision))
		.w_full()
		.growth(GrowthSpec::default())
		.virtual_rows(
			pane.line_count(),
			21.0,
			|_: &State, index| Cow::Owned(line_key(index)),
			move |s: &State, index| {
				if diff {
					diff_line(s, &row_kit, index)
				} else {
					file_line(s, &row_kit, index)
				}
			},
		)
		.virtual_rows_version(pane.text_revision);
	kit.scroll_bar(
		col()
			.key(pane.detail_key())
			.role("document")
			.label_static(if diff { "File diff" } else { "File preview" })
			.w_full()
			.grow(1.0)
			.min_h(0.0)
			.scroll(ScrollSpec::default())
			.scroll_edge_fade(12.0)
			.focusable(true)
			.focus_ring(2.0, -2.0, kit.c.border_focus)
			.on_key(|s: &mut State, event, tx| detail_keypress(s, event, tx))
			.child(rows),
	)
}

fn entry_row(s: &State, kit: &Kit, index: usize) -> El {
	let Some(entry) = s.workspace_panel.entries.get(index) else {
		return row().h(ROW_H);
	};
	let is_dir = entry.kind.ends_with("dir");
	let label = if entry.label.is_empty() {
		entry.path.rsplit('/').next().unwrap_or(&entry.path)
	} else {
		entry.label.as_str()
	};
	let path = entry.path.clone();
	let help = if entry.status.is_empty() {
		path.clone()
	} else {
		format!("{path}\n{}", status_label(entry))
	};
	let key = entry_key(&path);
	let mut item = navigation::button(kit, key)
		.w_full()
		.h(ROW_H)
		.px(8.0)
		.gap(8.0)
		.label(format!("{label}, {}", kind_label(entry)))
		.help(help)
		.child(icon(entry_icon(entry), 16.0).a11y_hidden())
		.child(
			text(label.to_owned())
				.font(if is_dir { UI_MED } else { UI })
				.color(kit.c.text_base)
				.min_w(0.0)
				.shrink()
				.truncate(),
		)
		.child(spacer());
	if !entry.status.is_empty() {
		item = item.child(status_badge(kit, entry));
	}
	if is_dir {
		item = item.child(
			icon(&icons::CHEVRON_RIGHT, 14.0)
				.color(kit.c.icon_faint)
				.a11y_hidden(),
		);
	}
	let key_path = path.clone();
	let press_path = path;
	item
		.on_key(move |s: &mut State, event, tx| entry_keypress(s, event, tx, &key_path))
		.on_press_tx(move |s: &mut State, tx| activate_entry(s, &press_path, tx))
}

fn status_badge(kit: &Kit, entry: &DesktopPaneEntry) -> El {
	let (foreground, background) = match entry.kind.as_str() {
		"untracked" => (kit.c.success.fg, kit.alpha(kit.c.success.fg, 0.12)),
		"conflict" => (kit.c.danger.fg, kit.alpha(kit.c.danger.fg, 0.12)),
		"staged" => (kit.c.info.fg, kit.alpha(kit.c.info.fg, 0.12)),
		"both" => (kit.c.warning.fg, kit.alpha(kit.c.warning.fg, 0.14)),
		"unstaged" => (kit.c.warning.fg, kit.alpha(kit.c.warning.fg, 0.10)),
		_ => (kit.c.text_muted, kit.c.layer_02),
	};
	let shown = match entry.status.as_str() {
		"outside" | "unreadable" => entry.status.clone(),
		status => {
			let trimmed = status.trim();
			if trimmed.is_empty() {
				"•".to_owned()
			} else {
				trimmed.to_owned()
			}
		},
	};
	el()
		.h(20.0)
		.px(5.0)
		.radius(4.0)
		.fill(background)
		.center()
		.child(text(shown).font(BADGE).color(foreground))
}

fn file_line(s: &State, kit: &Kit, index: usize) -> El {
	let pane = &s.workspace_panel;
	let line = pane.line(index);
	let selecting = pane.comments.selecting;
	let selected = comment_row_selected(s, index);
	let mut gutter = row().w(44.0).pr(10.0).justify_end().child(
		text((index + 1).to_string())
			.font(GUTTER)
			.color(kit.c.text_faint),
	);
	if selecting {
		gutter = gutter
			.hover(kit.c.hover)
			.radius(4.0)
			.help(format!("Comment on line {}", index + 1))
			.on_press_tx(move |s: &mut State, tx| choose_row(s, index, tx));
	}
	let mut item = row()
		.w_full()
		.min_h(21.0)
		.px(8.0)
		.items_start()
		.child(gutter)
		.child(
			text(if line.is_empty() { " " } else { line })
				.font(CODE)
				.color(kit.c.text_base)
				.grow(1.0)
				.min_w(0.0)
				.wrap_anywhere()
				.selectable(true),
		);
	if selected {
		item = item.fill(kit.alpha(kit.c.text_accent, 0.12));
	}
	if selecting {
		item = item
			.hover(kit.c.hover)
			.help(format!("Comment on line {}", index + 1))
			.on_press_tx(move |s: &mut State, tx| choose_row(s, index, tx));
	}
	item
}

fn diff_line(s: &State, kit: &Kit, index: usize) -> El {
	let pane = &s.workspace_panel;
	let line = pane.line(index);
	let anchor = pane.anchor_at(index);
	let selecting = pane.comments.selecting;
	let selected = comment_row_selected(s, index);
	let (fill, ink) = if line.starts_with("+++") || line.starts_with("---") {
		(None, kit.c.text_muted)
	} else if line.starts_with("@@") {
		(None, kit.c.text_accent)
	} else if line.starts_with("diff --git")
		|| line.starts_with("index ")
		|| line.starts_with("new file mode")
		|| line.starts_with("deleted file mode")
		|| line.starts_with("similarity index")
		|| line.starts_with("rename from")
		|| line.starts_with("rename to")
	{
		(Some(kit.c.layer_01), kit.c.text_muted)
	} else if line.starts_with('+') {
		(Some(kit.alpha(kit.c.success.fg, 0.10)), kit.c.success.fg)
	} else if line.starts_with('-') {
		(Some(kit.alpha(kit.c.danger.fg, 0.10)), kit.c.danger.fg)
	} else {
		(None, kit.c.text_base)
	};
	let number = anchor
		.map(|anchor| anchor.line.to_string())
		.unwrap_or_default();
	let mut gutter = row()
		.w(40.0)
		.pr(10.0)
		.justify_end()
		.child(text(number).font(GUTTER).color(kit.c.text_faint));
	if selecting && anchor.is_some() {
		let line = anchor.map_or(0, |anchor| anchor.line);
		gutter = gutter
			.hover(kit.c.hover)
			.radius(4.0)
			.help(format!("Comment on line {line}"))
			.on_press_tx(move |s: &mut State, tx| choose_row(s, index, tx));
	}
	let mut row = row()
		.w_full()
		.min_h(21.0)
		.px(8.0)
		.items_start()
		.child(gutter)
		.child(
			text(if line.is_empty() { " " } else { line })
				.font(CODE)
				.color(ink)
				.grow(1.0)
				.min_w(0.0)
				.wrap_anywhere()
				.selectable(true),
		);
	if selected {
		row = row.fill(kit.alpha(kit.c.text_accent, 0.12));
	} else if let Some(fill) = fill {
		row = row.fill(fill);
	}
	if selecting && anchor.is_some() {
		let line = anchor.map_or(0, |anchor| anchor.line);
		row = row
			.hover(kit.c.hover)
			.help(format!("Comment on line {line}"))
			.on_press_tx(move |s: &mut State, tx| choose_row(s, index, tx));
	}
	row
}

fn error_row(kit: &Kit, pad: f32, message: &str) -> El {
	row()
		.w_full()
		.mx(pad)
		.my(6.0)
		.px(8.0)
		.py(8.0)
		.gap(8.0)
		.items_start()
		.radius(6.0)
		.fill(kit.c.layer_01)
		.border(0.5, kit.c.warning.border)
		.child(
			icon(&icons::WARNING, 16.0)
				.mt(2.0)
				.color(kit.c.warning.fg)
				.a11y_hidden(),
		)
		.child(
			col()
				.grow(1.0)
				.min_w(0.0)
				.gap(6.0)
				.child(
					text(message.to_owned())
						.font(UI)
						.color(kit.c.warning.fg)
						.w_full()
						.wrap_anywhere(),
				)
				.child(
					navigation::button(kit, "workspace-retry")
						.h(26.0)
						.self_start()
						.px(8.0)
						.label_static("Retry")
						.child(text("Retry").font(UI).color(kit.c.text_base))
						.on_press_tx(|s: &mut State, _| reload(s)),
				),
		)
}

fn empty_centered(kit: &Kit, message: &'static str, pad: f32) -> El {
	col()
		.w_full()
		.grow(1.0)
		.min_h(0.0)
		.items_center()
		.justify_center()
		.px(pad)
		.child(
			text(message)
				.font(UI)
				.color(kit.c.text_muted)
				.max_w(280.0)
				.wrap(),
		)
}

fn icon_button(
	kit: &Kit,
	key: &'static str,
	label: &'static str,
	help: impl Into<String>,
	glyph: &'static Icon,
) -> El {
	navigation::button(kit, key)
		.size(28.0, 28.0)
		.center()
		.label_static(label)
		.help(help)
		.child(icon(glyph, 16.0).color(kit.c.icon_muted).a11y_hidden())
}

fn small_icon_button(
	kit: &Kit,
	key: &'static str,
	label: &'static str,
	help: impl Into<String>,
	glyph: &'static Icon,
) -> El {
	navigation::button(kit, key)
		.size(24.0, 24.0)
		.center()
		.label_static(label)
		.help(help)
		.child(icon(glyph, 14.0).color(kit.c.icon_muted).a11y_hidden())
}

fn comment_button(kit: &Kit, active: bool) -> El {
	let help = if active {
		"Line comment in progress"
	} else {
		"Comment on a line"
	};
	let item = navigation::button(kit, COMMENT)
		.size(24.0, 24.0)
		.center()
		.label_static("Comment line")
		.help(help)
		.focus_ring(2.0, -2.0, kit.c.border_focus)
		.child(
			icon(&icons::COMMENT, 14.0)
				.color(if active {
					kit.c.text_accent
				} else {
					kit.c.icon_muted
				})
				.a11y_hidden(),
		)
		.on_press_tx(|s: &mut State, tx| start_comment(s, tx));
	if active {
		item.fill(kit.c.layer_01).current(Current::Page)
	} else {
		item
	}
}

fn comment_row_selected(s: &State, index: usize) -> bool {
	!s.workspace_panel.comments.stale && s.workspace_panel.comments.selected == Some(index)
}

fn comment_panel(s: &State, kit: &Kit, pad: f32) -> Option<El> {
	let pane = &s.workspace_panel;
	let comments = &pane.comments;
	if let Some(target) = &comments.target {
		let location = format!("{}:{}{}", target.path, target.line, target.side.qualifier());
		let excerpt = if target.excerpt.is_empty() {
			">".to_owned()
		} else {
			format!("> {}", target.excerpt)
		};
		let mut editor = col()
			.w_full()
			.px(pad)
			.py(8.0)
			.gap(6.0)
			.child(
				row()
					.w_full()
					.h(18.0)
					.gap(6.0)
					.center_y()
					.child(
						icon(&icons::COMMENT, 14.0)
							.color(kit.c.text_accent)
							.a11y_hidden(),
					)
					.child(
						text(location.clone())
							.font(UI_MED)
							.color(kit.c.text_base)
							.min_w(0.0)
							.shrink()
							.truncate()
							.help(location),
					),
			)
			.child(
				text(excerpt)
					.font(CODE)
					.color(kit.c.text_muted)
					.w_full()
					.truncate()
					.help(target.excerpt.clone()),
			)
			.child(
				auto_grow(
					text_input(&comments.note, UI.lh(18.0))
						.key(COMMENT_NOTE)
						.label_static("Comment")
						.color(kit.c.text_base)
						.placeholder("Add a note about this line…", kit.c.text_muted)
						.caret(kit.c.text_base, kit.selection())
						.w_full()
						.wrap_anywhere()
						.dir(rune::Direction::Auto)
						.dir_by_paragraph()
						.on_edit(|s: &mut State| &mut s.workspace_panel.comments.note)
						.on_input_key(|s: &mut State, event, tx| {
							if event.key == Key::Escape && event.mods == Mods::default() {
								cancel_comment(s, tx);
								return true;
							}
							if event.key == Key::Enter
								&& event.mods.ctrl
								&& !event.mods.shift
								&& !event.mods.alt
								&& !event.mods.logo
							{
								if !tx.key_repeat() {
									add_comment(s, tx);
								}
								return true;
							}
							false
						}),
					1,
					5,
				)
				.px(8.0)
				.py(5.0),
			);
		if comments.stale {
			editor = editor.child(
				text("This line changed after the note opened. Choose the line again, or cancel.")
					.font(UI)
					.color(kit.c.warning.fg)
					.w_full()
					.wrap_anywhere(),
			);
		}
		editor = editor.child(
			row()
				.w_full()
				.h(26.0)
				.gap(6.0)
				.center_y()
				.child(spacer())
				.child(
					Button::new("Cancel")
						.variant(ButtonVariant::GhostMuted)
						.help("Discard this line comment")
						.on_press_tx(|s: &mut State, tx| cancel_comment(s, tx))
						.build(kit)
						.key(COMMENT_CANCEL),
				)
				.child(
					Button::new("Add to prompt")
						.variant(ButtonVariant::Submit)
						.disabled(comments.stale)
						.help("Add this line and note to the prompt")
						.on_press_tx(|s: &mut State, tx| add_comment(s, tx))
						.build(kit)
						.key(COMMENT_ADD),
				),
		);
		return Some(
			col()
				.key("workspace-comment-editor")
				.w_full()
				.child(rule(kit))
				.child(editor),
		);
	}
	if !comments.selecting {
		return None;
	}
	let selected = comments
		.selected
		.and_then(|row| pane.anchor_at(row))
		.map(|anchor| anchor.line);
	let hint = match selected {
		Some(line) => {
			format!(
				"Line {line} selected. Use Up and Down, then Enter, or click a line number. Esc \
				 cancels."
			)
		},
		None => "Use Up and Down to choose a line, then press Enter. Click a line number, or press \
		         Esc to cancel."
			.to_owned(),
	};
	Some(
		col()
			.key("workspace-comment-hint")
			.w_full()
			.child(rule(kit))
			.child(
				row()
					.w_full()
					.px(pad)
					.py(6.0)
					.gap(8.0)
					.items_start()
					.child(
						icon(&icons::COMMENT, 14.0)
							.mt(2.0)
							.color(kit.c.text_accent)
							.a11y_hidden(),
					)
					.child(
						text(hint)
							.role("status")
							.font(UI)
							.color(kit.c.text_muted)
							.grow(1.0)
							.min_w(0.0)
							.wrap(),
					)
					.child(
						Button::new("Cancel")
							.variant(ButtonVariant::GhostMuted)
							.help("Stop commenting on a line")
							.on_press_tx(|s: &mut State, tx| cancel_comment(s, tx))
							.build(kit)
							.key(COMMENT_CANCEL),
					),
			),
	)
}

fn line_key(index: usize) -> String {
	format!("workspace-line:{index}")
}

fn start_comment(s: &mut State, tx: &mut Tx) {
	if s.workspace_panel.comments.target.is_some() {
		tx.focus_when_shown(COMMENT_NOTE, tx.by_keys());
		return;
	}
	if s.workspace_panel.comments.selecting {
		cancel_comment(s, tx);
		return;
	}
	let Some(row) = s.workspace_panel.start_comment() else {
		return;
	};
	tx.scroll_into_view(line_key(row));
	let detail = s.workspace_panel.detail_key();
	tx.focus_when_shown(detail, tx.by_keys());
}

fn choose_row(s: &mut State, row: usize, tx: &mut Tx) {
	if !s.workspace_panel.comments.selecting {
		return;
	}
	let Some(row) = s.workspace_panel.open_comment(row) else {
		return;
	};
	tx.scroll_into_view(line_key(row));
	tx.focus_when_shown(COMMENT_NOTE, tx.by_keys());
}

fn detail_keypress(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	if event.mods != Mods::default() {
		return false;
	}
	let comments = &s.workspace_panel.comments;
	if comments.target.is_some() {
		if event.key == Key::Escape {
			cancel_comment(s, tx);
			return true;
		}
		return false;
	}
	if !comments.selecting {
		return false;
	}
	match event.key {
		Key::Escape => {
			cancel_comment(s, tx);
			true
		},
		Key::Up | Key::Down => {
			let row = s.workspace_panel.move_comment(event.key == Key::Down);
			if let Some(row) = row {
				tx.scroll_into_view(line_key(row));
			}
			true
		},
		Key::Home | Key::End => {
			let row = if event.key == Key::Home {
				s.workspace_panel.anchors.first().map(|anchor| anchor.row)
			} else {
				s.workspace_panel.anchors.last().map(|anchor| anchor.row)
			};
			if let Some(row) = row {
				s.workspace_panel.comments.selected = Some(row);
				tx.scroll_into_view(line_key(row));
			}
			true
		},
		Key::Enter => {
			if let Some(row) = s.workspace_panel.comments.selected {
				choose_row(s, row, tx);
			}
			true
		},
		_ => false,
	}
}

fn cancel_comment(s: &mut State, tx: &mut Tx) {
	if !s.workspace_panel.comment_active() {
		return;
	}
	s.workspace_panel.discard_comment();
	focus_detail(s, tx);
}

fn focus_detail(s: &State, tx: &mut Tx) {
	let pane = &s.workspace_panel;
	if !pane.text.is_empty() {
		tx.focus_when_shown(pane.detail_key(), tx.by_keys());
	} else if pane.can_back() {
		tx.focus_when_shown(BACK, tx.by_keys());
	} else {
		tx.focus_when_shown("composer", tx.by_keys());
	}
}

fn add_comment(s: &mut State, tx: &mut Tx) {
	if !s.workspace_panel.target_valid() {
		if s.workspace_panel.comments.target.is_some() {
			s.workspace_panel.comments.stale = true;
		}
		return;
	}
	let Some(target) = s.workspace_panel.comments.target.clone() else {
		return;
	};
	let note = s.workspace_panel.comments.note.text.trim().to_owned();
	append_draft(&mut s.composer, &comment_block(&target, &note));
	s.workspace_panel.discard_comment();
	tx.focus_when_shown("composer", tx.by_keys());
}

/// A drafted comment keeps its location on one line and quotes the exact
/// source line beneath it, so the prompt stays readable as plain text.
fn comment_block(target: &Anchor, note: &str) -> String {
	let mut block =
		format!("[{}:{}{}]\n> {}", target.path, target.line, target.side.qualifier(), target.excerpt);
	if !note.is_empty() {
		block.push('\n');
		block.push_str(note);
	}
	block
}

/// Append without replacing the existing draft. A real selection stays put;
/// a plain caret moves after the new comment so typing continues there.
fn append_draft(composer: &mut TextEdit, block: &str) {
	let (anchor, focus) = composer.range();
	let had_selection = anchor != focus;
	let mut insertion = String::new();
	if !composer.text.is_empty() {
		if composer.text.ends_with("\n\n") {
			// Already separated.
		} else if composer.text.ends_with('\n') {
			insertion.push('\n');
		} else {
			insertion.push_str("\n\n");
		}
	}
	insertion.push_str(block);
	insertion.push('\n');
	composer.set_caret(composer.text.len());
	composer.insert(&insertion);
	if had_selection {
		composer.set_selection(anchor, focus);
	} else {
		composer.set_caret(composer.text.len());
	}
}

fn rule(kit: &Kit) -> El {
	el().w_full().h(1.0).fill(kit.c.border_muted).a11y_hidden()
}

fn entry_key(path: &str) -> String {
	format!("workspace-entry:{path}")
}

fn entry_icon(entry: &DesktopPaneEntry) -> &'static Icon {
	if entry.kind.ends_with("dir") {
		file_icons::folder(&entry.path, false)
	} else {
		file_icons::file(&entry.path)
	}
}

fn kind_label(entry: &DesktopPaneEntry) -> &'static str {
	match entry.kind.as_str() {
		"dir" | "symlink-dir" => "Folder",
		"file" | "symlink-file" => "File",
		"symlink" => "Link",
		_ => "Item",
	}
}

fn status_label(entry: &DesktopPaneEntry) -> &'static str {
	match entry.status.as_str() {
		"outside" => "Outside the active project",
		"unreadable" => "Unreadable link",
		_ => match entry.kind.as_str() {
			"untracked" => "Untracked",
			"conflict" => "Conflicted",
			"staged" => "Staged change",
			"both" => "Staged and unstaged change",
			"unstaged" => "Unstaged change",
			_ => "Changed",
		},
	}
}

fn can_open(s: &State) -> bool {
	!s.navigation.home
		&& s.navigation.overlay.is_none()
		&& s.settings.is_none()
		&& s.picker.is_none()
		&& s.dialog.is_none()
		&& !s.navigation.project_dialog_active()
		&& !s.workspace.project_path.is_empty()
}

pub(crate) fn toggle(s: &mut State, tx: &mut Tx) {
	if s.closing || s.switching {
		return;
	}
	if s.context_panel.is_open() {
		activate(s, s.workspace_panel.section, tx);
		return;
	}
	if s.workspace_panel.open {
		close(s, tx);
		return;
	}
	let section = s.workspace_panel.section;
	activate(s, section, tx);
}

fn toggle_section(s: &mut State, section: Section, tx: &mut Tx) {
	if s.closing || s.switching {
		return;
	}
	if !s.context_panel.is_open() && s.workspace_panel.open && s.workspace_panel.section == section {
		close(s, tx);
		return;
	}
	activate(s, section, tx);
}

fn activate(s: &mut State, section: Section, tx: &mut Tx) {
	if !can_open(s) {
		return;
	}
	super::browser::hide(s);
	s.context_panel.hide();
	s.side_questions.hide();
	s.find.visible = false;
	s.navigation.overlay = None;
	s.picker = None;
	{
		let pane = &mut s.workspace_panel;
		pane.open = true;
		pane.section = section;
		pane.discard_comment();
		pane.dir.clear();
		pane.file = None;
		pane.reset_entries();
		pane.clear_text();
		pane.error.clear();
		pane.loading = false;
		pane.pending = None;
	}
	request(s, section.action(), "");
	let key = s.workspace_panel.list_key();
	tx.focus_when_shown(key, tx.by_keys());
}

fn close(s: &mut State, tx: &mut Tx) {
	hide(s);
	tx.focus_when_shown("composer", tx.by_keys());
}

pub(super) fn hide(s: &mut State) {
	let pane = &mut s.workspace_panel;
	pane.discard_comment();
	pane.open = false;
	pane.loading = false;
	pane.pending = None;
	s.pane_refresh = false;
}

fn select_section(s: &mut State, section: Section, tx: &mut Tx) {
	if !s.workspace_panel.open || s.closing || s.switching {
		return;
	}
	if s.workspace_panel.section == section && s.workspace_panel.file.is_none() {
		return;
	}
	if !can_open(s) {
		return;
	}
	s.find.visible = false;
	{
		let pane = &mut s.workspace_panel;
		pane.section = section;
		pane.discard_comment();
		pane.dir.clear();
		pane.file = None;
		pane.reset_entries();
		pane.clear_text();
		pane.error.clear();
	}
	request(s, section.action(), "");
	let key = s.workspace_panel.list_key();
	tx.focus_when_shown(key, tx.by_keys());
}

fn request(s: &mut State, kind: &'static str, path: &str) {
	if s.workspace.project_path.is_empty() {
		let pane = &mut s.workspace_panel;
		pane.loading = false;
		pane.pending = None;
		pane.error = "Open a project folder to browse files.".to_owned();
		return;
	}
	let request_id = {
		let pane = &mut s.workspace_panel;
		pane.seq = pane.seq.wrapping_add(1);
		let id = format!("workspace:{kind}:{}", pane.seq);
		pane.pending = Some(id.clone());
		pane.loading = true;
		pane.error.clear();
		id
	};
	s.emit("workspace-pane", kind, vec![
		DesktopAnswer { id: "requestId".to_owned(), value: request_id },
		DesktopAnswer { id: "path".to_owned(), value: path.to_owned() },
	]);
}

fn reload(s: &mut State) {
	if !s.workspace_panel.open {
		return;
	}
	let (kind, path) = {
		let pane = &s.workspace_panel;
		if let Some(file) = pane.file.as_deref() {
			(
				if pane.section == Section::Review {
					"diff"
				} else {
					"file"
				},
				file.to_owned(),
			)
		} else if pane.section == Section::Review {
			("changes", String::new())
		} else {
			("files", pane.dir.clone())
		}
	};
	request(s, kind, &path);
}

pub(crate) fn refresh_after_turn(s: &mut State) -> bool {
	if !s.workspace_panel.open {
		return true;
	}
	if s.workspace_panel.loading {
		return false;
	}
	reload(s);
	true
}

/// Rebind to the active project after a workspace snapshot. A pane that is
/// closed stays closed; a project change either closes it or, when the
/// preference asks to keep panels open, reloads the current section at the
/// new root with every pending answer invalidated.
pub(crate) fn scope_changed(s: &mut State) {
	s.workspace_panel.discard_comment();
	let project = s.workspace.project_path.clone();
	if s.workspace_panel.project == project {
		// The window calls this on a session switch too. The project is the
		// same folder, so only the keep-open preference decides whether the
		// panel survives the switch.
		if !s.workspace.preferences.keep_panel_open {
			let was_open = s.workspace_panel.open;
			let pane = &mut s.workspace_panel;
			pane.open = false;
			pane.reset_scope();
			if was_open {
				s.pending_focus = Some("composer");
			}
		}
		return;
	}
	let section = s.workspace_panel.section;
	let was_open = s.workspace_panel.open;
	let keep = was_open && s.workspace.preferences.keep_panel_open && !project.is_empty();
	{
		let pane = &mut s.workspace_panel;
		pane.project = project;
		pane.section = section;
		pane.open = keep;
		pane.reset_scope();
	}
	if was_open && !keep {
		s.pending_focus = Some("composer");
	}
	if keep {
		request(s, section.action(), "");
	}
}

fn go_back(s: &mut State, tx: &mut Tx) {
	s.workspace_panel.discard_comment();
	let pane = &mut s.workspace_panel;
	if pane.file.take().is_some() {
		pane.clear_text();
	} else if pane.section == Section::Files && !pane.dir.is_empty() {
		let parent_length = pane.dir.rfind('/').unwrap_or(0);
		pane.dir.truncate(parent_length);
		pane.reset_entries();
		pane.clear_text();
	} else {
		return;
	}
	let key = pane.list_key();
	reload(s);
	tx.focus_when_shown(key, tx.by_keys());
}

fn activate_entry(s: &mut State, path: &str, tx: &mut Tx) {
	let Some(entry) = s
		.workspace_panel
		.entries
		.iter()
		.find(|entry| entry.path.as_str() == path)
		.cloned()
	else {
		return;
	};
	if entry.status == "outside" {
		s.workspace_panel.discard_comment();
		s.workspace_panel.error = "This link points outside the active project.".to_owned();
		s.workspace_panel.file = None;
		return;
	}
	if entry.kind.ends_with("dir") {
		{
			let pane = &mut s.workspace_panel;
			pane.discard_comment();
			pane.dir = entry.path.clone();
			pane.file = None;
			pane.reset_entries();
			pane.clear_text();
			pane.error.clear();
		}
		let dir = s.workspace_panel.dir.clone();
		request(s, "files", &dir);
		let key = s.workspace_panel.list_key();
		tx.focus_when_shown(key, tx.by_keys());
		return;
	}
	let review = s.workspace_panel.section == Section::Review;
	{
		let pane = &mut s.workspace_panel;
		pane.discard_comment();
		pane.file = Some(entry.path.clone());
		pane.clear_text();
		pane.error.clear();
	}
	request(s, if review { "diff" } else { "file" }, &entry.path);
	tx.focus_when_shown(BACK, tx.by_keys());
}

fn entry_keypress(s: &State, event: &KeyEvent, tx: &mut Tx, path: &str) -> bool {
	if event.mods != Mods::default() {
		return false;
	}
	let entries = &s.workspace_panel.entries;
	let Some(index) = entries.iter().position(|entry| entry.path.as_str() == path) else {
		return false;
	};
	let next = match event.key {
		Key::Up => index.checked_sub(1),
		Key::Down => (index + 1 < entries.len()).then_some(index + 1),
		Key::Home => Some(0),
		Key::End => entries.len().checked_sub(1),
		_ => return false,
	};
	if let Some(index) = next {
		let key = entry_key(&entries[index].path);
		tx.scroll_into_view(&key);
		tx.focus_when_shown(key, true);
	}
	true
}

fn list_keypress(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
	if event.mods != Mods::default() {
		return false;
	}
	let entries = &s.workspace_panel.entries;
	if entries.is_empty() {
		return false;
	}
	let index = match event.key {
		Key::Down | Key::Home => 0,
		Key::Up | Key::End => entries.len() - 1,
		_ => return false,
	};
	let key = entry_key(&entries[index].path);
	tx.scroll_into_view(&key);
	tx.focus_when_shown(key, true);
	true
}

#[cfg(test)]
mod tests {
	use rune_kit::Kit;

	use super::*;

	fn pane(request: &str, kind: &str) -> DesktopPane {
		DesktopPane {
			request_id: request.to_owned(),
			kind: kind.to_owned(),
			..DesktopPane::default()
		}
	}

	#[test]
	fn stale_answers_do_not_replace_newer_navigation() {
		let mut state =
			Pane { pending: Some("workspace:files:2".to_owned()), loading: true, ..Pane::default() };
		let mut old = pane("workspace:files:1", "files");
		old.entries.push(DesktopPaneEntry {
			path:   "stale".to_owned(),
			label:  "stale".to_owned(),
			kind:   "file".to_owned(),
			status: String::new(),
		});
		apply(&mut state, old);
		assert!(state.loading);
		assert!(state.entries.is_empty());

		let mut fresh = pane("workspace:files:2", "files");
		fresh.path = "src".to_owned();
		fresh.entries.push(DesktopPaneEntry {
			path:   "src/main.rs".to_owned(),
			label:  "main.rs".to_owned(),
			kind:   "file".to_owned(),
			status: String::new(),
		});
		apply(&mut state, fresh);
		assert!(!state.loading);
		assert_eq!(state.dir, "src");
		assert_eq!(state.entries.len(), 1);
	}

	#[test]
	fn lines_are_split_without_a_phantom_trailing_row() {
		let mut state = Pane::default();
		state.set_text("one\n\nthree\r\n".to_owned(), "", false);
		assert_eq!(state.line_count(), 3);
		assert_eq!(state.line(0), "one");
		assert_eq!(state.line(1), "");
		assert_eq!(state.line(2), "three");

		state.set_text("a\n".to_owned(), "", false);
		assert_eq!(state.line_count(), 1);
		assert_eq!(state.line(0), "a");
	}

	#[test]
	fn file_answers_mark_truncation_and_clear_on_navigation() {
		let mut state = Pane { pending: Some("r".to_owned()), ..Pane::default() };
		let mut answer = pane("r", "file");
		answer.path = "notes.txt".to_owned();
		answer.text = "hello".to_owned();
		answer.truncated = true;
		apply(&mut state, answer);
		assert_eq!(state.file.as_deref(), Some("notes.txt"));
		assert!(state.shows_truncated());

		state.pending = Some("s".to_owned());
		let mut listing = pane("s", "files");
		listing.path = String::new();
		listing.entries = vec![DesktopPaneEntry {
			path:   "src".to_owned(),
			label:  "src".to_owned(),
			kind:   "dir".to_owned(),
			status: String::new(),
		}];
		apply(&mut state, listing);
		assert!(state.file.is_none());
		assert!(!state.shows_truncated());
		assert_eq!(state.entries.len(), 1);
	}

	#[test]
	fn back_from_a_preview_loads_the_latest_directory_listing() {
		use rune::{Env, Runtime};

		let mut state = State::default();
		state.workspace.project_path = "/tmp/project".to_owned();
		let panel = &mut state.workspace_panel;
		panel.project = state.workspace.project_path.clone();
		panel.open = true;
		panel.dir = "src".to_owned();
		panel.file = Some("src/removed.txt".to_owned());
		panel.entries = vec![DesktopPaneEntry {
			path: "src/removed.txt".to_owned(),
			label: "removed.txt".to_owned(),
			kind: "file".to_owned(),
			..DesktopPaneEntry::default()
		}];
		panel.set_text("original".to_owned(), "", false);
		let mut rt = Runtime::new(state, super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let (x, y) = rt.find(BACK).expect("preview Back button");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		rt.update(|s, _| {
			let pane_state = &mut s.workspace_panel;
			let mut listing = pane(
				pane_state
					.pending
					.as_deref()
					.expect("Back requests a fresh list"),
				"files",
			);
			listing.path = "src".to_owned();
			listing.entries = vec![DesktopPaneEntry {
				path: "src/new.txt".to_owned(),
				label: "new.txt".to_owned(),
				kind: "file".to_owned(),
				..DesktopPaneEntry::default()
			}];
			apply(pane_state, listing);
		});
		rt.frame(0.0);
		assert!(rt.find(&entry_key("src/new.txt")).is_some());
		assert!(rt.find(&entry_key("src/removed.txt")).is_none());
	}

	#[test]
	fn a_turn_finishing_during_a_preview_read_queues_a_fresh_read() {
		use rune::{Env, Runtime};

		use super::super::{Command, apply_window_requests, view as root_view};

		let mut state = State::default();
		state.workspace.project_path = "/tmp/project".to_owned();
		state.workspace_panel.open = true;
		state.workspace_panel.file = Some("notes.txt".to_owned());
		request(&mut state, "file", "notes.txt");
		let first = state.workspace_panel.pending.clone().unwrap();
		let mut rt = Runtime::new(state, root_view, (720.0, 660.0), Env::new(true, 1.0));
		rt.poll = Some(apply_window_requests);
		rt.update(|s, _| s.apply(Command::TurnFinished(false)));
		rt.frame(0.0);
		assert_eq!(rt.state.workspace_panel.pending.as_deref(), Some(first.as_str()));
		rt.update(|s, _| {
			let mut reply = pane(&first, "file");
			reply.path = "notes.txt".to_owned();
			reply.text = "before editing".to_owned();
			s.apply(Command::Pane(Box::new(reply)));
		});
		rt.frame(0.0);
		rt.update(|s, _| {
			let request = s
				.workspace_panel
				.pending
				.as_deref()
				.expect("refresh after reading");
			let mut reply = pane(request, "file");
			reply.path = "notes.txt".to_owned();
			reply.text = "after editing".to_owned();
			s.apply(Command::Pane(Box::new(reply)));
		});
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|e| e.text.as_deref() == Some("after editing"))
		);
	}

	#[test]
	fn session_switches_keep_or_close_by_preference() {
		let mut state = State::default();
		state.workspace.project_path = "/tmp/a".to_owned();
		state.workspace_panel.project = "/tmp/a".to_owned();
		state.workspace_panel.open = true;
		state.workspace_panel.section = Section::Review;
		state.workspace.preferences.keep_panel_open = true;
		scope_changed(&mut state);
		assert!(state.workspace_panel.open, "same folder keeps its state");

		state.workspace.preferences.keep_panel_open = false;
		scope_changed(&mut state);
		assert!(!state.workspace_panel.open);
		assert!(state.workspace_panel.pending.is_none());
	}

	#[test]
	fn project_changes_close_or_rebind_an_open_pane() {
		let mut state = State::default();
		state.workspace.project_path = "/tmp/a".to_owned();
		state.workspace_panel.project = "/tmp/a".to_owned();
		state.workspace_panel.open = true;
		state.workspace.preferences.keep_panel_open = false;
		state.workspace.project_path = "/tmp/b".to_owned();
		scope_changed(&mut state);
		assert!(!state.workspace_panel.open);
		assert_eq!(state.workspace_panel.project, "/tmp/b");

		state.workspace_panel.open = true;
		state.workspace_panel.section = Section::Review;
		state.workspace.project_path = "/tmp/c".to_owned();
		state.workspace.preferences.keep_panel_open = true;
		scope_changed(&mut state);
		assert!(state.workspace_panel.open);
		assert!(state.workspace_panel.loading);
		assert!(state.workspace_panel.section == Section::Review);
		let key = state
			.workspace_panel
			.pending
			.clone()
			.expect("fresh request");
		assert!(key.starts_with("workspace:changes:"));
	}

	const RENAME_DIFF: &str = concat!(
		"diff --git a/src/old.rs b/src/new.rs\n",
		"similarity index 76%\n",
		"rename from src/old.rs\n",
		"rename to src/new.rs\n",
		"index 1234567..89abcde 100644\n",
		"--- a/src/old.rs\n",
		"+++ b/src/new.rs\n",
		"@@ -10,3 +10,3 @@ fn keep() {\n",
		" let x = 1;\n",
		"-old();\n",
		"+new();\n",
		" tail();\n",
	);

	fn detail_state(section: Section, file: &str, text: &str) -> State {
		let mut state = State::default();
		state.workspace.project_path = "/tmp/project".to_owned();
		let project = state.workspace.project_path.clone();
		let pane = &mut state.workspace_panel;
		pane.project = project;
		pane.open = true;
		pane.section = section;
		pane.file = Some(file.to_owned());
		pane.set_text(text.to_owned(), "", false);
		state
	}

	fn open_with_note(s: &mut State, row: usize, note: &str) {
		assert_eq!(s.workspace_panel.open_comment(row), Some(row));
		s.workspace_panel.comments.note.replace_text(note);
	}

	#[test]
	fn line_comments_quote_the_rename_sides_without_losing_the_prompt() {
		use rune::{Env, Runtime};

		let mut state = detail_state(Section::Review, "src/new.rs", RENAME_DIFF);
		state.composer.replace_text("Keep this prompt");
		state.composer.set_selection(5, 9);
		let mut rt = Runtime::new(state, super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.update(|s, _| open_with_note(s, 9, "Why remove it?"));
		rt.update(add_comment);
		rt.frame(0.0);
		rt.update(|s, _| open_with_note(s, 10, "Why add it?"));
		rt.update(add_comment);
		rt.frame(0.0);
		assert_eq!(
			rt.state.composer.text,
			concat!(
				"Keep this prompt\n\n",
				"[src/old.rs:11 (old)]\n",
				"> old();\n",
				"Why remove it?\n\n",
				"[src/new.rs:11 (new)]\n",
				"> new();\n",
				"Why add it?\n",
			)
		);
		assert_eq!(rt.state.composer.range(), (5, 9));
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.focused && el.key.as_deref() == Some("composer"))
		);
	}

	#[test]
	fn a_file_comment_uses_the_one_based_preview_line() {
		use rune::{Env, Runtime};

		let state = detail_state(Section::Files, "notes.txt", "alpha\nbeta\ngamma\n");
		let mut rt = Runtime::new(state, super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.update(|s, _| open_with_note(s, 1, "What is beta?"));
		rt.update(add_comment);
		rt.frame(0.0);
		assert_eq!(rt.state.composer.text, "[notes.txt:2]\n> beta\nWhat is beta?\n");
	}

	#[test]
	fn the_comment_action_selects_a_line_from_the_keyboard() {
		use rune::{Env, KeyEvent, Mods, Runtime};

		let state = detail_state(Section::Review, "src/new.rs", RENAME_DIFF);
		let mut rt = Runtime::new(state, super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.update(|_, tx| tx.focus(COMMENT, true));
		rt.frame(0.0);
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.focused && el.key.as_deref() == Some(COMMENT))
		);
		rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
		rt.frame(0.0);
		assert!(rt.state.workspace_panel.comments.selecting);
		assert_eq!(rt.state.workspace_panel.comments.selected, Some(8));
		rt.key(KeyEvent { key: Key::Down, mods: Mods::default() });
		rt.frame(0.0);
		assert_eq!(rt.state.workspace_panel.comments.selected, Some(9));
		rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
		rt.frame(0.0);
		let target = rt
			.state
			.workspace_panel
			.comments
			.target
			.as_ref()
			.expect("the selected line opens its comment editor");
		assert_eq!(target.path, "src/old.rs");
		assert_eq!(target.line, 11);
		assert!(rt.find(COMMENT_NOTE).is_some());
	}

	#[test]
	fn clicking_a_line_while_choosing_opens_its_comment() {
		use rune::{Env, Runtime};

		let state = detail_state(Section::Review, "src/new.rs", RENAME_DIFF);
		let mut rt = Runtime::new(state, super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.update(start_comment);
		rt.frame(0.0);
		let (x, y) = rt.find(&line_key(10)).expect("the added line is mounted");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		let target = rt
			.state
			.workspace_panel
			.comments
			.target
			.as_ref()
			.expect("a clicked line opens its comment editor");
		assert_eq!(target.path, "src/new.rs");
		assert_eq!(target.line, 11);
		assert_eq!(target.side, Side::Added);
	}

	#[test]
	fn escape_discards_an_unsaved_line_comment() {
		use rune::{Env, KeyEvent, Mods, Runtime};

		let mut state = detail_state(Section::Review, "src/new.rs", RENAME_DIFF);
		state.composer.replace_text("Keep this prompt");
		let mut rt = Runtime::new(state, super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.update(|s, tx| {
			s.workspace_panel.comments.selecting = true;
			s.workspace_panel.comments.selected = Some(10);
			choose_row(s, 10, tx);
			s.workspace_panel.comments.note.replace_text("Not ready");
		});
		rt.frame(0.0);
		assert!(rt.find(COMMENT_NOTE).is_some());
		assert!(rt.find(COMMENT_ADD).is_some());
		rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
		rt.frame(0.0);
		assert!(rt.state.workspace_panel.comments.target.is_none());
		assert!(rt.state.workspace_panel.comments.note.text.is_empty());
		assert_eq!(rt.state.composer.text, "Keep this prompt");
		assert!(rt.find(COMMENT_NOTE).is_none());
	}

	#[test]
	fn switching_files_invalidates_the_open_comment() {
		use rune::{Env, Runtime};

		let state = detail_state(Section::Review, "src/new.rs", RENAME_DIFF);
		let mut rt = Runtime::new(state, super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.update(|s, _| open_with_note(s, 10, "Not ready"));
		rt.update(|s, _| {
			let mut answer = pane("workspace:diff:99", "diff");
			answer.path = "src/other.rs".to_owned();
			answer.text = concat!(
				"diff --git a/src/other.rs b/src/other.rs\n",
				"--- a/src/other.rs\n",
				"+++ b/src/other.rs\n",
				"@@ -1 +1 @@\n",
				"-before\n",
				"+after\n",
			)
			.to_owned();
			s.workspace_panel.pending = Some(answer.request_id.clone());
			apply(&mut s.workspace_panel, answer);
		});
		assert!(rt.state.workspace_panel.comments.target.is_none());
		assert!(rt.state.workspace_panel.comments.note.text.is_empty());
		assert!(rt.state.workspace_panel.comments.selected.is_none());
	}

	#[test]
	fn a_session_switch_discards_the_open_comment() {
		let mut state = detail_state(Section::Review, "src/new.rs", RENAME_DIFF);
		state.workspace.preferences.keep_panel_open = true;
		open_with_note(&mut state, 10, "Not ready");
		scope_changed(&mut state);
		assert!(state.workspace_panel.open);
		assert!(state.workspace_panel.comments.target.is_none());
		assert!(state.workspace_panel.comments.note.text.is_empty());
	}

	#[test]
	fn a_refresh_that_changes_the_line_blocks_the_comment() {
		use rune::{Env, Runtime};

		let mut state = detail_state(Section::Review, "src/new.rs", RENAME_DIFF);
		state.composer.replace_text("Keep this prompt");
		let mut rt = Runtime::new(state, super::super::view, (720.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		rt.update(|s, _| open_with_note(s, 10, "Why?"));
		rt.update(|s, _| {
			let mut answer = pane("workspace:diff:7", "diff");
			answer.path = "src/new.rs".to_owned();
			answer.text = concat!(
				"diff --git a/src/old.rs b/src/new.rs\n",
				"--- a/src/old.rs\n",
				"+++ b/src/new.rs\n",
				"@@ -10,3 +10,3 @@\n",
				" let x = 1;\n",
				"-old();\n",
				"+renamed();\n",
				" tail();\n",
			)
			.to_owned();
			s.workspace_panel.pending = Some(answer.request_id.clone());
			apply(&mut s.workspace_panel, answer);
		});
		assert!(rt.state.workspace_panel.comments.stale);
		rt.update(add_comment);
		rt.frame(0.0);
		assert_eq!(rt.state.composer.text, "Keep this prompt");
		assert!(rt.state.workspace_panel.comments.target.is_some());
	}

	#[test]
	fn closed_pane_renders_nothing() {
		let state = State::default();
		let kit = Kit::neutral(true);
		assert!(view(&state, &kit, 360.0).is_none());
	}
}
