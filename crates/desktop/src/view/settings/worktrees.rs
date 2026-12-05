//! Worktrees settings: the active checkout and every worktree OMP manages,
//! with creation through the same backend `/wt` uses and a re-checked,
//! non-forced removal flow. Uncommitted work is never removed.

use rune::{El, Key, Mods, TextEdit, col, icon, row, text, text_input};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{
	super::style::{UI, UI_MED},
	Screen, State, action_button, card, note,
};

pub(super) const BRANCH_KEY: &str = "settings-worktree-branch";

/// What the page asked the host for and is still waiting on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
	Refresh,
	Create,
	Remove,
}

impl Pending {
	fn label(self) -> &'static str {
		match self {
			Self::Refresh => "Refreshing worktrees…",
			Self::Create => "Creating worktree…",
			Self::Remove => "Removing worktree…",
		}
	}
}

/// Page-local drafts and in-flight state: the branch name, which checkout
/// waits for removal confirmation, and whether an action is pending. They live
/// in the settings screen so they survive re-renders; [`apply`] releases the
/// pending state when the host publishes the result.
#[derive(Default)]
pub(super) struct Panel {
	branch:  TextEdit,
	confirm: Option<String>,
	pending: Option<Pending>,
}

/// Publish a host result, release the duplicate-action guard, and clear the
/// branch draft only when a creation succeeded so a retry starts clean.
pub(super) fn apply(s: &mut State, next: crate::DesktopWorktrees) {
	let created = next.state != "error" && next.message.starts_with("Created ");
	s.worktrees = next;
	if let Some(screen) = &mut s.settings {
		if screen.worktrees.pending.take() == Some(Pending::Create) && created {
			screen.worktrees.branch.replace_text("");
		}
	}
}

pub(super) fn page(s: &State, screen: &Screen, kit: &Kit, stack: bool) -> El {
	let worktrees = &s.worktrees;
	let count = worktrees.entries.len();
	let busy = screen.worktrees.pending;
	let loading = worktrees.state.is_empty();
	let failed = worktrees.state == "error";
	let summary = summary(s, kit, count, loading, busy);
	let mut page = col()
		.key("settings-worktrees-page")
		.w_full()
		.gap(16.0)
		.child(summary);

	if failed || !worktrees.message.is_empty() {
		let color = if failed {
			kit.c.danger.fg
		} else {
			kit.c.text_muted
		};
		page = page.child(
			text(worktrees.message.clone())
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
	} else if loading {
		page = page.child(note(kit, "Loading worktrees…").role("status").w_full());
	}

	if loading {
		return page;
	}
	if worktrees.can_create {
		page = page.child(create_form(kit, screen, stack, busy.is_some()));
	} else if worktrees.state != "error" && worktrees.message.is_empty() {
		page = page.child(note(
			kit,
			"Create worktrees from the primary checkout; this checkout is already a worktree.",
		));
	}
	page = page.child(note(
		kit,
		"Only clean Git worktrees can be removed here. ovnfs checkouts stay managed by the ovnfs \
		 CLI, which protects their commits.",
	));

	if worktrees.entries.is_empty() {
		return page.child(
			card(kit).padding(16.0).child(
				note(
					kit,
					"No checkouts listed. Open a Git project, or refresh after OMP creates a worktree.",
				)
				.role("status"),
			),
		);
	}

	let rows = worktrees.entries.iter().map(|entry| {
		let confirming = screen
			.worktrees
			.confirm
			.as_deref()
			.is_some_and(|path| path == entry.path);
		let detail = text(entry.path.clone())
			.font(UI)
			.color(kit.c.text_muted)
			.wrap_anywhere()
			.min_w(0.0);
		let mut body = col()
			.w_full()
			.min_w(0.0)
			.gap(4.0)
			.child(
				row()
					.w_full()
					.gap(8.0)
					.center_y()
					.flex_wrap()
					.child(
						text(if entry.branch.is_empty() {
							"Detached HEAD".to_owned()
						} else {
							entry.branch.clone()
						})
						.font(UI_MED)
						.color(kit.c.text_base),
					)
					.child(note(kit, &entry.detail)),
			)
			.child(detail);
		if entry.current {
			body = body.child(
				text("This session")
					.font(UI)
					.color(kit.c.success.fg)
					.role("status"),
			);
		}
		if confirming {
			body = body.child(
				text(
					"Remove this clean checkout? Its branch and commits are kept; uncommitted changes \
					 block removal.",
				)
				.font(UI.lh(20.0))
				.color(kit.c.warning.fg)
				.wrap()
				.role("status"),
			);
		}

		let confirm_key = format!("settings-worktree-remove-{}", entry.path);
		let cancel_key = format!("settings-worktree-cancel-{}", entry.path);
		let mut actions = row().gap(8.0).center_y().flex_wrap();
		if !entry.current {
			let open_path = entry.path.clone();
			let mut open = action_button(
				kit,
				format!("settings-worktree-open-{}", entry.path),
				"Open session".to_owned(),
				kit.c.text_base,
			)
			.on_press_tx(move |s: &mut State, _tx| {
				s.begin_new_session(&open_path, Some(false));
			});
			if busy.is_some() {
				open = open.disabled(true).opacity(0.55);
			}
			actions = actions.child(open);
		}
		actions = actions.child(copy_button(kit, entry.path.clone()));
		if entry.can_remove && confirming {
			let mut cancel = action_button(kit, cancel_key, "Cancel".to_owned(), kit.c.text_muted)
				.on_press_tx(move |s: &mut State, tx| {
					if let Some(screen) = &mut s.settings {
						screen.worktrees.confirm = None;
					}
					tx.focus_when_shown("settings-worktree-refresh", true);
				});
			let remove_path = entry.path.clone();
			let mut confirm = action_button(
				kit,
				format!("settings-worktree-confirm-{}", entry.path),
				"Remove now".to_owned(),
				kit.c.danger.fg,
			)
			.on_press_tx(move |s: &mut State, tx| {
				if let Some(screen) = &mut s.settings {
					screen.worktrees.confirm = None;
					screen.worktrees.pending = Some(Pending::Remove);
				}
				s.emit("worktrees-remove", remove_path.clone(), vec![crate::DesktopAnswer {
					id:    "confirm".to_owned(),
					value: "true".to_owned(),
				}]);
				tx.focus_when_shown("settings-worktree-refresh", true);
			});
			if busy.is_some() {
				cancel = cancel.disabled(true).opacity(0.55);
				confirm = confirm.disabled(true).opacity(0.55);
			}
			actions = actions.child(cancel).child(confirm);
		} else if entry.can_remove {
			let pending = entry.path.clone();
			let next_key = format!("settings-worktree-confirm-{}", entry.path);
			let mut remove = action_button(kit, confirm_key, "Remove".to_owned(), kit.c.danger.fg)
				.on_press_tx(move |s: &mut State, tx| {
					if let Some(screen) = &mut s.settings {
						screen.worktrees.confirm = Some(pending.clone());
					}
					tx.focus_when_shown(next_key.clone(), true);
				});
			if busy.is_some() {
				remove = remove.disabled(true).opacity(0.55);
			}
			actions = actions.child(remove);
		}
		let head = if stack {
			col().items_start().gap(10.0).child(body).child(actions)
		} else {
			row()
				.center_y()
				.gap(16.0)
				.child(body.grow(1.0).shrink().min_w(0.0))
				.child(actions)
		};
		card(kit).px(16.0).py(4.0).child(
			row()
				.key(format!("settings-worktree-{}", entry.path))
				.w_full()
				.center_y()
				.gap(12.0)
				.child(
					icon(&icons::BRANCH, 16.0)
						.color(if entry.current {
							kit.c.success.fg
						} else {
							kit.c.icon_muted
						})
						.a11y_hidden(),
				)
				.child(head.grow(1.0).shrink().min_w(0.0)),
		)
	});
	page.child(col().w_full().gap(8.0).children(rows))
}

fn summary(s: &State, kit: &Kit, count: usize, loading: bool, busy: Option<Pending>) -> El {
	let root = &s.worktrees.root;
	let count_label = if busy.is_some() {
		"Working…".to_owned()
	} else if loading {
		"Checking worktrees…".to_owned()
	} else if count == 1 {
		"1 checkout".to_owned()
	} else {
		format!("{count} checkouts")
	};
	let mut facts = col().w_full().gap(4.0);
	if !root.is_empty() {
		facts = facts.child(
			row()
				.w_full()
				.gap(6.0)
				.center_y()
				.child(
					text("Repository".to_owned())
						.font(UI_MED)
						.color(kit.c.text_muted),
				)
				.child(
					text(root.clone())
						.font(UI)
						.color(kit.c.text_base)
						.wrap_anywhere()
						.min_w(0.0),
				),
		);
	}
	facts = facts.child(
		text(format!(
			"{count_label}. Worktrees live under OMP's worktree directory; the repository itself is \
			 never replaced."
		))
		.font(UI.lh(20.0))
		.color(kit.c.text_muted)
		.wrap()
		.min_w(0.0),
	);
	let mut refresh = action_button(
		kit,
		"settings-worktree-refresh".to_owned(),
		"Refresh".to_owned(),
		kit.c.text_base,
	)
	.on_press(|s: &mut State| refresh(s));
	if busy.is_some() {
		refresh = refresh.disabled(true).opacity(0.55);
	}
	let actions =
		row()
			.gap(8.0)
			.center_y()
			.flex_wrap()
			.child(refresh)
			.child(copy_button_with_label(
				kit,
				"settings-worktree-copy-root".to_owned(),
				"Copy root",
				root.clone(),
			));
	card(kit)
		.key("settings-worktrees-summary")
		.padding(16.0)
		.gap(10.0)
		.child(facts)
		.child(actions)
}

fn create_form(kit: &Kit, screen: &Screen, stack: bool, busy: bool) -> El {
	let mut field = text_input(&screen.worktrees.branch, UI)
		.key(BRANCH_KEY)
		.role("textbox")
		.label_static("New worktree branch")
		.single_line()
		.spellcheck(false)
		.grow(1.0)
		.min_w(0.0)
		.h(34.0)
		.color(kit.c.text_base)
		.placeholder("Branch name (blank picks one)", kit.c.text_muted)
		.caret(kit.c.text_base, kit.selection())
		.on_edit(|s: &mut State| {
			&mut s
				.settings
				.as_mut()
				.expect("worktree form is mounted")
				.worktrees
				.branch
		})
		.on_input_key(|s: &mut State, event, _tx| {
			if event.key != Key::Enter || event.mods != Mods::default() {
				return false;
			}
			create_worktree(s);
			true
		});
	if busy {
		field = field.disabled(true).opacity(0.55);
	}
	let mut create = action_button(
		kit,
		"settings-worktree-create".to_owned(),
		"Create worktree".to_owned(),
		kit.c.text_base,
	)
	.on_press(|s: &mut State| create_worktree(s));
	if busy {
		create = create.disabled(true).opacity(0.55);
	}
	let form = if stack {
		col().w_full().gap(8.0).child(field).child(create)
	} else {
		row()
			.w_full()
			.gap(8.0)
			.center_y()
			.child(field)
			.child(create)
	};
	col()
		.key("settings-worktree-create-form")
		.w_full()
		.gap(8.0)
		.child(
			text("New worktree")
				.font(UI_MED)
				.color(kit.c.text_base)
				.role("heading"),
		)
		.child(note(
			kit,
			"Starts from the repository HEAD without carrying uncommitted changes. Leave the branch \
			 blank for a generated name.",
		))
		.child(form)
}

pub(super) fn refresh(s: &mut State) {
	if let Some(screen) = &mut s.settings {
		if screen.worktrees.pending.is_some() {
			return;
		}
		screen.worktrees.pending = Some(Pending::Refresh);
	}
	s.emit_simple("worktrees-refresh");
}

fn create_worktree(s: &mut State) {
	let Some(screen) = s.settings.as_mut() else {
		return;
	};
	if screen.worktrees.pending.is_some() {
		return;
	}
	let branch = screen.worktrees.branch.text.trim().to_owned();
	screen.worktrees.pending = Some(Pending::Create);
	s.emit("worktrees-create", branch, Vec::new());
}

fn copy_button(kit: &Kit, value: String) -> El {
	copy_button_with_label(
		kit,
		format!("settings-worktree-copy-{value}"),
		"Copy checkout path",
		value,
	)
}

fn copy_button_with_label(kit: &Kit, key: String, label: &str, value: String) -> El {
	let label = label.to_owned();
	super::super::navigation::button(kit, key)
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
