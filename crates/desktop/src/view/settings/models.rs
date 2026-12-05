//! Models settings: one row per available model, grouped by provider, with
//! the default-model choice and the composer visibility switch on each row.

use std::{
	borrow::Cow,
	collections::{HashMap, HashSet},
	rc::Rc,
};

use rune::{El, GrowthSpec, TextEdit, Tx, col, el, icon, row, spacer, text};
use rune_kit::{Kit, Switch};
use rune_theme_opencode::icons;

use super::{
	super::{
		composer::Picker,
		navigation, picker,
		style::{UI, UI_MED},
	},
	Screen, State, action_button, card, note, search_box, search_field,
};
use crate::DesktopModel;

pub(super) const SEARCH_KEY: &str = "settings-model-search";
const MODEL_ROWS: &str = "settings-model-rows";

#[derive(Default)]
pub(super) struct Panel {
	query:     TextEdit,
	collapsed: HashSet<String>,
}

struct Group {
	provider_id: String,
	label:       String,
	total:       usize,
	visible:     usize,
	models:      Vec<usize>,
}

struct ProviderHeader {
	provider_id: String,
	label:       String,
	total:       usize,
	matches:     usize,
	visible:     usize,
	expanded:    bool,
}

enum Line {
	Header(ProviderHeader),
	Model(usize),
}

impl Line {
	fn key(&self, s: &State) -> String {
		match self {
			Line::Header(header) => format!("settings-model-group-{}", header.provider_id),
			Line::Model(index) => s.workspace.models.get(*index).map_or_else(
				|| "settings-model-row-missing".to_owned(),
				|model| format!("settings-model-row-{}", model.id),
			),
		}
	}
}

pub(super) fn page(s: &State, screen: &Screen, kit: &Kit, compact: bool) -> El {
	let models = &s.workspace.models;
	let hidden_count = models.iter().filter(|model| model.hidden).count();
	let shown_count = models.len().saturating_sub(hidden_count);
	let default = &s.workspace.preferences.default_model_id;
	let default_model = models.iter().find(|model| model.id == *default);
	let title = &s.workspace.preferences.title_model_id;
	let title_model = models.iter().find(|model| model.id == *title);
	let title_label = match title_model {
		Some(model) => format!("{} / {}", provider_of(model), model_name(model)),
		None if title.is_empty() => "Automatic".to_owned(),
		None => format!("{title} (unavailable)"),
	};
	let title_setting = card(kit).padding(16.0).child(
		row()
			.w_full()
			.gap(12.0)
			.flex_wrap()
			.center_y()
			.child(
				col()
					.gap(4.0)
					.grow(1.0)
					.min_w(0.0)
					.child(text("Title model").font(UI_MED).color(kit.c.text_base))
					.child(note(kit, "Names sessions without changing the chat model.")),
			)
			.child(
				action_button(
					kit,
					Picker::TitleModel.trigger().to_owned(),
					title_label.clone(),
					kit.c.text_base,
				)
				.label(format!("Title model: {title_label}"))
				.expanded(s.picker == Some(Picker::TitleModel))
				.on_press_tx(|s: &mut State, tx| picker::open(s, Picker::TitleModel, tx)),
			),
	);

	let mut summary = col()
		.key("settings-models-summary")
		.w_full()
		.gap(10.0)
		.padding(16.0)
		.radius(kit.radius.lg)
		.fill(kit.c.layer_01)
		.border(1.0, kit.c.border_muted);
	let mut facts = col().w_full().gap(4.0);
	facts = facts.child(match default_model {
		Some(model) => row()
			.w_full()
			.gap(8.0)
			.center_y()
			.flex_wrap()
			.child(
				text(format!("Default: {}", model_name(model)))
					.font(UI_MED)
					.color(kit.c.text_base),
			)
			.child(text(provider_of(model)).font(UI).color(kit.c.text_muted)),
		None if default.is_empty() => note(kit, "No default model is set."),
		None => note(kit, &format!("Default: {default} (unavailable)")),
	});
	if !s.workspace.model_id.is_empty() {
		let current = if s.workspace.model_label.is_empty() {
			&s.workspace.model_id
		} else {
			&s.workspace.model_label
		};
		facts = facts.child(note(kit, &format!("Current session: {current}")));
	}
	if !models.is_empty() {
		facts = facts.child(note(
			kit,
			&format!(
				"{shown_count} of {} models are shown in the composer picker{}. Hidden models stay \
				 listed here.",
				models.len(),
				if hidden_count == 0 {
					String::new()
				} else {
					format!(" ({hidden_count} hidden)")
				}
			),
		));
	}
	let mut actions = row().gap(8.0).center_y().flex_wrap();
	actions = actions.child(
		action_button(
			kit,
			"settings-models-refresh".to_owned(),
			"Refresh models".to_owned(),
			kit.c.text_base,
		)
		.on_press(|s: &mut State| s.emit_simple("refresh-models")),
	);
	let mut reset = action_button(
		kit,
		"settings-models-reset".to_owned(),
		"Show all models".to_owned(),
		kit.c.text_base,
	);
	if hidden_count == 0 {
		reset = reset.disabled(true).opacity(0.55);
	} else {
		reset = reset.on_press(|s: &mut State| s.emit_simple("model-visibility-reset"));
	}
	summary = summary.child(facts).child(actions.child(reset));
	let mut page = col()
		.key("settings-models-page")
		.w_full()
		.gap(12.0)
		.child(title_setting)
		.child(summary);

	if models.is_empty() {
		return page.child(
			card(kit).padding(16.0).child(
				note(
					kit,
					"No models are available. Connect a provider in Providers to add its models.",
				)
				.role("status"),
			),
		);
	}
	if hidden_count == models.len() {
		page = page.child(
			text(
				"Every model is hidden, so the composer has no model choices. Turn one on below or \
				 show all models.",
			)
			.font(UI.lh(20.0))
			.color(kit.c.warning.fg)
			.wrap()
			.role("status"),
		);
	}

	let field = search_field(
		kit,
		SEARCH_KEY,
		"Search models",
		&screen.models.query,
		|s| {
			&mut s
				.settings
				.as_mut()
				.expect("model search is mounted")
				.models
				.query
		},
		compact,
	);
	page = page.child(search_box(kit, field, compact));

	let query = screen.models.query.text.trim().to_lowercase();
	let lines = lines(s, screen, &query);
	if lines.is_empty() {
		let mut empty = card(kit).padding(16.0).gap(8.0).child(
			note(kit, "No matching models. Search by model name, ID, or provider.").role("status"),
		);
		if !query.is_empty() {
			empty = empty.child(
				action_button(
					kit,
					"settings-model-search-clear".to_owned(),
					"Clear search".to_owned(),
					kit.c.text_muted,
				)
				.on_press_tx(|s: &mut State, tx: &mut Tx| {
					if let Some(screen) = &mut s.settings {
						screen.models.query.replace_text("");
					}
					tx.focus_when_shown(SEARCH_KEY, true);
				}),
			);
		}
		return page.child(empty);
	}
	let row_count = lines.len();
	let lines = Rc::new(lines);
	let keyed = Rc::clone(&lines);
	let built = Rc::clone(&lines);
	let row_kit = kit.clone();
	let searching = !query.is_empty();
	let rows = col()
		.key(MODEL_ROWS)
		.role("list")
		.label_static("Models by provider")
		.w_full()
		.growth(GrowthSpec::default())
		.virtual_rows(
			row_count,
			56.0,
			move |s: &State, index| Cow::Owned(keyed[index].key(s)),
			move |s: &State, index| line_row(s, &built[index], &row_kit, compact, searching),
		)
		.virtual_overscan(0.75, 0.5);
	page.child(
		col()
			.w_full()
			.radius(kit.radius.lg)
			.fill(kit.c.layer_01)
			.border(1.0, kit.c.border_muted)
			.child(rows),
	)
}

fn lines(s: &State, screen: &Screen, query: &str) -> Vec<Line> {
	let terms: Vec<&str> = query.split_whitespace().collect();
	// The worker already sorts models by provider label/id and then model
	// label/id, so preserving that order groups without a second sort.
	let mut groups: Vec<Group> = Vec::new();
	let mut group_by_provider: HashMap<String, usize> = HashMap::new();
	let mut provider_terms: HashMap<String, String> = HashMap::new();
	for (index, model) in s.workspace.models.iter().enumerate() {
		let provider_id = model.provider_id.trim().to_owned();
		let group_index = if let Some(&group) = group_by_provider.get(&provider_id) {
			group
		} else {
			group_by_provider.insert(provider_id.clone(), groups.len());
			groups.push(Group {
				provider_id: provider_id.clone(),
				label:       provider_of(model),
				total:       0,
				visible:     0,
				models:      Vec::new(),
			});
			groups.len() - 1
		};
		let group = &mut groups[group_index];
		group.total += 1;
		group.visible += usize::from(!model.hidden);
		if terms.is_empty() {
			group.models.push(index);
			continue;
		}
		let provider_haystack = provider_terms.entry(provider_id).or_insert_with(|| {
			format!(
				"{} {} {}",
				model.provider.to_lowercase(),
				model.provider_id.to_lowercase(),
				group.label.to_lowercase()
			)
		});
		if terms.iter().all(|term| provider_haystack.contains(term)) {
			group.models.push(index);
			continue;
		}
		let haystack = format!(
			"{} {} {} {}",
			model.label.to_lowercase(),
			model.id.to_lowercase(),
			model.provider.to_lowercase(),
			model.provider_id.to_lowercase()
		);
		if terms.iter().all(|term| haystack.contains(term)) {
			group.models.push(index);
		}
	}
	let mut lines = Vec::new();
	for group in groups.into_iter().filter(|group| !group.models.is_empty()) {
		let expanded = !query.is_empty() || !screen.models.collapsed.contains(&group.provider_id);
		lines.push(Line::Header(ProviderHeader {
			provider_id: group.provider_id,
			label: group.label,
			total: group.total,
			matches: group.models.len(),
			visible: group.visible,
			expanded,
		}));
		if expanded {
			lines.extend(group.models.into_iter().map(Line::Model));
		}
	}
	lines
}

fn line_row(s: &State, line: &Line, kit: &Kit, compact: bool, searching: bool) -> El {
	match line {
		Line::Header(header) => {
			header_row(header, kit, compact, searching, s.workspace.remote.is_some())
		},
		Line::Model(index) => match s.workspace.models.get(*index) {
			Some(model) => model_row(s, model, kit, compact),
			None => note(kit, "This model is no longer available."),
		},
	}
}

fn header_row(
	header: &ProviderHeader,
	kit: &Kit,
	compact: bool,
	searching: bool,
	remote: bool,
) -> El {
	let ProviderHeader { provider_id, label, total, matches, visible, expanded } = header;
	let count = if *total == 1 {
		"1 model".to_owned()
	} else if matches == total {
		format!("{total} models")
	} else {
		format!("{matches} of {total} models")
	};
	let accessible = if provider_id.is_empty() {
		format!("{label}, {count}")
	} else {
		format!("{label}, provider ID {provider_id}, {count}")
	};
	let mut meta = row().gap(8.0).center_y().min_w(0.0).shrink();
	meta = meta.child(
		text(label.to_owned())
			.font(UI_MED)
			.color(kit.c.text_muted)
			.truncate(),
	);
	if !provider_id.is_empty() && provider_id != label {
		meta = meta.child(
			text(provider_id.to_owned())
				.font(UI)
				.color(kit.c.text_muted)
				.truncate(),
		);
	}
	let heading = if searching {
		row()
			.key(format!("settings-model-group-{provider_id}"))
			.w_full()
			.min_h(40.0)
			.px(12.0)
			.py(8.0)
			.gap(8.0)
			.center_y()
			.role("group")
			.label(accessible)
			.child(meta.a11y_hidden())
			.child(spacer())
			.child(text(count).font(UI).color(kit.c.text_muted).a11y_hidden())
	} else {
		let id = provider_id.clone();
		navigation::button(kit, format!("settings-model-group-{provider_id}"))
			.w_full()
			.min_h(40.0)
			.px(12.0)
			.py(8.0)
			.gap(8.0)
			.center_y()
			.label(format!("{accessible}. {}", if *expanded { "Collapse" } else { "Expand" }))
			.expanded(*expanded)
			.child(
				icon(
					if *expanded {
						&icons::CHEVRON_DOWN
					} else {
						&icons::CHEVRON_RIGHT
					},
					14.0,
				)
				.color(kit.c.icon_faint)
				.a11y_hidden(),
			)
			.child(meta.a11y_hidden())
			.child(spacer())
			.child(text(count).font(UI).color(kit.c.text_muted).a11y_hidden())
			.on_press(move |s| toggle_group(s, &id))
	};
	if provider_id.is_empty() || remote {
		return heading;
	}
	let buttons = row()
		.gap(4.0)
		.pr(8.0)
		.center_y()
		.child(provider_visibility(header, kit, true, visible == total))
		.child(provider_visibility(header, kit, false, *visible == 0));
	if compact {
		col().w_full().pb(6.0).child(heading).child(buttons.pl(8.0))
	} else {
		row()
			.w_full()
			.center_y()
			.child(heading.grow(1.0).min_w(0.0))
			.child(buttons)
	}
}

fn provider_visibility(header: &ProviderHeader, kit: &Kit, show: bool, disabled: bool) -> El {
	let id = header.provider_id.clone();
	let verb = if show { "Show" } else { "Hide" };
	let label = format!("{verb} all {} models", header.label);
	let button = action_button(
		kit,
		format!("settings-model-provider-{}-{id}", if show { "show" } else { "hide" }),
		format!("{verb} all"),
		kit.c.text_muted,
	)
	.label(label.clone())
	.help(format!("{label} in the composer picker, including models outside the search."));
	if disabled {
		button.disabled(true).opacity(0.55)
	} else {
		button.on_press(move |s: &mut State| {
			s.emit("model-visibility-provider", id.clone(), vec![crate::DesktopAnswer {
				id:    "value".to_owned(),
				value: show.to_string(),
			}]);
		})
	}
}

fn model_row(s: &State, model: &DesktopModel, kit: &Kit, compact: bool) -> El {
	let selected = model.id == s.workspace.preferences.default_model_id;
	let current = !s.workspace.model_id.is_empty() && model.id == s.workspace.model_id;
	let label = model_name(model);
	let provider = provider_of(model);
	let mut tags = row().gap(6.0).center_y().flex_wrap().a11y_hidden();
	tags = tags.child(el_tag(
		if model.hidden { "Hidden" } else { "Shown" },
		if model.hidden {
			kit.c.warning.icon
		} else {
			kit.c.text_muted
		},
	));
	if selected {
		tags = tags.child(el_tag("Default", kit.c.success.fg));
	}
	if current {
		tags = tags.child(el_tag("Current", kit.c.text_muted));
	}
	let mut description = format!(
		"{label}, {provider}. ID {}{}{}",
		model.id,
		if selected { ", default" } else { "" },
		if current { ", current session" } else { "" }
	);
	if model.hidden {
		description.push_str(", hidden from the composer");
	}
	let mut details = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(
		row()
			.w_full()
			.gap(8.0)
			.center_y()
			.flex_wrap()
			.child(
				text(label.clone())
					.font(UI_MED)
					.color(if model.hidden {
						kit.c.text_muted
					} else {
						kit.c.text_base
					})
					.truncate()
					.a11y_hidden(),
			)
			.child(tags),
	);
	let meta = text(model.id.clone())
		.font(UI)
		.color(kit.c.text_muted)
		.truncate()
		.a11y_hidden();
	details = details.child(meta);
	let mut select = navigation::button(kit, format!("settings-model-{}", model.id))
		.role("radio")
		.checked(selected)
		.w_full()
		.gap(8.0)
		.center_y()
		.px(8.0)
		.py(6.0)
		.min_h(44.0)
		.radius(kit.radius.md)
		.label(format!("Use {description} as the default model"));
	if !selected {
		let id = model.id.clone();
		select = select.on_press(move |s: &mut State| s.change_setting("defaultModelId", &id));
	}
	select = select
		.child(
			if selected {
				icon(&icons::CHECK, 16.0).color(kit.c.icon_base)
			} else {
				el().w(16.0)
			}
			.a11y_hidden(),
		)
		.child(details);
	let visible = !model.hidden;
	let switch_label = if visible {
		format!("Hide {label} from the model picker")
	} else {
		format!("Show {label} in the model picker")
	};
	let switch_id = model.id.clone();
	let switch = Switch::new(visible)
		.label(switch_label.clone())
		.hide_label()
		.on_toggle(move |s: &mut State| set_visibility(s, &switch_id, !visible))
		.build(kit)
		.key(format!("settings-model-visibility-{}", model.id))
		.help(switch_label);
	let body = if compact {
		col().items_start().gap(6.0).child(select).child(switch)
	} else {
		row()
			.center_y()
			.gap(12.0)
			.child(select.grow(1.0))
			.child(switch)
	};
	row()
		.key(format!("settings-model-row-{}", model.id))
		.w_full()
		.min_h(if compact { 72.0 } else { 56.0 })
		.px(12.0)
		.py(6.0)
		.child(body.w_full())
}

fn el_tag(label: &str, color: rune::Color) -> El {
	row()
		.gap(4.0)
		.center_y()
		.child(el().size(5.0, 5.0).radius(2.5).fill(color).a11y_hidden())
		.child(text(label.to_owned()).font(UI).color(color).a11y_hidden())
}

fn set_visibility(s: &mut State, id: &str, visible: bool) {
	s.emit("model-visibility", id, vec![crate::DesktopAnswer {
		id:    "value".to_owned(),
		value: visible.to_string(),
	}]);
}

fn toggle_group(s: &mut State, provider_id: &str) {
	let Some(screen) = &mut s.settings else {
		return;
	};
	if !screen.models.collapsed.remove(provider_id) {
		screen.models.collapsed.insert(provider_id.to_owned());
	}
}

fn model_name(model: &DesktopModel) -> String {
	if model.label.trim().is_empty() {
		model.id.clone()
	} else {
		model.label.clone()
	}
}

fn provider_of(model: &DesktopModel) -> String {
	if !model.provider.trim().is_empty() {
		model.provider.clone()
	} else if !model.provider_id.trim().is_empty() {
		model.provider_id.clone()
	} else {
		"Other".to_owned()
	}
}

#[cfg(test)]
mod tests {
	use rune::{Env, Runtime};

	use super::{super::Page, *};
	use crate::{Command, DesktopWorkspace};

	fn model(
		id: &str,
		label: &str,
		provider: &str,
		provider_id: &str,
		hidden: bool,
	) -> DesktopModel {
		DesktopModel {
			id: id.to_owned(),
			label: label.to_owned(),
			provider: provider.to_owned(),
			provider_id: provider_id.to_owned(),
			hidden,
			..DesktopModel::default()
		}
	}

	fn workspace() -> DesktopWorkspace {
		DesktopWorkspace {
			models: vec![
				model("alpha/one", "One", "Alpha", "alpha", false),
				model("alpha/two", "Two", "Alpha", "alpha", true),
				model("beta/three", "Three", "Alpha", "beta", false),
			],
			model_id: "alpha/one".to_owned(),
			preferences: crate::DesktopPreferences {
				default_model_id: "beta/three".to_owned(),
				..crate::DesktopPreferences::default()
			},
			..DesktopWorkspace::default()
		}
	}

	fn settings_state() -> State {
		let mut state = State::default();
		state.apply(Command::Workspace(Box::new(workspace())));
		state.settings = Some(Screen { page: Page::Models, ..Screen::default() });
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
	fn grouped_rows_show_visibility_and_collapse_but_search_reveals_them() {
		let mut rt = runtime(settings_state());
		assert!(rt.find("settings-model-group-alpha").is_some());
		assert!(rt.find("settings-model-group-beta").is_some());
		assert!(rt.find("settings-model-visibility-alpha/one").is_some());
		let hidden = rt
			.elements()
			.into_iter()
			.find(|el| el.key.as_deref() == Some("settings-model-visibility-alpha/two"))
			.expect("hidden model keeps its switch");
		assert!(
			hidden
				.label
				.as_deref()
				.unwrap_or_default()
				.contains("Show Two"),
			"hidden rows say what the switch will do"
		);
		assert!(
			rt.elements()
				.iter()
				.any(|el| el.text.as_deref() == Some("Default"))
				&& rt
					.elements()
					.iter()
					.any(|el| el.text.as_deref() == Some("Current")),
			"default and current session states are visible"
		);

		let (x, y) = rt.find("settings-model-group-alpha").expect("alpha group");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		assert!(rt.find("settings-model-row-alpha/one").is_none());
		assert!(rt.find("settings-model-group-beta").is_some());

		rt.update(|s, _| {
			s.settings
				.as_mut()
				.unwrap()
				.models
				.query
				.replace_text("alpha/one");
		});
		rt.frame(0.0);
		assert!(
			rt.find("settings-model-row-alpha/one").is_some(),
			"a search match expands its collapsed group"
		);
		assert!(rt.find("settings-model-group-beta").is_none());
	}

	#[test]
	fn the_composer_picker_hides_hidden_models_and_explains_an_empty_list() {
		let state = State {
			workspace: workspace(),
			workspace_seen: true,
			picker: Some(super::super::super::composer::Picker::Model),
			..State::default()
		};
		let mut rt =
			Runtime::new(state, super::super::super::view, (980.0, 760.0), Env::new(false, 1.0));
		rt.frame(0.0);

		assert!(rt.find("model-picker-option-alpha/one").is_some());
		assert!(rt.find("model-picker-option-beta/three").is_some());
		assert!(
			rt.find("model-picker-option-alpha/two").is_none(),
			"a hidden model is left out of the composer picker"
		);
		assert!(rt.find("model-picker-group-beta").is_some());

		rt.update(|s, _| {
			for model in &mut s.workspace.models {
				model.hidden = true;
			}
			// The picker is a modal; keep it open across the update.
			s.picker = Some(super::super::super::composer::Picker::Model);
		});
		rt.frame(0.0);
		assert!(rt.find("model-picker-option-alpha/one").is_none());
		assert!(
			rt.elements().iter().any(|el| el.text.as_deref()
				== Some("All models are hidden. Show one in Settings > Models.")),
			"the empty picker points at Settings"
		);
	}
}
