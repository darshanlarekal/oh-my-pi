use rune::{Color, Direction, El, TextStyle, el, row, text};
use rune_kit::Kit;

pub(super) const UI: TextStyle = TextStyle::new(13.0, 440.0).lh(16.0).tracking(-0.04);
pub(super) const UI_MED: TextStyle = TextStyle::new(13.0, 530.0).lh(16.0).tracking(-0.04);
pub(super) const BODY: TextStyle = TextStyle::new(14.0, 440.0).lh(22.4);
pub(super) const CODE: TextStyle = TextStyle::new(13.0, 440.0).mono().lh(20.0);

pub(super) const CONTENT_W: f32 = 696.0;
pub(super) const DOCK_W: f32 = 720.0;
pub(super) const DRAFT_W: f32 = 880.0;
pub(super) const TITLEBAR_H: f32 = 44.0;

pub(super) fn surface(el: El, kit: &Kit) -> El {
	let panel = el.radius(kit.radius.xl).fill(kit.c.bg_base);
	kit.elevate(panel, &kit.elevation.raised).clip_soft(0.0)
}

pub(super) fn composer_fill(kit: &Kit) -> Color {
	if kit.dark {
		kit.c.layer_01
	} else {
		kit.c.bg_base
	}
}

pub(super) fn wordmark(kit: &Kit, available_width: f32) -> El {
	// Match the draft's wordmark box but preserve the omp terminal mark's
	// proportions.
	const MARK: [&str; 3] = ["▄▀▀▄ █▀▄▀▄ █▀▀▄", "▀▄▄▀ █ █ █ █▄▄▀", "           █"];
	const COLS: f32 = 15.0;
	const ROWS: f32 = 6.0;
	let width = (available_width - 48.0).clamp(0.0, DOCK_W) * 0.8;
	let height = width * 42.0 / 234.0;
	let pitch = (height / ROWS).floor();
	let ox = ((width - COLS * pitch) * 0.5).round();
	let oy = ((height - ROWS * pitch) * 0.5).round();
	let ink = kit.alpha(rune_theme_opencode::theme(kit.dark).color("icon-base"), 0.16);
	let mut mark = el().size(width, height).dir(Direction::Ltr).a11y_hidden();
	for (line, glyphs) in MARK.iter().enumerate() {
		for (col, glyph) in glyphs.chars().enumerate() {
			let (half, rows) = match glyph {
				'▀' => (0.0, 1.0),
				'▄' => (1.0, 1.0),
				'█' => (0.0, 2.0),
				_ => continue,
			};
			mark = mark.child(
				el()
					.absolute(ox + col as f32 * pitch, oy + (2.0 * line as f32 + half) * pitch)
					.size(pitch, rows * pitch)
					.fill(ink),
			);
		}
	}
	row().w_full().justify_center().child(mark)
}

pub(super) fn avatar(kit: &Kit, project: &str) -> El {
	const INITIAL: TextStyle = TextStyle::new(11.0, 530.0).lh(16.0);
	let theme = rune_theme_opencode::theme(kit.dark);
	let initial: String = project
		.chars()
		.next()
		.unwrap_or('?')
		.to_uppercase()
		.collect();
	el()
		.size(16.0, 16.0)
		.radius(kit.radius.sm)
		.fill(theme.color("v2-avatar-bg-gray"))
		.border(0.5, theme.color("v2-avatar-border-gray"))
		.center()
		.a11y_hidden()
		.child(
			text(initial)
				.font(INITIAL)
				.color(theme.color("v2-avatar-fg")),
		)
}
