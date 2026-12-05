use std::{borrow::Cow, collections::HashMap, rc::Rc};

use rune::{
	Align, El, GrowthSpec, Key, KeyEvent, Mods, ScrollSpec, Side, Tx, col, el, icon, row, spacer,
	text, text_input,
};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{State, composer::Picker, navigation, settings, style::UI};
use crate::DesktopModel;

const MODEL_SEARCH: &str = "model-picker-search";
const MODEL_LIST: &str = "model-picker-list";
const MODEL_ROWS: &str = "model-picker-rows";
const EFFORT_LIST: &str = "effort-picker-list";
const AGENT_LIST: &str = "agent-mode-picker-list";
const AGENT_MODES: [(&str, &str); 2] = [("build", "Build"), ("plan", "Plan")];

pub(super) fn open(s: &mut State, picker: Picker, tx: &mut Tx) {
	s.picker = Some(picker);
	s.picker_query.replace_text("");
	s.picker_reveal = false;
	s.picker_index = match picker {
		Picker::Model => Some(0),
		Picker::TitleModel => matching_models(s)
			.iter()
			.position(|choice| choice.id(s) == s.workspace.preferences.title_model_id),
		Picker::Effort => s
			.workspace
			.efforts
			.iter()
			.position(|e| e.id == s.workspace.effort_id),
		Picker::AgentMode => Some(usize::from(s.workspace.plan_active)),
	}
	.unwrap_or_default();
	tx.focus_when_shown(
		match picker {
			Picker::Model | Picker::TitleModel => MODEL_SEARCH,
			Picker::Effort => EFFORT_LIST,
			Picker::AgentMode => AGENT_LIST,
		},
		tx.by_keys(),
	);
	if picker.is_model() {
		if s.workspace.remote.is_none() {
			s.emit_simple("model-picker-refresh");
		}
		reveal_active(s, tx);
	} else {
		tx.scroll_into_view(option_key(picker, s.picker_index));
	}
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
	s.picker_reveal = false;
	if let Some(picker) = s.picker.take() {
		tx.focus(picker.trigger(), tx.focus_visible());
	}
}

pub(super) fn mount(s: &State, kit: &Kit, layer: &mut Vec<El>) {
	match s.picker {
		Some(picker @ (Picker::Model | Picker::TitleModel)) => {
			layer.push(
				el()
					.key("model-picker-scrim")
					.absolute(0.0, 0.0)
					.w_full()
					.h_full()
					.fill(kit.c.scrim)
					.a11y_hidden(),
			);
			layer.push(
				col()
					.key("model-picker-layer")
					.absolute(0.0, 0.0)
					.w_full()
					.h_full()
					.items_center()
					.px(16.0)
					.pt(64.0)
					.pb(16.0)
					.child(model_panel(s, kit, picker)),
			);
		},
		Some(Picker::Effort) => layer.push(choice_panel(
			s,
			kit,
			Picker::Effort,
			s.workspace
				.efforts
				.iter()
				.map(|effort| (effort.id.as_str(), effort.label.as_str())),
		)),
		Some(Picker::AgentMode) => {
			layer.push(choice_panel(s, kit, Picker::AgentMode, AGENT_MODES.into_iter()))
		},
		None => {},
	}
}

#[derive(Clone, Copy)]
enum ModelChoice {
	Automatic,
	Model(usize),
}

impl ModelChoice {
	fn id(self, s: &State) -> &str {
		match self {
			Self::Automatic => "",
			Self::Model(index) => &s.workspace.models[index].id,
		}
	}

	fn key(self, s: &State) -> String {
		match self {
			Self::Automatic => "model-picker-automatic".to_owned(),
			Self::Model(index) => model_option_key(&s.workspace.models[index].id),
		}
	}
}

fn matching_models(s: &State) -> Vec<ModelChoice> {
	picker_rows(s)
		.into_iter()
		.filter_map(|row| match row {
			PickerRow::Choice { choice, .. } => Some(choice),
			PickerRow::Header { .. } => None,
		})
		.collect()
}

pub(super) fn active_model(s: &State) -> Option<&str> {
	s.picker.filter(|picker| picker.is_model())?;
	matching_models(s)
		.get(s.picker_index)
		.map(|choice| choice.id(s))
}

pub(super) fn keep_active_model(s: &mut State, id: &str) {
	let choices = matching_models(s);
	s.picker_index = choices
		.iter()
		.position(|choice| choice.id(s) == id)
		.unwrap_or_default();
	s.picker_reveal = !choices.is_empty();
}

pub(super) fn reveal_active(s: &State, tx: &mut Tx) {
	if s.picker.is_some_and(Picker::is_model)
		&& let Some(choice) = matching_models(s).get(s.picker_index)
	{
		tx.scroll_into_view(choice.key(s));
	}
}

struct ModelGroup {
	id:     String,
	label:  String,
	models: Vec<usize>,
}

fn grouped_indices(s: &State, terms: &[&str], title_picker: bool) -> Vec<ModelGroup> {
	// Provider rows already arrive in display order.
	let mut providers: Vec<ModelGroup> = Vec::new();
	let mut group_by_provider = HashMap::new();
	let mut favorites = Vec::new();
	let mut recent = Vec::new();
	let mut free = Vec::new();
	for (index, model) in s.workspace.models.iter().enumerate() {
		if model.hidden && !title_picker {
			continue;
		}
		if !terms.is_empty() {
			let haystack =
				format!("{} {} {} {}", model.label, model.id, model.provider, model.provider_id)
					.to_lowercase();
			if !terms.iter().all(|term| haystack.contains(term)) {
				continue;
			}
		}
		if !title_picker {
			if model.favorite {
				favorites.push(index);
				continue;
			}
			if let Some(rank) = model.recent_rank {
				recent.push((rank, index));
				continue;
			}
			if model.free {
				free.push(index);
				continue;
			}
		}
		let group = *group_by_provider
			.entry(model.provider_id.as_str())
			.or_insert_with(|| {
				let next = providers.len();
				providers.push(ModelGroup {
					id:     model.provider_id.clone(),
					label:  model_label(model),
					models: Vec::new(),
				});
				next
			});
		providers[group].models.push(index);
	}
	recent.sort_unstable();
	let mut groups = Vec::new();
	for (id, label, models) in [
		("special:favorites", "Favorites", favorites),
		("special:recent", "Recent", recent.into_iter().map(|(_, index)| index).collect()),
		("special:free", "Free", free),
	] {
		if !models.is_empty() {
			groups.push(ModelGroup { id: id.to_owned(), label: label.to_owned(), models });
		}
	}
	groups.extend(providers);
	groups
}

fn model_option_key(id: &str) -> String {
	format!("model-picker-option-{id}")
}

fn group_key(provider_id: &str) -> String {
	format!("model-picker-group-{provider_id}")
}

fn option_key(picker: Picker, index: usize) -> String {
	format!("{}-option-{index}", picker.trigger())
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx, picker: Picker) -> bool {
	if picker == Picker::Model
		&& s.workspace.remote.is_none()
		&& event.key == Key::Command('d')
		&& !event.mods.alt
		&& !event.mods.shift
	{
		if !tx.key_repeat()
			&& let Some(ModelChoice::Model(index)) = matching_models(s).get(s.picker_index).copied()
		{
			toggle_favorite(s, index, s.picker_index);
		}
		return true;
	}
	if event.mods != Mods::default() || !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
		return false;
	}
	if picker.is_model() {
		let choices = matching_models(s);
		if choices.is_empty() {
			return true;
		}
		let index = s.picker_index.min(choices.len() - 1);
		match event.key {
			Key::Up | Key::Down => {
				s.picker_index = if event.key == Key::Up {
					index.saturating_sub(1)
				} else {
					(index + 1).min(choices.len() - 1)
				};
				tx.scroll_into_view(choices[s.picker_index].key(s));
			},
			Key::Enter if !tx.key_repeat() => {
				let id = choices[index].id(s).to_owned();
				choose(s, tx, picker, id);
			},
			_ => {},
		}
		return true;
	}
	let count = match picker {
		Picker::Effort => s.workspace.efforts.len(),
		Picker::AgentMode => AGENT_MODES.len(),
		Picker::Model | Picker::TitleModel => 0,
	};
	if count == 0 {
		return true;
	}
	let index = s.picker_index.min(count - 1);
	match event.key {
		Key::Up | Key::Down => {
			s.picker_index = if event.key == Key::Up {
				index.saturating_sub(1)
			} else {
				(index + 1).min(count - 1)
			};
			tx.scroll_into_view(option_key(picker, s.picker_index));
		},
		Key::Enter if !tx.key_repeat() => {
			let id = if picker == Picker::AgentMode {
				AGENT_MODES[index].0
			} else {
				s.workspace.efforts[index].id.as_str()
			};
			choose(s, tx, picker, id.to_owned());
		},
		_ => {},
	}
	true
}

fn choose(s: &mut State, tx: &mut Tx, picker: Picker, id: String) {
	match picker {
		Picker::Model if id != s.workspace.model_id => s.select_model(id),
		Picker::TitleModel if id != s.workspace.preferences.title_model_id => {
			s.change_setting("titleModelId", &id)
		},
		Picker::Effort if id != s.workspace.effort_id => s.emit("effort", id, Vec::new()),
		Picker::AgentMode
			if id != agent_mode(s)
				&& (id == "build" || s.workspace.plan_available)
				&& !super::navigation::transition_blocked(s)
				&& !s.busy =>
		{
			s.emit("agent-mode", id, Vec::new());
		},
		_ => {},
	}
	close(s, tx);
}

enum PickerRow {
	Header { group_id: String, label: String },
	Choice { choice: ModelChoice, position: usize },
}

fn picker_rows(s: &State) -> Vec<PickerRow> {
	let title_picker = s.picker == Some(Picker::TitleModel);
	let query = s.picker_query.text.trim().to_lowercase();
	let terms: Vec<_> = query.split_whitespace().collect();
	let mut rows = Vec::new();
	let mut position = 0;
	if title_picker && terms.iter().all(|term| "automatic".contains(term)) {
		rows.push(PickerRow::Choice { choice: ModelChoice::Automatic, position });
		position += 1;
	}
	for group in grouped_indices(s, &terms, title_picker) {
		rows.push(PickerRow::Header { group_id: group.id, label: group.label });
		for index in group.models {
			rows.push(PickerRow::Choice { choice: ModelChoice::Model(index), position });
			position += 1;
		}
	}
	rows
}

fn toggle_favorite(s: &mut State, model_index: usize, position: usize) {
	let model = &s.workspace.models[model_index];
	s.picker_index = position;
	s.emit("model-favorite", &model.id, vec![crate::DesktopAnswer {
		id:    "value".to_owned(),
		value: (!model.favorite).to_string(),
	}]);
}

fn model_choice(s: &State, kit: &Kit, picker: Picker, choice: ModelChoice, position: usize) -> El {
	let title_picker = picker == Picker::TitleModel;
	let current = if title_picker {
		&s.workspace.preferences.title_model_id
	} else {
		&s.workspace.model_id
	};
	let ModelChoice::Model(index) = choice else {
		return OptionRow {
			picker,
			index: position,
			id: "",
			label: "Automatic",
			current: current.is_empty(),
			active: position == s.picker_index,
		}
		.build(kit, None);
	};
	let model = &s.workspace.models[index];
	let label = model_title(model);
	let provider = model_label(model);
	let detail = if model.free {
		format!("{provider} · Free")
	} else {
		provider
	};
	let option = OptionRow {
		picker,
		index: position,
		id: &model.id,
		label: &label,
		current: model.id == *current,
		active: position == s.picker_index,
	}
	.build(kit, Some(&detail))
	.description(detail);
	if title_picker || s.workspace.remote.is_some() {
		return option;
	}
	let favorite_label = if model.favorite {
		format!("Remove {label} from Favorites")
	} else {
		format!("Add {label} to Favorites")
	};
	row()
		.w_full()
		.center_y()
		.pr(8.0)
		.child(option.shrink().min_w(0.0))
		.child(
			navigation::button(kit, format!("model-favorite-{}", model.id))
				.w(28.0)
				.h(28.0)
				.center_y()
				.justify_center()
				.tab_index(-1)
				.preserve_focus_on_press(true)
				.label(favorite_label.clone())
				.help(favorite_label)
				.child(
					text(if model.favorite { "★" } else { "☆" })
						.font(UI)
						.color(if model.favorite {
							kit.c.icon_base
						} else {
							kit.c.icon_muted
						})
						.a11y_hidden(),
				)
				.on_press(move |s: &mut State| toggle_favorite(s, index, position)),
		)
}

fn model_panel(s: &State, kit: &Kit, picker: Picker) -> El {
	let title_picker = picker == Picker::TitleModel;
	let title = if title_picker {
		"Select title model"
	} else {
		"Select model"
	};
	let rows = picker_rows(s);
	let active_key = rows.iter().find_map(|row| match row {
		PickerRow::Choice { choice, position } if *position == s.picker_index => Some(choice.key(s)),
		_ => None,
	});
	let mut query = text_input(&s.picker_query, UI)
		.key(MODEL_SEARCH)
		.single_line()
		.role("combobox")
		.label_static("Search models")
		.expanded(true)
		.controls(MODEL_LIST)
		.color(kit.c.text_base)
		.placeholder("Search models", kit.c.text_faint)
		.caret(kit.c.text_base, kit.selection())
		.grow(1.0)
		.shrink()
		.min_w(0.0)
		.autofocus()
		.on_edit(|s: &mut State| &mut s.picker_query)
		.on_input_change(|s: &mut State, tx| {
			s.picker_index = 0;
			tx.scroll_to_instant(MODEL_LIST, 0.0, 0.0);
		})
		.on_input_key(move |s: &mut State, event, tx| key(s, event, tx, picker));
	if let Some(active_key) = &active_key {
		query = query.active_descendant(active_key.clone());
	}
	if !title_picker && s.workspace.remote.is_none() {
		query = query
			.description("Use the arrow keys to highlight a model and Ctrl+D to toggle its favorite.");
	}
	let header = row()
		.key("model-picker-header")
		.w_full()
		.h(40.0)
		.px(14.0)
		.gap(6.0)
		.center_y()
		.child(
			icon(&icons::MAGNIFYING_GLASS, 16.0)
				.color(kit.c.icon_muted)
				.a11y_hidden(),
		)
		.child(query);
	let no_models = s.workspace.models.is_empty();
	let all_hidden = !title_picker
		&& rows.is_empty()
		&& !no_models
		&& s.workspace.models.iter().all(|model| model.hidden);
	let list = if rows.is_empty() {
		col().w_full().padding(6.0).child(
			text(if no_models && !title_picker {
				"No models available"
			} else if all_hidden {
				"All models are hidden. Show one in Settings > Models."
			} else {
				"No matching models"
			})
			.font(UI)
			.color(kit.c.text_muted)
			.wrap()
			.px(12.0)
			.py(14.0),
		)
	} else {
		let run_count = rows.len();
		let rows = Rc::new(rows);
		let keyed = Rc::clone(&rows);
		let built = Rc::clone(&rows);
		let row_kit = kit.clone();
		col()
			.key(MODEL_ROWS)
			.w_full()
			.growth(GrowthSpec::default())
			.virtual_rows(
				run_count,
				32.0,
				move |s: &State, index| {
					Cow::Owned(match &keyed[index] {
						PickerRow::Header { group_id, .. } => group_key(group_id),
						PickerRow::Choice { choice, .. } => choice.key(s),
					})
				},
				move |s: &State, index| match &built[index] {
					PickerRow::Header { label, .. } => picker_group(label, &row_kit),
					PickerRow::Choice { choice, position } => {
						model_choice(s, &row_kit, picker, *choice, *position)
					},
				},
			)
			.virtual_overscan(0.75, 0.5)
	};
	let viewport = kit.scroll_bar(
		col()
			.key(MODEL_LIST)
			.role("listbox")
			.label_static("Models")
			.w_full()
			.shrink()
			.min_h(0.0)
			.max_h(365.0)
			.scroll(ScrollSpec::default())
			.child(list),
	);
	kit.elevate(
		col()
			.key("model-picker")
			.role("dialog")
			.label_static(title)
			.w_full()
			.max_w(680.0)
			.shrink()
			.min_h(0.0)
			.radius(12.0)
			.fill(kit.c.bg_base)
			.child(header)
			.children(title_picker.then(|| {
				text("Model for session titles")
					.font(UI)
					.color(kit.c.text_muted)
					.px(14.0)
					.pt(10.0)
			}))
			.child(el().w_full().h(1.0).fill(kit.c.border_muted))
			.child(viewport)
			.children((!title_picker && (no_models || all_hidden)).then(|| {
				let label = if no_models {
					"Connect a provider"
				} else {
					"Manage models"
				};
				row().w_full().px(12.0).pb(12.0).child(
					navigation::button(kit, "model-picker-settings")
						.h(36.0)
						.px(10.0)
						.label_static(label)
						.child(text(label).font(UI).color(kit.c.text_base))
						.on_press_tx(move |s: &mut State, tx| {
							s.picker = None;
							let page = if no_models {
								settings::Page::Providers
							} else {
								settings::Page::Models
							};
							settings::show(s, page, Picker::Model.trigger(), tx);
						}),
				)
			}))
			.modal_tx(true, close),
		&kit.elevation.overlay,
	)
}

fn picker_group(label: &str, kit: &Kit) -> El {
	row().w_full().h(32.0).mt(2.0).px(30.0).center_y().child(
		text(label.to_owned())
			.font(UI)
			.color(kit.c.text_muted)
			.truncate()
			.shrink()
			.min_w(0.0),
	)
}

fn model_title(model: &DesktopModel) -> String {
	if model.label.trim().is_empty() {
		model.id.clone()
	} else {
		model.label.clone()
	}
}

fn model_label(model: &DesktopModel) -> String {
	if !model.provider.trim().is_empty() {
		model.provider.clone()
	} else if !model.provider_id.trim().is_empty() {
		model.provider_id.clone()
	} else {
		"Other".to_owned()
	}
}

fn agent_mode(s: &State) -> &'static str {
	AGENT_MODES[usize::from(s.workspace.plan_active)].0
}

fn choice_panel<'a>(
	s: &State,
	kit: &Kit,
	picker: Picker,
	choices: impl ExactSizeIterator<Item = (&'a str, &'a str)>,
) -> El {
	let is_mode = picker == Picker::AgentMode;
	let (list_key, title, current) = if is_mode {
		(AGENT_LIST, "Agent mode", agent_mode(s))
	} else {
		(EFFORT_LIST, "Effort", s.workspace.effort_id.as_str())
	};
	let count = choices.len();
	let mut list = col().w_full().padding(4.0).gap(1.0);
	let active = s.picker_index.min(count.saturating_sub(1));
	for (index, (id, label)) in choices.enumerate() {
		list = list.child(
			OptionRow { picker, index, id, label, current: id == current, active: index == active }
				.build(kit, None),
		);
	}
	let mut viewport = col()
		.key(list_key)
		.role("listbox")
		.label_static(title)
		.focusable(true)
		.focus_ring(1.0, -1.0, kit.c.border_focus)
		.focus_ring_radius(7.0)
		.autofocus()
		.w_full()
		.min_h(0.0)
		.max_h(240.0)
		.shrink()
		.scroll(ScrollSpec::default())
		.on_key(move |s: &mut State, event, tx| key(s, event, tx, picker));
	if count == 0 {
		list = list.child(
			text("No effort levels available")
				.font(UI)
				.color(kit.c.text_muted)
				.wrap()
				.padding(6.0),
		);
	} else {
		viewport = viewport.active_descendant(option_key(picker, active));
	}
	kit.elevate(
		col()
			.key(if is_mode {
				"agent-mode-picker"
			} else {
				"effort-picker"
			})
			.anchored_fit(picker.trigger(), Side::Top, Align::Start, 6.0)
			.w(160.0)
			.min_h(0.0)
			.radius(8.0)
			.fill(kit.c.layer_01)
			.child(viewport.child(list))
			.modal_tx(true, close),
		&kit.elevation.floating,
	)
}

struct OptionRow<'a> {
	picker:  Picker,
	index:   usize,
	id:      &'a str,
	label:   &'a str,
	current: bool,
	active:  bool,
}

impl OptionRow<'_> {
	fn build(self, kit: &Kit, detail: Option<&str>) -> El {
		let Self { picker, index, id, label, current, active } = self;
		let id = id.to_owned();
		let mut line = row()
			.key(option_key(picker, index))
			.role("option")
			.label(label)
			.checked(current)
			.w_full()
			.h(if picker.is_model() { 32.0 } else { 28.0 })
			.radius(6.0)
			.center_y()
			.pl(if picker.is_model() { 14.0 } else { 10.0 })
			.pr(8.0)
			.gap(8.0)
			.child(
				text(label)
					.font(UI)
					.color(kit.c.text_base)
					.truncate()
					.shrink()
					.min_w(0.0)
					.a11y_hidden(),
			)
			.children(detail.map(|detail| {
				text(detail)
					.font(UI)
					.color(kit.c.text_muted)
					.truncate()
					.shrink()
					.min_w(0.0)
					.a11y_hidden()
			}))
			.child(spacer());
		if current {
			line = line.child(
				icon(&icons::CHECK, 16.0)
					.color(kit.c.icon_base)
					.a11y_hidden(),
			);
		}
		if active {
			line = line.fill(if picker.is_model() {
				kit.c.layer_01
			} else {
				kit.c.hover
			});
		}
		line
			.hover(kit.c.hover)
			.press(kit.c.pressed)
			.tab_index(-1)
			.preserve_focus_on_press(true)
			.on_press_tx(move |s: &mut State, tx| choose(s, tx, picker, id.clone()))
	}
}

#[cfg(test)]
mod tests {
	use rune::{Env, Runtime};

	use super::*;

	#[test]
	fn a_mouse_opened_choice_menu_focuses_without_lighting_a_ring() {
		let mut state = State::default();
		state.workspace.model_id = "model".to_owned();
		state.workspace.efforts = vec![
			crate::DesktopChoice { id: "low".to_owned(), label: "Low".to_owned() },
			crate::DesktopChoice { id: "high".to_owned(), label: "High".to_owned() },
		];
		state.workspace.effort_id = "low".to_owned();
		let mut rt = Runtime::new(state, super::super::view, (520.0, 660.0), Env::new(true, 1.0));
		rt.frame(0.0);
		let (x, y) = rt.find("composer-effort").expect("effort trigger");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		let list = rt
			.elements()
			.into_iter()
			.find(|element| element.key.as_deref() == Some(EFFORT_LIST))
			.expect("effort list");
		assert!(list.focused, "the menu takes focus so the arrow keys work");
		assert!(
			!list.focus_visible,
			"a pointer-opened menu shows its row highlight, not a focus ring"
		);
	}

	#[test]
	fn composer_picker_groups_visible_models_and_keeps_selection_when_unstarring() {
		let model = |id: &str| DesktopModel {
			id: format!("p/{id}"),
			label: id.to_owned(),
			provider: "Provider".to_owned(),
			provider_id: "p".to_owned(),
			..DesktopModel::default()
		};
		let mut state = State::default();
		state.workspace.models = vec![
			DesktopModel { recent_rank: Some(1), ..model("earlier") },
			DesktopModel { favorite: true, free: true, ..model("favorite") },
			DesktopModel {
				hidden: true,
				favorite: true,
				recent_rank: Some(0),
				free: true,
				..model("hidden")
			},
			DesktopModel { recent_rank: Some(0), ..model("latest") },
			DesktopModel { free: true, ..model("zero-cost") },
		];
		state.workspace.model_id = "p/earlier".to_owned();
		let mut rt = Runtime::new(state, super::super::view, (520.0, 660.0), Env::new(true, 1.0));
		rt.poll = Some(super::super::apply_window_requests);
		rt.frame(0.0);
		rt.update(|s, tx| open(s, Picker::Model, tx));
		rt.frame(0.0);

		for group in ["favorites", "recent", "free"] {
			assert!(
				rt.find(&group_key(&format!("special:{group}"))).is_some(),
				"visible {group} section"
			);
		}
		let (_, latest_y) = rt
			.find("model-picker-option-p/latest")
			.expect("latest model");
		let (_, earlier_y) = rt
			.find("model-picker-option-p/earlier")
			.expect("earlier model");
		assert!(latest_y < earlier_y, "recent models are ordered newest first");
		assert!(rt.find("model-picker-option-p/hidden").is_none());
		assert_eq!(
			rt.elements()
				.iter()
				.filter(|element| element.key.as_deref() == Some("model-picker-option-p/favorite"))
				.count(),
			1,
			"favoriting a free model does not duplicate it"
		);

		let (x, y) = rt
			.find("model-favorite-p/favorite")
			.expect("favorite button");
		rt.pointer_down(x, y);
		rt.pointer_up(x, y);
		rt.frame(0.0);
		rt.update(|s, _| {
			let mut next = s.workspace.clone();
			next.models[1].favorite = false;
			s.apply(crate::Command::Workspace(Box::new(next)));
			assert_eq!(active_model(s), Some("p/favorite"));
			assert_eq!(s.workspace.model_id, "p/earlier");
		});
		rt.frame(0.0);
		assert!(rt.find("model-picker-group-special:favorites").is_none());
		assert!(rt.find("model-picker-option-p/favorite").is_some());
	}
}
