//! Providers settings: configured accounts, the full provider catalog, and
//! the active vendor sign-in flow published by the worker.

use std::collections::HashSet;

use rune::{El, Key, Mods, TextEdit, Tx, col, icon, row, text, text_input};
use rune_kit::{Kit, Switch};
use rune_theme_opencode::icons;

use super::{
	super::{
		navigation,
		style::{UI, UI_MED},
	},
	Page, Screen, State, action_button, card, note, search_box, search_field, setting_list,
	status_tag,
};
use crate::{
	DesktopAnswer, DesktopChoice, DesktopProvider, DesktopProviderAccount, DesktopProviderLogin,
};

pub(super) const SEARCH_KEY: &str = "settings-provider-search";
const LOGIN_INPUT: &str = "provider-login-input";
const LOGIN_PANEL: &str = "provider-login-panel";

#[derive(Default)]
pub(super) struct Panel {
	query:            TextEdit,
	expanded:         HashSet<String>,
	key:              TextEdit,
	editing:          Option<String>,
	removing:         Option<String>,
	account_removing: Option<AccountRemove>,
	login_draft:      Option<LoginDraft>,
	login_error:      String,
}

struct LoginDraft {
	login_id:  String,
	prompt_id: String,
	value:     TextEdit,
	revealed:  bool,
}

#[derive(Clone, PartialEq, Eq)]
struct AccountRemove {
	provider: String,
	account:  String,
}

impl Panel {
	/// Drop edits and in-progress confirmations when the page changes. The
	/// login draft follows `State.provider_login`, so it is cleared with it.
	pub(super) fn reset_flows(&mut self) {
		self.key.replace_text("");
		self.editing = None;
		self.removing = None;
		self.account_removing = None;
		self.login_draft = None;
		self.login_error.clear();
	}
}

pub(super) fn page(s: &State, screen: &Screen, kit: &Kit, stack: bool) -> El {
	let query = screen.providers.query.text.trim().to_lowercase();
	let (connected, available): (Vec<_>, Vec<_>) = s
		.workspace
		.providers
		.iter()
		.filter(|provider| matches(provider, &query))
		.partition(|provider| configured(provider));
	let searching = !query.is_empty();

	let mut page = col()
		.key("settings-providers-page")
		.w_full()
		.gap(16.0)
		.child(note(
			kit,
			"Browse provider IDs, sign-in methods, and saved accounts. Saved keys are never shown.",
		));
	let field = search_field(
		kit,
		SEARCH_KEY,
		"Search providers",
		&screen.providers.query,
		|s| {
			&mut s
				.settings
				.as_mut()
				.expect("provider search is mounted")
				.providers
				.query
		},
		stack,
	);
	page = page.child(search_box(kit, field, stack));
	if let Some(login) = login_panel(s, screen, kit, stack) {
		page = page.child(login);
	}
	if s.workspace.providers.is_empty() {
		return if screen.providers_status.is_empty() {
			page.child(note(kit, "Loading provider catalog…").role("status"))
		} else {
			page
		};
	}

	if searching && connected.is_empty() && available.is_empty() {
		return page.child(note(kit, "No matching providers.").role("status"));
	}

	if !connected.is_empty() || !searching {
		page = page.child(section(kit, "Connected providers", connected.len(), searching));
		if connected.is_empty() {
			page = page.child(
				card(kit)
					.padding(16.0)
					.child(note(kit, "No provider is connected yet.").role("status")),
			);
		} else {
			page = page.child(setting_list(
				kit,
				connected
					.into_iter()
					.map(|provider| provider_row(screen, kit, stack, provider)),
			));
		}
	}

	if available.is_empty() {
		if !searching {
			page = page.child(note(kit, "Every available provider is already set up."));
		}
		return page;
	}
	if !searching {
		page = page.child(note(
			kit,
			"Search matches a provider’s name, exact ID, sign-in methods, and saved accounts.",
		));
	}
	page = page
		.child(section(kit, "Available providers", available.len(), searching))
		.child(setting_list(
			kit,
			available
				.into_iter()
				.map(|provider| provider_row(screen, kit, stack, provider)),
		));
	page
}

fn section(kit: &Kit, label: &str, count: usize, searching: bool) -> El {
	row()
		.w_full()
		.center_y()
		.gap(8.0)
		.child(super::section_heading(kit, label))
		.child(
			text(if searching {
				format!("{count} matching")
			} else {
				count.to_string()
			})
			.font(UI)
			.color(kit.c.text_muted),
		)
}

fn configured(provider: &DesktopProvider) -> bool {
	provider.connected || provider.has_stored_key || !provider.accounts.is_empty()
}

/// Every searchable fact the window can see: labels, exact IDs, sign-in
/// method names, and account descriptions.
fn matches(provider: &DesktopProvider, query: &str) -> bool {
	if query.is_empty() {
		return true;
	}
	let mut haystack = String::new();
	haystack.push_str(&provider.id);
	haystack.push(' ');
	haystack.push_str(&provider.label);
	haystack.push(' ');
	haystack.push_str(&provider.source);
	haystack.push(' ');
	haystack.push_str(&provider.notice);
	for method in &provider.login_methods {
		haystack.push(' ');
		haystack.push_str(&method.id);
		haystack.push(' ');
		haystack.push_str(&method.label);
	}
	for account in &provider.accounts {
		haystack.push(' ');
		haystack.push_str(&account.label);
		haystack.push(' ');
		haystack.push_str(&account.detail);
	}
	if provider.can_set_key {
		haystack.push_str(" api key");
	}
	if haystack.is_ascii() {
		haystack.make_ascii_lowercase();
	} else {
		haystack = haystack.to_lowercase();
	}
	query.split_whitespace().all(|word| haystack.contains(word))
}

fn provider_row(screen: &Screen, kit: &Kit, stack: bool, provider: &DesktopProvider) -> El {
	let flows = &screen.providers;
	let expanded = flows.expanded.contains(&provider.id);
	let is_configured = configured(provider);
	let title = if provider.label.trim().is_empty() {
		provider.id.clone()
	} else {
		provider.label.clone()
	};

	let mut tags = row().gap(8.0).center_y().flex_wrap();
	tags = tags.child(if provider.connected {
		status_tag("Connected", kit.c.success.fg)
	} else if provider.has_stored_key || !provider.accounts.is_empty() {
		status_tag("Signed in", kit.c.success.fg)
	} else {
		status_tag("Not connected", kit.c.text_muted)
	});
	if !provider.enabled {
		tags = tags.child(status_tag("Disabled", kit.c.warning.icon));
	}
	if provider.has_stored_key {
		tags = tags.child(status_tag("API key saved", kit.c.text_muted));
	}
	if !provider.accounts.is_empty() {
		let account_status =
			if let Some(account) = provider.accounts.iter().find(|account| account.active) {
				format!("Using {}", account.label)
			} else if provider.accounts.len() == 1 {
				"1 account".to_owned()
			} else {
				format!("{} accounts", provider.accounts.len())
			};
		tags = tags.child(status_tag(&account_status, kit.c.text_muted));
	}

	let title_row = row()
		.w_full()
		.gap(10.0)
		.center_y()
		.flex_wrap()
		.child(text(title.clone()).font(UI_MED).color(kit.c.text_base))
		.child(tags);
	let mut meta = row().w_full().center_y().gap(6.0).flex_wrap().min_w(0.0);
	if !provider.id.is_empty() {
		meta = meta
			.child(
				text(provider.id.clone())
					.font(UI)
					.color(kit.c.text_muted)
					.shrink()
					.min_w(0.0)
					.wrap_anywhere(),
			)
			.child(copy_button(
				kit,
				format!("settings-provider-copy-{}", provider.id),
				format!("Copy provider ID {}", provider.id),
				provider.id.clone(),
			));
	}
	if !provider.source.is_empty() {
		meta = meta.child(
			text(format!("Sign-in: {}", provider.source))
				.font(UI)
				.color(kit.c.text_muted)
				.shrink()
				.min_w(0.0)
				.wrap_anywhere(),
		);
	}
	let info = col()
		.grow(1.0)
		.shrink()
		.min_w(0.0)
		.gap(4.0)
		.child(title_row)
		.child(meta);

	let action = if is_configured {
		"Manage"
	} else if provider.can_set_key || !provider.login_methods.is_empty() {
		"Set up"
	} else {
		"Details"
	};
	let toggle_id = provider.id.clone();
	let toggle = action_button(
		kit,
		format!("settings-provider-expand-{}", provider.id),
		action.to_owned(),
		kit.c.text_muted,
	)
	.role("button")
	.label(format!("{action} {title}"))
	.expanded(expanded)
	.child(
		icon(
			if expanded {
				&icons::CHEVRON_DOWN
			} else {
				&icons::CHEVRON_RIGHT
			},
			14.0,
		)
		.color(kit.c.icon_muted)
		.a11y_hidden(),
	)
	.on_press(move |s| toggle_provider(s, &toggle_id));

	let head = if stack {
		col().items_start().gap(10.0).child(info).child(toggle)
	} else {
		row().center_y().gap(16.0).child(info).child(toggle)
	};
	let mut item = col()
		.key(format!("provider-{}", provider.id))
		.w_full()
		.gap(8.0)
		.py(14.0)
		.child(head.w_full());
	if !provider.notice.is_empty() {
		// A normal "needs a key" hint stays muted; amber is reserved for a
		// provider the user paused or one whose saved state needs attention.
		let warning = !provider.enabled;
		let (glyph, ink) = if warning {
			(&icons::WARNING, kit.c.warning.fg)
		} else {
			(&icons::INFO, kit.c.text_muted)
		};
		item = item.child(
			row()
				.w_full()
				.gap(8.0)
				.items_start()
				.child(icon(glyph, 14.0).color(ink).a11y_hidden())
				.child(
					text(provider.notice.clone())
						.font(UI.lh(20.0))
						.color(ink)
						.wrap()
						.min_w(0.0)
						.role("status"),
				),
		);
	}
	if expanded {
		item = item.child(details(screen, kit, stack, provider));
	}
	item
}

fn details(screen: &Screen, kit: &Kit, stack: bool, provider: &DesktopProvider) -> El {
	let flows = &screen.providers;
	let mut details = col().w_full().gap(12.0).pt(4.0);
	if !provider.accounts.is_empty() {
		details = details.child(accounts(screen, kit, stack, provider));
	}
	if !provider.login_methods.is_empty() {
		details = details.child(login_methods(kit, stack, provider));
	}
	if provider.can_set_key || provider.has_stored_key {
		details = details.child(key_actions(kit, provider));
	}
	if flows.editing.as_deref() == Some(provider.id.as_str()) {
		details = details.child(key_form(kit, screen, provider));
	}
	if flows.removing.as_deref() == Some(provider.id.as_str()) {
		details = details.child(remove_key_confirm(kit, provider));
	}
	if provider.connected
		|| provider.has_stored_key
		|| !provider.accounts.is_empty()
		|| !provider.enabled
	{
		details = details.child(enabled_control(kit, stack, provider));
	}
	if !provider.can_set_key
		&& !provider.has_stored_key
		&& provider.login_methods.is_empty()
		&& provider.accounts.is_empty()
	{
		let message = if provider.source.is_empty() {
			"No sign-in or key action is available for this provider in Settings.".to_owned()
		} else {
			format!(
				"This provider uses credentials from {}. Manage them in OMP’s configuration.",
				provider.source
			)
		};
		details = details.child(note(kit, &message));
	}
	details
}

fn detail_heading(kit: &Kit, label: &str) -> El {
	text(label.to_owned()).font(UI).color(kit.c.text_faint)
}

fn accounts(screen: &Screen, kit: &Kit, stack: bool, provider: &DesktopProvider) -> El {
	let mut section = col()
		.w_full()
		.gap(6.0)
		.child(detail_heading(kit, "Accounts"));
	for account in &provider.accounts {
		section = section.child(account_row(screen, kit, stack, provider, account));
	}
	section
}

fn account_row(
	screen: &Screen,
	kit: &Kit,
	stack: bool,
	provider: &DesktopProvider,
	account: &DesktopProviderAccount,
) -> El {
	let title = if account.label.trim().is_empty() {
		account.id.as_str()
	} else {
		account.label.as_str()
	};
	let removing = screen
		.providers
		.account_removing
		.as_ref()
		.is_some_and(|removal| removal.provider == provider.id && removal.account == account.id);
	let mut tags = row().gap(8.0).center_y().flex_wrap();
	if account.active {
		tags = tags.child(status_tag("Active", kit.c.success.fg));
	}
	let mut info = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(
		row()
			.gap(8.0)
			.center_y()
			.flex_wrap()
			.child(text(title).font(UI_MED).color(kit.c.text_base))
			.child(tags),
	);
	if !account.detail.is_empty() {
		info = info.child(
			text(account.detail.clone())
				.font(UI)
				.color(kit.c.text_muted)
				.wrap_anywhere(),
		);
	}
	let mut actions = row().gap(8.0).center_y().flex_wrap();
	if account.can_use && !account.active {
		let provider_id = provider.id.clone();
		let account_id = account.id.clone();
		actions = actions.child(
			action_button(
				kit,
				format!("settings-provider-account-use-{}-{}", provider.id, account.id),
				"Use for this chat".to_owned(),
				kit.c.text_base,
			)
			.on_press(move |s: &mut State| {
				s.emit("provider-use-account", provider_id.clone(), vec![DesktopAnswer {
					id:    "accountId".to_owned(),
					value: account_id.clone(),
				}]);
			}),
		);
	}
	if !removing {
		let target = AccountRemove { provider: provider.id.clone(), account: account.id.clone() };
		actions = actions.child(
			action_button(
				kit,
				format!("settings-provider-account-remove-{}-{}", provider.id, account.id),
				"Remove".to_owned(),
				kit.c.danger.fg,
			)
			.on_press_tx(move |s, tx| begin_account_remove(s, target.clone(), tx)),
		);
	}
	let head = if stack {
		col().items_start().gap(8.0).child(info).child(actions)
	} else {
		row().center_y().gap(12.0).child(info).child(actions)
	};
	let mut item = col()
		.key(format!("settings-provider-account-{}-{}", provider.id, account.id))
		.w_full()
		.gap(6.0)
		.py(6.0)
		.child(head.w_full());
	if removing {
		item = item.child(
			col()
				.key(format!("settings-provider-account-confirm-{}-{}", provider.id, account.id))
				.w_full()
				.gap(6.0)
				.child(
					note(
						kit,
						&format!("Remove {} from {}? This cannot be undone.", title, provider.label),
					)
					.role("status"),
				)
				.child(
					row()
						.gap(8.0)
						.center_y()
						.child(
							action_button(
								kit,
								format!(
									"settings-provider-account-remove-confirm-{}-{}",
									provider.id, account.id
								),
								"Remove account".to_owned(),
								kit.c.danger.fg,
							)
							.on_press_tx(confirm_account_remove),
						)
						.child(
							action_button(
								kit,
								format!(
									"settings-provider-account-remove-cancel-{}-{}",
									provider.id, account.id
								),
								"Cancel".to_owned(),
								kit.c.text_muted,
							)
							.on_press_tx(cancel_account_remove),
						),
				),
		);
	}
	item
}

fn login_methods(kit: &Kit, stack: bool, provider: &DesktopProvider) -> El {
	let mut choices = row().gap(8.0).center_y().flex_wrap();
	for method in &provider.login_methods {
		let id = method.id.clone();
		let label = method_label(method);
		choices = choices.child(
			action_button(
				kit,
				format!("settings-provider-login-{}-{}", provider.id, method.id),
				label.clone(),
				kit.c.text_base,
			)
			.label(format!("{label} to {}", provider.label))
			.on_press(move |s: &mut State| s.emit("provider-login", id.clone(), Vec::new())),
		);
	}
	col()
		.w_full()
		.gap(6.0)
		.child(detail_heading(kit, "Sign in"))
		.child(if stack { choices } else { choices.w_full() })
}

fn method_label(method: &DesktopChoice) -> String {
	if method.label.trim().is_empty() {
		method.id.clone()
	} else {
		method.label.clone()
	}
}

fn key_actions(kit: &Kit, provider: &DesktopProvider) -> El {
	let mut actions = row().gap(8.0).center_y().flex_wrap();
	if provider.can_set_key {
		let id = provider.id.clone();
		let label = if provider.has_stored_key {
			"Replace API key"
		} else {
			"Set API key"
		};
		actions = actions.child(
			action_button(
				kit,
				format!("settings-provider-edit-{}", provider.id),
				label.to_owned(),
				kit.c.text_base,
			)
			.on_press_tx(move |s, tx| begin_provider_key(s, &id, tx)),
		);
	}
	if provider.has_stored_key {
		let id = provider.id.clone();
		actions = actions.child(
			action_button(
				kit,
				format!("settings-provider-remove-{}", provider.id),
				"Remove API key".to_owned(),
				kit.c.danger.fg,
			)
			.on_press_tx(move |s, tx| begin_provider_remove(s, &id, tx)),
		);
	}
	col()
		.w_full()
		.gap(6.0)
		.child(detail_heading(kit, "API key"))
		.child(actions)
}

fn key_form(kit: &Kit, screen: &Screen, provider: &DesktopProvider) -> El {
	let input_key = format!("settings-provider-key-{}", provider.id);
	let label = format!("API key for {}", provider.label);
	let empty = screen.providers.key.text.trim().is_empty();
	let input = text_input(&screen.providers.key, UI)
		.key(input_key)
		.role("textbox")
		.label(label.clone())
		.single_line()
		.spellcheck(false)
		.secure()
		.grow(1.0)
		.min_w(0.0)
		.h(34.0)
		.color(kit.c.text_base)
		.placeholder("Paste API key", kit.c.text_muted)
		.caret(kit.c.text_base, kit.selection())
		.on_edit(|s: &mut State| {
			&mut s
				.settings
				.as_mut()
				.expect("provider key form is mounted")
				.providers
				.key
		})
		.on_input_key(|s: &mut State, event, tx| {
			if event.key != Key::Enter || event.mods != Mods::default() {
				return false;
			}
			submit_provider_key(s, tx);
			true
		});
	let cancel = action_button(
		kit,
		format!("settings-provider-cancel-{}", provider.id),
		"Cancel".to_owned(),
		kit.c.text_muted,
	)
	.on_press_tx(cancel_provider_flow);
	let mut save = action_button(
		kit,
		format!("settings-provider-save-{}", provider.id),
		"Save key".to_owned(),
		kit.c.text_base,
	)
	.on_press_tx(submit_provider_key);
	if empty {
		save = save.disabled(true).opacity(0.55);
	}
	col()
		.key(format!("provider-key-form-{}", provider.id))
		.w_full()
		.gap(8.0)
		.pt(4.0)
		.child(text(label).font(UI_MED).color(kit.c.text_base))
		.child(
			row()
				.w_full()
				.h(36.0)
				.px(9.0)
				.center_y()
				.radius(kit.radius.md)
				.fill(kit.c.bg_base)
				.border(1.0, kit.c.border_base)
				.focus_within_ring(1.0, -1.0, kit.c.border_focus)
				.child(input),
		)
		.child(note(
			kit,
			"Stored in OMP's local credential store. The window never receives the key back.",
		))
		.child(row().gap(8.0).center_y().child(save).child(cancel))
}

fn remove_key_confirm(kit: &Kit, provider: &DesktopProvider) -> El {
	let confirm = action_button(
		kit,
		format!("settings-provider-remove-confirm-{}", provider.id),
		"Remove key".to_owned(),
		kit.c.danger.fg,
	)
	.on_press_tx(confirm_provider_remove);
	let cancel = action_button(
		kit,
		format!("settings-provider-remove-cancel-{}", provider.id),
		"Cancel".to_owned(),
		kit.c.text_muted,
	)
	.on_press_tx(cancel_provider_flow);
	col()
		.key(format!("provider-remove-{}", provider.id))
		.w_full()
		.gap(8.0)
		.pt(4.0)
		.child(note(
			kit,
			&format!(
				"Remove the stored API key for {}? Other sign-ins for this provider are kept.",
				provider.label
			),
		))
		.child(row().gap(8.0).center_y().child(confirm).child(cancel))
}

fn enabled_control(kit: &Kit, stack: bool, provider: &DesktopProvider) -> El {
	let enabled = provider.enabled;
	let id = provider.id.clone();
	let label = if enabled {
		format!("Disable {}", provider.label)
	} else {
		format!("Enable {}", provider.label)
	};
	let control = Switch::new(enabled)
		.label(label.clone())
		.hide_label()
		.on_toggle(move |s: &mut State| {
			s.emit("provider-enabled", id.clone(), vec![DesktopAnswer {
				id:    "value".to_owned(),
				value: if enabled { "false" } else { "true" }.to_owned(),
			}]);
		})
		.build(kit)
		.key(format!("settings-provider-enabled-{}", provider.id))
		.help(label);
	let status = text(if enabled { "On" } else { "Off" })
		.font(UI)
		.color(kit.c.text_muted)
		.a11y_hidden();
	let switch = row().gap(8.0).center_y().child(control).child(status);
	let description = col()
		.grow(1.0)
		.shrink()
		.min_w(0.0)
		.gap(2.0)
		.child(
			text("Enabled for models")
				.font(UI_MED)
				.color(kit.c.text_base),
		)
		.child(note(kit, "Disabled providers stay signed in but are left out of new model choices."));
	if stack {
		col().w_full().gap(8.0).child(description).child(switch)
	} else {
		row()
			.w_full()
			.center_y()
			.gap(16.0)
			.child(description)
			.child(switch)
	}
}

fn copy_button(kit: &Kit, key: String, label: String, value: String) -> El {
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

// Sign-in flow ------------------------------------------------------------

pub(super) fn apply_login(s: &mut State, next: Option<DesktopProviderLogin>) {
	let Some(login) = next else {
		if let Some(screen) = &mut s.settings {
			if s.provider_login.is_some() && screen.page == Page::Providers {
				s.pending_focus = Some(SEARCH_KEY);
			}
			screen.providers.login_draft = None;
			screen.providers.login_error.clear();
		}
		s.provider_login = None;
		return;
	};
	let visible = s
		.settings
		.as_ref()
		.is_some_and(|screen| screen.page == Page::Providers);
	if !visible {
		// A hidden Settings surface (the chat window, or a second window on
		// another page) must not cancel a sign-in the visible Settings window
		// owns; only clear a flow this window actually started.
		let owns = s.provider_login.is_some()
			|| s
				.settings
				.as_ref()
				.is_some_and(|screen| screen.providers.login_draft.is_some());
		if let Some(screen) = &mut s.settings {
			screen.providers.login_draft = None;
			screen.providers.login_error.clear();
		}
		if !owns {
			return;
		}
		if !login.id.is_empty() {
			s.emit("provider-login-cancel", login.id, Vec::new());
		}
		s.provider_login = None;
		return;
	}
	let prompt_id = login
		.prompt
		.as_ref()
		.map_or_else(String::new, |prompt| prompt.id.clone());
	let mut reset = false;
	if let Some(screen) = &mut s.settings {
		let reuse = screen
			.providers
			.login_draft
			.as_ref()
			.is_some_and(|draft| draft.login_id == login.id && draft.prompt_id == prompt_id);
		if !reuse {
			reset = true;
			screen.providers.login_draft = if prompt_id.is_empty() {
				None
			} else {
				Some(LoginDraft {
					login_id:  login.id.clone(),
					prompt_id: prompt_id.clone(),
					value:     TextEdit::new(""),
					revealed:  false,
				})
			};
			screen.providers.login_error.clear();
		}
	}
	s.provider_login = Some(login);
	if reset && !prompt_id.is_empty() {
		s.pending_focus = Some(LOGIN_INPUT);
	}
}

pub(super) fn cancel_login(s: &mut State) {
	if let Some(screen) = &mut s.settings {
		screen.providers.login_draft = None;
		screen.providers.login_error.clear();
	}
	if let Some(login) = s.provider_login.take()
		&& !login.id.is_empty()
	{
		s.emit("provider-login-cancel", login.id, Vec::new());
	}
}

fn login_panel(s: &State, screen: &Screen, kit: &Kit, stack: bool) -> Option<El> {
	let login = s.provider_login.as_ref()?;
	let provider = s
		.workspace
		.providers
		.iter()
		.find(|provider| provider.id == login.provider_id);
	let provider_label =
		provider.map_or(login.provider_id.as_str(), |provider| provider.label.as_str());
	let title = if login.title.trim().is_empty() {
		format!("Sign in to {provider_label}")
	} else {
		login.title.clone()
	};
	let mut panel = col()
		.key(LOGIN_PANEL)
		.w_full()
		.gap(12.0)
		.padding(16.0)
		.radius(kit.radius.lg)
		.fill(kit.c.layer_01)
		.border(1.0, kit.c.border_focus)
		.role("region")
		.label(format!("Sign in: {title}"))
		.child(
			row()
				.w_full()
				.gap(10.0)
				.center_y()
				.flex_wrap()
				.child(
					icon(&icons::PROVIDERS, 16.0)
						.color(kit.c.icon_muted)
						.a11y_hidden(),
				)
				.child(
					text(title.clone())
						.key(format!("provider-login-title-{}", login.id))
						.font(UI_MED)
						.color(kit.c.text_base)
						.grow(1.0)
						.shrink()
						.min_w(0.0)
						.wrap()
						.on_mount(|_s: &mut State, tx: &mut Tx| tx.scroll_into_view(LOGIN_PANEL)),
				)
				.child(
					action_button(
						kit,
						"provider-login-cancel".to_owned(),
						"Cancel".to_owned(),
						kit.c.text_muted,
					)
					.on_press(cancel_login),
				),
		);
	if !login.message.is_empty() {
		panel = panel.child(note(kit, &login.message));
	}
	if !login.url.is_empty() {
		let url = login.url.clone();
		let open_id = login.id.clone();
		panel = panel.child(
			col()
				.w_full()
				.gap(6.0)
				.child(
					text("Open this page to finish signing in")
						.font(UI)
						.color(kit.c.text_muted),
				)
				.child(
					row()
						.w_full()
						.px(10.0)
						.py(8.0)
						.radius(kit.radius.md)
						.fill(kit.c.bg_base)
						.border(1.0, kit.c.border_muted)
						.child(
							text(login.url.clone())
								.font(UI)
								.color(kit.c.text_base)
								.grow(1.0)
								.shrink()
								.wrap_anywhere()
								.min_w(0.0),
						),
				)
				.child(
					row()
						.gap(8.0)
						.center_y()
						.flex_wrap()
						.child(
							action_button(
								kit,
								"provider-login-copy-url".to_owned(),
								"Copy URL".to_owned(),
								kit.c.text_base,
							)
							.on_press_tx(move |_s: &mut State, tx| tx.copy(url.as_str())),
						)
						.child(
							action_button(
								kit,
								"provider-login-open-url".to_owned(),
								"Open browser".to_owned(),
								kit.c.text_base,
							)
							.on_press(move |s: &mut State| {
								s.emit("provider-login-open", open_id.clone(), Vec::new());
							}),
						),
				),
		);
	}
	if !login.instructions.is_empty() {
		let instructions = login.instructions.clone();
		panel = panel.child(
			col()
				.w_full()
				.gap(6.0)
				.child(text("Instructions").font(UI).color(kit.c.text_muted))
				.child(note(kit, &login.instructions))
				.child(
					action_button(
						kit,
						"provider-login-copy-instructions".to_owned(),
						"Copy instructions".to_owned(),
						kit.c.text_muted,
					)
					.on_press_tx(move |_s: &mut State, tx| tx.copy(instructions.as_str())),
				),
		);
	}
	if let Some(prompt) = &login.prompt {
		panel = panel.child(prompt_form(screen, kit, stack, login, prompt));
	}
	if !screen.providers.login_error.is_empty() {
		panel = panel.child(
			text(screen.providers.login_error.clone())
				.font(UI)
				.color(kit.c.warning.fg)
				.wrap()
				.role("status"),
		);
	}
	Some(panel)
}

fn prompt_form(
	screen: &Screen,
	kit: &Kit,
	stack: bool,
	login: &DesktopProviderLogin,
	prompt: &crate::DesktopProviderPrompt,
) -> El {
	let Some(draft) = screen
		.providers
		.login_draft
		.as_ref()
		.filter(|draft| draft.login_id == login.id && draft.prompt_id == prompt.id)
	else {
		return col();
	};
	let label = if prompt.label.trim().is_empty() {
		"Sign-in response".to_owned()
	} else {
		prompt.label.clone()
	};
	let mut input = text_input(&draft.value, UI)
		.key(LOGIN_INPUT)
		.role("textbox")
		.label(label.clone())
		.single_line()
		.spellcheck(false)
		.grow(1.0)
		.min_w(0.0)
		.h(36.0)
		.color(kit.c.text_base)
		.placeholder(
			if prompt.placeholder.is_empty() {
				label.clone()
			} else {
				prompt.placeholder.clone()
			},
			kit.c.text_muted,
		)
		.caret(kit.c.text_base, kit.selection())
		.on_edit(|s: &mut State| {
			&mut s
				.settings
				.as_mut()
				.expect("sign-in prompt is mounted")
				.providers
				.login_draft
				.as_mut()
				.expect("sign-in prompt draft exists")
				.value
		})
		.on_input_key(|s: &mut State, event, _tx| {
			if event.key != Key::Enter || event.mods != Mods::default() {
				return false;
			}
			submit_login(s);
			true
		});
	if prompt.secret && !draft.revealed {
		input = input.secure();
	}
	let empty = draft.value.text.trim().is_empty();
	let mut actions = row().gap(8.0).center_y().flex_wrap();
	if prompt.secret {
		let revealed = draft.revealed;
		actions = actions.child(
			action_button(
				kit,
				"provider-login-reveal".to_owned(),
				if revealed {
					"Hide response"
				} else {
					"Show response"
				}
				.to_owned(),
				kit.c.text_muted,
			)
			.on_press(move |s| toggle_reveal(s, !revealed)),
		);
	}
	let mut submit = action_button(
		kit,
		"provider-login-submit".to_owned(),
		"Continue".to_owned(),
		kit.c.text_base,
	);
	if empty && !prompt.allow_empty {
		submit = submit.disabled(true).opacity(0.55);
	}
	actions = actions.child(submit.on_press(submit_login));
	let mut form = col()
		.w_full()
		.gap(8.0)
		.child(text(label.clone()).font(UI_MED).color(kit.c.text_base));
	if stack {
		form = form.child(
			col()
				.w_full()
				.gap(8.0)
				.child(
					row()
						.w_full()
						.h(38.0)
						.px(9.0)
						.center_y()
						.radius(kit.radius.md)
						.fill(kit.c.bg_base)
						.border(1.0, kit.c.border_base)
						.focus_within_ring(1.0, -1.0, kit.c.border_focus)
						.child(input),
				)
				.child(actions),
		);
	} else {
		form = form.child(
			row()
				.w_full()
				.h(38.0)
				.px(9.0)
				.center_y()
				.gap(8.0)
				.radius(kit.radius.md)
				.fill(kit.c.bg_base)
				.border(1.0, kit.c.border_base)
				.focus_within_ring(1.0, -1.0, kit.c.border_focus)
				.child(input)
				.child(actions),
		);
	}
	if prompt.allow_empty {
		form = form.child(note(kit, "You can continue without entering a value."));
	}
	form
}

fn toggle_reveal(s: &mut State, next: bool) {
	if let Some(draft) = s
		.settings
		.as_mut()
		.and_then(|screen| screen.providers.login_draft.as_mut())
	{
		draft.revealed = next;
	}
}

fn submit_login(s: &mut State) {
	let Some(login) = s.provider_login.as_ref() else {
		return;
	};
	let Some(prompt) = login.prompt.as_ref() else {
		return;
	};
	let Some(draft) = s
		.settings
		.as_ref()
		.and_then(|screen| screen.providers.login_draft.as_ref())
		.filter(|draft| draft.login_id == login.id && draft.prompt_id == prompt.id)
	else {
		return;
	};
	let value = draft.value.text.trim();
	if value.is_empty() && !prompt.allow_empty {
		return;
	}
	if value.encode_utf16().count() > 16_384 {
		if let Some(screen) = &mut s.settings {
			screen.providers.login_error = "The authorization response is too long.".to_owned();
		}
		return;
	}
	s.emit("provider-login-input", login.id.clone(), vec![DesktopAnswer {
		id:    prompt.id.clone(),
		value: value.to_owned(),
	}]);
}

// Provider actions --------------------------------------------------------

fn toggle_provider(s: &mut State, id: &str) {
	let Some(screen) = &mut s.settings else {
		return;
	};
	let panel = &mut screen.providers;
	if !panel.expanded.remove(id) {
		panel.expanded.insert(id.to_owned());
	}
	if panel.editing.as_deref() == Some(id) {
		panel.key.replace_text("");
		panel.editing = None;
	}
	if panel.removing.as_deref() == Some(id) {
		panel.removing = None;
	}
	if panel
		.account_removing
		.as_ref()
		.is_some_and(|removal| removal.provider == id)
	{
		panel.account_removing = None;
	}
}

fn begin_provider_key(s: &mut State, id: &str, tx: &mut Tx) {
	let focus = {
		let Some(screen) = &mut s.settings else {
			return;
		};
		screen.providers.expanded.insert(id.to_owned());
		screen.providers.removing = None;
		screen.providers.account_removing = None;
		screen.providers.editing = Some(id.to_owned());
		screen.providers.key.replace_text("");
		format!("settings-provider-key-{id}")
	};
	tx.focus_when_shown(focus, true);
}

fn cancel_provider_flow(s: &mut State, tx: &mut Tx) {
	if let Some(screen) = &mut s.settings {
		let panel = &mut screen.providers;
		if let Some(id) = panel.editing.take().or_else(|| panel.removing.take()) {
			tx.focus_when_shown(format!("settings-provider-expand-{id}"), true);
		}
		panel.key.replace_text("");
	}
}

fn submit_provider_key(s: &mut State, tx: &mut Tx) {
	let submitted = {
		let Some(screen) = &mut s.settings else {
			return;
		};
		let Some(id) = screen.providers.editing.clone() else {
			return;
		};
		let key = screen.providers.key.text.trim().to_owned();
		if key.is_empty() {
			return;
		}
		screen.providers.editing = None;
		screen.providers.key.replace_text("");
		(id, key)
	};
	tx.focus_when_shown(SEARCH_KEY, true);
	s.emit("provider-key", submitted.0, vec![DesktopAnswer {
		id:    "value".to_owned(),
		value: submitted.1,
	}]);
}

fn begin_provider_remove(s: &mut State, id: &str, tx: &mut Tx) {
	if let Some(screen) = &mut s.settings {
		screen.providers.expanded.insert(id.to_owned());
		screen.providers.editing = None;
		screen.providers.key.replace_text("");
		screen.providers.removing = Some(id.to_owned());
		tx.focus_when_shown(format!("settings-provider-remove-cancel-{id}"), true);
	}
}

fn confirm_provider_remove(s: &mut State, tx: &mut Tx) {
	let removed = {
		let Some(screen) = &mut s.settings else {
			return;
		};
		let Some(id) = screen.providers.removing.take() else {
			return;
		};
		id
	};
	tx.focus_when_shown(SEARCH_KEY, true);
	s.emit("provider-remove-key", removed, vec![DesktopAnswer {
		id:    "value".to_owned(),
		value: "true".to_owned(),
	}]);
}

fn begin_account_remove(s: &mut State, target: AccountRemove, tx: &mut Tx) {
	if let Some(screen) = &mut s.settings {
		tx.focus_when_shown(
			format!("settings-provider-account-remove-cancel-{}-{}", target.provider, target.account),
			true,
		);
		screen.providers.account_removing = Some(target);
	}
}

fn cancel_account_remove(s: &mut State, tx: &mut Tx) {
	if let Some(screen) = &mut s.settings
		&& let Some(target) = screen.providers.account_removing.take()
	{
		tx.focus_when_shown(
			format!("settings-provider-account-remove-{}-{}", target.provider, target.account),
			true,
		);
	}
}

fn confirm_account_remove(s: &mut State, tx: &mut Tx) {
	let target = {
		let Some(screen) = &mut s.settings else {
			return;
		};
		let Some(target) = screen.providers.account_removing.take() else {
			return;
		};
		target
	};
	tx.focus_when_shown(SEARCH_KEY, true);
	s.emit("provider-remove-account", target.provider, vec![DesktopAnswer {
		id:    "accountId".to_owned(),
		value: target.account,
	}]);
}

#[cfg(test)]
mod tests {
	use rune::{Env, Key, KeyEvent, Runtime};

	use super::*;
	use crate::{Command, DesktopProviderPrompt, DesktopWorkspace};

	fn provider(id: &str, label: &str) -> DesktopProvider {
		DesktopProvider {
			id:             id.to_owned(),
			label:          label.to_owned(),
			connected:      false,
			enabled:        true,
			can_set_key:    false,
			has_stored_key: false,
			source:         String::new(),
			notice:         String::new(),
			login_methods:  Vec::new(),
			accounts:       Vec::new(),
		}
	}

	fn state(providers: Vec<DesktopProvider>) -> State {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(DesktopWorkspace {
			providers,
			..DesktopWorkspace::default()
		})));
		state.settings = Some(Screen { page: Page::Providers, ..Screen::default() });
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
	fn the_initial_page_shows_the_whole_catalog_and_searches_aliases() {
		let mut providers: Vec<DesktopProvider> = (0..24)
			.map(|index| provider(&format!("p{index}"), &format!("Provider {index}")))
			.collect();
		let mut aliased = provider("vendor:acme", "Acme");
		aliased.login_methods =
			vec![DesktopChoice { id: "browser".to_owned(), label: "Browser sign-in".to_owned() }];
		providers.push(aliased);
		let mut rt = runtime(state(providers));

		assert!(rt.find(SEARCH_KEY).is_some());
		for index in [0, 12, 23] {
			assert!(rt.find(&format!("provider-p{index}")).is_some(), "row {index} is not capped");
		}
		assert!(rt.find("provider-vendor:acme").is_some());
		let copy = rt
			.elements()
			.into_iter()
			.find(|el| el.key.as_deref() == Some("settings-provider-copy-vendor:acme"))
			.expect("copyable provider ID");
		assert_eq!(copy.role, "button");
		assert!(
			copy
				.label
				.as_deref()
				.unwrap_or_default()
				.contains("vendor:acme"),
			"the copy action names the exact ID"
		);

		rt.update(|s, _| {
			s.settings
				.as_mut()
				.expect("providers are open")
				.providers
				.query
				.replace_text("browser");
		});
		rt.frame(0.0);
		assert!(rt.find("provider-vendor:acme").is_some());
		assert!(rt.find("provider-p0").is_none());

		rt.update(|s, _| {
			s.settings
				.as_mut()
				.unwrap()
				.providers
				.query
				.replace_text("p23");
		});
		rt.frame(0.0);
		assert!(rt.find("provider-p23").is_some());
		assert!(rt.find("provider-p0").is_none(), "search still reaches later rows only by match");
	}

	#[test]
	fn capabilities_gate_the_actions_and_removal_needs_confirmation() {
		let mut configured = provider("p", "Example");
		configured.connected = true;
		configured.enabled = false;
		configured.can_set_key = true;
		configured.has_stored_key = true;
		configured.source = "stored login".to_owned();
		configured.notice = "The saved session expires soon.".to_owned();
		configured.login_methods = vec![DesktopChoice {
			id:    "oauth".to_owned(),
			label: "Sign in with Example".to_owned(),
		}];
		configured.accounts = vec![DesktopProviderAccount {
			id:      "work".to_owned(),
			label:   "Work account".to_owned(),
			detail:  "person@example.test".to_owned(),
			active:  false,
			can_use: true,
		}];
		let mut bare = provider("bare", "Bare");
		bare.connected = true;
		let mut rt = runtime(state(vec![configured, bare]));

		assert!(rt.find("settings-provider-edit-p").is_none(), "details stay collapsed");
		let (x, y) = rt
			.find("settings-provider-expand-p")
			.expect("set up action");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.25);
		assert!(rt.find("settings-provider-edit-p").is_some());
		assert!(rt.find("settings-provider-login-p-oauth").is_some());
		assert!(rt.find("settings-provider-enabled-p").is_some());
		assert!(rt.find("settings-provider-account-use-p-work").is_some());
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.text.as_deref() == Some("The saved session expires soon.")),
			"real provider notices render"
		);
		assert!(
			rt.find("settings-provider-edit-bare").is_none(),
			"a provider without key support has no key action"
		);

		let (x, y) = rt
			.find("settings-provider-account-remove-p-work")
			.expect("remove account action");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.5);
		assert!(
			rt.find("settings-provider-account-remove-confirm-p-work")
				.is_some()
		);
		let (x, y) = rt
			.find("settings-provider-account-remove-cancel-p-work")
			.expect("cancel remove account");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.75);
		assert!(
			rt.find("settings-provider-account-remove-confirm-p-work")
				.is_none()
		);
	}

	#[test]
	fn saving_a_key_keeps_search_focused_when_the_provider_moves_to_connected() {
		let mut row = provider("p", "Example");
		row.can_set_key = true;
		let mut rt = runtime(state(vec![row.clone()]));

		for (id, time) in [("settings-provider-expand-p", 0.25), ("settings-provider-edit-p", 0.5)] {
			let (x, y) = rt.find(id).expect("provider key action");
			rt.pointer_down(x, y);
			rt.pointer_up(x, y);
			rt.frame(time);
		}
		rt.key(KeyEvent { key: Key::Text("fixture-key".into()), mods: Mods::default() });
		rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
		rt.frame(0.75);
		row.connected = true;
		row.has_stored_key = true;
		rt.update(|s, _| {
			s.apply(Command::SettingsStatus("Saved a key.".into(), Some("providers".into())));
			s.apply(Command::Workspace(Box::new(DesktopWorkspace {
				providers: vec![row],
				..DesktopWorkspace::default()
			})));
		});
		rt.frame(1.0);
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.focused && el.key.as_deref() == Some(SEARCH_KEY))
		);
	}

	fn login() -> DesktopProviderLogin {
		DesktopProviderLogin {
			id:           "flow-1".to_owned(),
			provider_id:  "p".to_owned(),
			title:        "Sign in to Example".to_owned(),
			message:      "Open the page and enter the code it shows.".to_owned(),
			url:          "https://example.test/device".to_owned(),
			instructions: "Paste the code from the browser.".to_owned(),
			prompt:       Some(DesktopProviderPrompt {
				id:          "code".to_owned(),
				label:       "Code".to_owned(),
				placeholder: "ABC-123".to_owned(),
				allow_empty: false,
				secret:      true,
			}),
		}
	}

	#[test]
	fn the_sign_in_panel_focuses_masks_and_keeps_same_prompt_edits() {
		let configured = provider("p", "Example");
		let mut rt = runtime(state(vec![configured]));
		let mut next = login();
		rt.update(|s, _| apply_login(s, Some(next.clone())));
		rt.frame(0.0);

		assert!(rt.find(LOGIN_PANEL).is_some());
		assert!(rt.find("provider-login-copy-url").is_some());
		assert!(rt.find("provider-login-open-url").is_some());
		assert!(rt.find("provider-login-copy-instructions").is_some());
		let input = rt
			.elements()
			.into_iter()
			.find(|el| el.key.as_deref() == Some(LOGIN_INPUT))
			.expect("sign-in prompt");
		assert_eq!(input.role, "textbox");
		assert_eq!(input.label.as_deref(), Some("Code"));
		assert!(input.focused, "the new prompt takes focus");
		assert!(input.text.is_none(), "a secret prompt starts masked");

		rt.key(KeyEvent { key: Key::Text("ABC-123".into()), mods: rune::Mods::default() });
		rt.frame(0.0);
		assert_eq!(
			rt.state
				.settings
				.as_ref()
				.unwrap()
				.providers
				.login_draft
				.as_ref()
				.unwrap()
				.value
				.text,
			"ABC-123"
		);

		rt.update(|s, _| apply_login(s, Some(next.clone())));
		rt.frame(0.0);
		assert_eq!(
			rt.state
				.settings
				.as_ref()
				.unwrap()
				.providers
				.login_draft
				.as_ref()
				.unwrap()
				.value
				.text,
			"ABC-123",
			"the same prompt republished keeps what the user typed"
		);

		let (x, y) = rt.find("provider-login-reveal").expect("mask toggle");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(
			rt.state
				.settings
				.as_ref()
				.unwrap()
				.providers
				.login_draft
				.as_ref()
				.unwrap()
				.revealed
		);

		next.prompt.as_mut().unwrap().id = "code-2".to_owned();
		rt.update(|s, _| apply_login(s, Some(next.clone())));
		rt.frame(0.0);
		assert_eq!(
			rt.state
				.settings
				.as_ref()
				.unwrap()
				.providers
				.login_draft
				.as_ref()
				.unwrap()
				.value
				.text,
			"",
			"a new prompt discards the previous answer"
		);
		assert!(
			!rt.state
				.settings
				.as_ref()
				.unwrap()
				.providers
				.login_draft
				.as_ref()
				.unwrap()
				.revealed,
			"a new secret prompt is masked again"
		);

		let (x, y) = rt.find("provider-login-cancel").expect("cancel sign-in");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.state.provider_login.is_none());
		assert!(rt.find(LOGIN_PANEL).is_none());
	}

	#[test]
	fn sign_in_publications_are_dropped_when_the_page_cannot_show_them() {
		let configured = provider("p", "Example");
		let mut rt = runtime(state(vec![configured]));
		rt.update(|s, tx| super::super::open_page(s, Page::General, tx));
		rt.frame(0.0);

		rt.update(|s, _| apply_login(s, Some(login())));
		assert!(rt.state.provider_login.is_none(), "a hidden flow is not retained");

		rt.update(|s, tx| super::super::open_page(s, Page::Providers, tx));
		rt.update(|s, _| apply_login(s, Some(login())));
		assert!(rt.state.provider_login.is_some());
		rt.update(|s, tx| super::super::open_page(s, Page::Models, tx));
		assert!(rt.state.provider_login.is_none(), "leaving Providers cancels the active flow");
	}
}
