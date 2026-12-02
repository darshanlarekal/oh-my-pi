use rune::{
	Align, El, Key, KeyEvent, Mods, ScrollSpec, Side, Tx, col, el, icon, row, spacer, text,
	text_input,
};
use rune_kit::Kit;
use rune_theme_opencode::icons;

use super::{State, composer::Picker, style::UI};
use crate::DesktopModel;

const MODEL_SEARCH: &str = "model-picker-search";
const MODEL_LIST: &str = "model-picker-list";
const EFFORT_LIST: &str = "effort-picker-list";

pub(super) fn open(s: &mut State, picker: Picker, tx: &mut Tx) {
	s.picker = Some(picker);
	s.picker_query.replace_text("");
	s.picker_index = match picker {
		Picker::Model => matching_models(s)
			.iter()
			.position(|m| m.id == s.workspace.model_id),
		Picker::Effort => s
			.workspace
			.efforts
			.iter()
			.position(|e| e.id == s.workspace.effort_id),
	}
	.unwrap_or_default();
	tx.focus_when_shown(
		match picker {
			Picker::Model => MODEL_SEARCH,
			Picker::Effort => EFFORT_LIST,
		},
		true,
	);
	tx.scroll_into_view(option_key(picker, s.picker_index));
}

fn close(s: &mut State, tx: &mut Tx) {
	if let Some(picker) = s.picker.take() {
		tx.focus(picker.trigger(), tx.focus_visible());
	}
}

pub(super) fn mount(s: &State, kit: &Kit, layer: &mut Vec<El>) {
	match s.picker {
		Some(Picker::Model) => {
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
					.pt(100.0)
					.pb(16.0)
					.child(model_panel(s, kit)),
			);
		},
		Some(Picker::Effort) => layer.push(effort_panel(s, kit)),
		None => {},
	}
}

fn matching_models(s: &State) -> Vec<&DesktopModel> {
	let query = s.picker_query.text.trim().to_lowercase();
	let mut models: Vec<_> = s
		.workspace
		.models
		.iter()
		.filter(|model| {
			query.is_empty()
				|| model.label.to_lowercase().contains(&query)
				|| model.id.to_lowercase().contains(&query)
				|| model.provider.to_lowercase().contains(&query)
		})
		.collect();
	models.sort_by(|a, b| a.provider.cmp(&b.provider));
	models
}

fn option_key(picker: Picker, index: usize) -> String {
	format!("{}-option-{index}", picker.trigger())
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx, picker: Picker) -> bool {
	if event.mods != Mods::default() || !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
		return false;
	}
	let models = (picker == Picker::Model).then(|| matching_models(s));
	let count = models.as_ref().map_or(s.workspace.efforts.len(), Vec::len);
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
			let id = if let Some(models) = models {
				&models[index].id
			} else {
				&s.workspace.efforts[index].id
			};
			choose(s, tx, picker, id.clone());
		},
		_ => {},
	}
	true
}

fn choose(s: &mut State, tx: &mut Tx, picker: Picker, id: String) {
	match picker {
		Picker::Model if id != s.workspace.model_id => s.select_model(id),
		Picker::Effort if id != s.workspace.effort_id => s.emit("effort", id, Vec::new()),
		_ => {},
	}
	close(s, tx);
}

fn model_panel(s: &State, kit: &Kit) -> El {
	let models = matching_models(s);
	let active = s.picker_index.min(models.len().saturating_sub(1));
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
		.on_input_key(|s: &mut State, event, tx| key(s, event, tx, Picker::Model));
	if !models.is_empty() {
		query = query.active_descendant(option_key(Picker::Model, active));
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
	let mut list = col().w_full().padding(6.0).gap(1.0);
	let mut last_provider = None;
	for (index, model) in models.iter().enumerate() {
		let provider = model.provider.as_str();
		if last_provider != Some(provider) {
			let heading = if provider.is_empty() {
				"Other"
			} else {
				provider
			};
			list = list.child(
				row()
					.w_full()
					.h(32.0)
					.mt(if index == 0 { 2.0 } else { 8.0 })
					.px(30.0)
					.center_y()
					.child(
						text(heading)
							.font(UI)
							.color(kit.c.text_faint)
							.truncate()
							.shrink()
							.min_w(0.0),
					),
			);
			last_provider = Some(provider);
		}
		let label = if model.label.is_empty() {
			&model.id
		} else {
			&model.label
		};
		let item = OptionRow {
			picker: Picker::Model,
			index,
			id: &model.id,
			label,
			current: model.id == s.workspace.model_id,
			active: index == active,
		};
		list = list.child(item.build(kit).description(model.provider.clone()));
	}
	if models.is_empty() {
		list = list.child(
			text(if s.workspace.models.is_empty() {
				"No models available"
			} else {
				"No matching models"
			})
			.font(UI)
			.color(kit.c.text_muted)
			.px(12.0)
			.py(14.0),
		);
	}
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
			.label_static("Select model")
			.w_full()
			.max_w(680.0)
			.shrink()
			.min_h(0.0)
			.radius(12.0)
			.fill(kit.c.bg_base)
			.child(header)
			.child(el().w_full().h(1.0).fill(kit.c.border_muted))
			.child(viewport)
			.modal_tx(true, close),
		&kit.elevation.overlay,
	)
}

fn effort_panel(s: &State, kit: &Kit) -> El {
	let mut list = col().w_full().padding(4.0).gap(1.0);
	let active = s
		.picker_index
		.min(s.workspace.efforts.len().saturating_sub(1));
	for (index, effort) in s.workspace.efforts.iter().enumerate() {
		list = list.child(
			OptionRow {
				picker: Picker::Effort,
				index,
				id: &effort.id,
				label: &effort.label,
				current: effort.id == s.workspace.effort_id,
				active: index == active,
			}
			.build(kit),
		);
	}
	let mut viewport = col()
		.key(EFFORT_LIST)
		.role("listbox")
		.label_static("Effort")
		.focusable(true)
		.autofocus()
		.w_full()
		.min_h(0.0)
		.max_h(240.0)
		.shrink()
		.scroll(ScrollSpec::default())
		.on_key(|s: &mut State, event, tx| key(s, event, tx, Picker::Effort));
	if s.workspace.efforts.is_empty() {
		list = list.child(
			text("No effort levels available")
				.font(UI)
				.color(kit.c.text_muted)
				.wrap()
				.padding(6.0),
		);
	} else {
		viewport = viewport.active_descendant(option_key(Picker::Effort, active));
	}
	kit.elevate(
		col()
			.key("effort-picker")
			.anchored_fit(Picker::Effort.trigger(), Side::Top, Align::Start, 6.0)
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
	fn build(self, kit: &Kit) -> El {
		let Self { picker, index, id, label, current, active } = self;
		let id = id.to_owned();
		let mut line = row()
			.key(option_key(picker, index))
			.role("option")
			.label(label)
			.checked(current)
			.w_full()
			.h(if picker == Picker::Model { 32.0 } else { 28.0 })
			.radius(6.0)
			.center_y()
			.pl(if picker == Picker::Model { 30.0 } else { 10.0 })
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
			.child(spacer());
		if current {
			line = line.child(
				icon(&icons::CHECK, 16.0)
					.color(kit.c.icon_base)
					.a11y_hidden(),
			);
		}
		if active {
			line = line.fill(if picker == Picker::Model {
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
