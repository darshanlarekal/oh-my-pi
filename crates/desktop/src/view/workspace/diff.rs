//! Line anchors for the Review pane's unified diff.
//!
//! The preview is a patch, not a file: an added line belongs to the new side,
//! a deleted line to the old side, and a context line uses the new line
//! number. Hunk ranges are authoritative, so a metadata-looking line inside
//! a hunk is still content, and a malformed row ends the hunk instead of
//! producing an anchor with a guessed side.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
	File,
	Context,
	Added,
	Removed,
}

impl Side {
	/// The side suffix shown in a drafted comment. Context lines are on both
	/// sides and need none.
	pub(super) const fn qualifier(self) -> &'static str {
		match self {
			Self::Added => " (new)",
			Self::Removed => " (old)",
			Self::File | Self::Context => "",
		}
	}
}

/// One rendered line a comment can point at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Anchor {
	pub row:     usize,
	pub path:    String,
	pub side:    Side,
	pub line:    u32,
	pub excerpt: String,
}

struct Hunk {
	old:      u32,
	new:      u32,
	old_left: u32,
	new_left: u32,
}

impl Hunk {
	fn done(&self) -> bool {
		self.old_left == 0 && self.new_left == 0
	}
}

/// Parse a working-tree patch into anchors for every hunk row whose side,
/// path and line number are known. Header, metadata, no-newline markers,
/// binary sections and malformed rows stay unanchorable.
pub(super) fn parse(text: &str, project_prefix: &str, untracked_path: Option<&str>) -> Vec<Anchor> {
	let mut anchors = Vec::new();
	let mut old_path = None;
	let mut new_path = None;
	let mut hunk: Option<Hunk> = None;
	for (row, raw) in text.split('\n').enumerate() {
		let line = raw.strip_suffix('\r').unwrap_or(raw);
		if let Some(mut state) = hunk.take()
			&& !state.done()
		{
			let mut handled = true;
			match line.as_bytes().first().copied() {
				Some(b'\\') => {},
				Some(b' ') if state.old_left > 0 && state.new_left > 0 => {
					push(&mut anchors, row, new_path.as_ref(), Side::Context, state.new, line);
					state.old = state.old.saturating_add(1);
					state.new = state.new.saturating_add(1);
					state.old_left -= 1;
					state.new_left -= 1;
				},
				Some(b'+') if state.new_left > 0 => {
					push(&mut anchors, row, new_path.as_ref(), Side::Added, state.new, line);
					state.new = state.new.saturating_add(1);
					state.new_left -= 1;
				},
				Some(b'-') if state.old_left > 0 => {
					push(&mut anchors, row, old_path.as_ref(), Side::Removed, state.old, line);
					state.old = state.old.saturating_add(1);
					state.old_left -= 1;
				},
				_ => handled = false,
			}
			if handled {
				if !state.done() {
					hunk = Some(state);
				}
				continue;
			}
		}
		// Outside a hunk, only headers can start or change line anchors.
		if line.starts_with("diff --git ") || line.starts_with("diff --cc ") {
			old_path = None;
			new_path = None;
			continue;
		}
		if let Some(rest) = line.strip_prefix("--- ") {
			old_path = header_path(rest, "a/", project_prefix);
			continue;
		}
		if let Some(rest) = line.strip_prefix("+++ ") {
			new_path = match untracked_path {
				// No-index patches may label the resolved symlink target instead of
				// the project path the user opened. They compare only that file to
				// /dev/null.
				Some(path) => Some(path.to_owned()),
				None => header_path(rest, "b/", project_prefix),
			};
			continue;
		}
		if line.starts_with("@@") {
			hunk = parse_hunk(line);
			continue;
		}
	}
	anchors
}

fn push(
	anchors: &mut Vec<Anchor>,
	row: usize,
	path: Option<&String>,
	side: Side,
	line: u32,
	rendered: &str,
) {
	let Some(path) = path else {
		return;
	};
	let excerpt = rendered.get(1..).unwrap_or("");
	anchors.push(Anchor { row, path: path.clone(), side, line, excerpt: excerpt.to_owned() });
}

fn parse_hunk(line: &str) -> Option<Hunk> {
	let rest = line.strip_prefix("@@ ")?;
	let mut parts = rest.split_whitespace();
	let (old, old_count) = parse_range(parts.next()?, '-')?;
	let (new, new_count) = parse_range(parts.next()?, '+')?;
	if parts.next()? != "@@" {
		return None;
	}
	Some(Hunk { old, new, old_left: old_count, new_left: new_count })
}

fn parse_range(token: &str, sign: char) -> Option<(u32, u32)> {
	let rest = token.strip_prefix(sign)?;
	let (start, count) = match rest.split_once(',') {
		Some((start, count)) if !count.contains(',') => (start, count),
		_ => (rest, "1"),
	};
	let start: u32 = start.parse().ok()?;
	let count: u32 = count.parse().ok()?;
	if count != 0 && (start == 0 || start.checked_add(count - 1).is_none()) {
		return None;
	}
	Some((start, count))
}

fn header_path(raw: &str, side_prefix: &str, project_prefix: &str) -> Option<String> {
	let token = if raw.starts_with('"') {
		quoted(raw)?.0
	} else {
		raw.split('\t').next()?.to_owned()
	};
	if token == "/dev/null" || token.eq_ignore_ascii_case("nul") {
		return None;
	}
	let relative = token
		.strip_prefix(side_prefix)
		.unwrap_or(&token)
		.strip_prefix(project_prefix)?;
	if relative.is_empty()
		|| relative.contains('\0')
		|| relative
			.split('/')
			.any(|part| matches!(part, "" | "." | ".."))
	{
		return None;
	}
	Some(relative.to_owned())
}

fn quoted(input: &str) -> Option<(String, usize)> {
	let bytes = input.as_bytes();
	if bytes.first() != Some(&b'"') {
		return None;
	}
	let mut out = Vec::new();
	let mut index = 1;
	while index < bytes.len() {
		match bytes[index] {
			b'"' => return Some((String::from_utf8_lossy(&out).into_owned(), index + 1)),
			b'\\' => {
				index += 1;
				let escaped = *bytes.get(index)?;
				match escaped {
					b'n' => out.push(b'\n'),
					b't' => out.push(b'\t'),
					b'r' => out.push(b'\r'),
					b'"' => out.push(b'"'),
					b'\\' => out.push(b'\\'),
					b'0'..=b'7' => {
						let mut value = 0_u16;
						for _ in 0..3 {
							let Some(digit @ b'0'..=b'7') = bytes.get(index).copied() else {
								break;
							};
							value = value * 8 + u16::from(digit - b'0');
							index += 1;
						}
						out.push(value as u8);
						continue;
					},
					other => out.push(other),
				}
			},
			byte => out.push(byte),
		}
		index += 1;
	}
	None
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_rename_hunk_anchors_the_old_and_new_sides() {
		let text = concat!(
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
		let got: Vec<_> = parse(text, "", None)
			.into_iter()
			.map(|anchor| (anchor.row, anchor.path, anchor.side, anchor.line, anchor.excerpt))
			.collect();
		assert_eq!(got, vec![
			(8, "src/new.rs".to_owned(), Side::Context, 10, "let x = 1;".to_owned()),
			(9, "src/old.rs".to_owned(), Side::Removed, 11, "old();".to_owned()),
			(10, "src/new.rs".to_owned(), Side::Added, 11, "new();".to_owned()),
			(11, "src/new.rs".to_owned(), Side::Context, 12, "tail();".to_owned()),
		]);
	}

	#[test]
	fn separate_patches_restart_their_own_line_ranges() {
		let text = concat!(
			"diff --git a/src/f.rs b/src/f.rs\n",
			"--- a/src/f.rs\n",
			"+++ b/src/f.rs\n",
			"@@ -1 +1 @@\n",
			"-one\n",
			"+ONE\n",
			"\n",
			"diff --git a/src/f.rs b/src/f.rs\n",
			"--- a/src/f.rs\n",
			"+++ b/src/f.rs\n",
			"@@ -20,3 +20,3 @@\n",
			" keep\n",
			"-old\n",
			"+new\n",
			" tail\n",
		);
		let got: Vec<_> = parse(text, "", None)
			.into_iter()
			.map(|anchor| (anchor.path, anchor.side, anchor.line))
			.collect();
		assert_eq!(got, vec![
			("src/f.rs".to_owned(), Side::Removed, 1),
			("src/f.rs".to_owned(), Side::Added, 1),
			("src/f.rs".to_owned(), Side::Context, 20),
			("src/f.rs".to_owned(), Side::Removed, 21),
			("src/f.rs".to_owned(), Side::Added, 21),
			("src/f.rs".to_owned(), Side::Context, 22),
		]);
	}

	#[test]
	fn headers_binary_sections_and_malformed_hunks_stay_unanchorable() {
		let text = concat!(
			"diff --git a/logo.png b/logo.png\n",
			"Binary files a/logo.png and b/logo.png differ\n",
			"diff --git a/src/f.rs b/src/f.rs\n",
			"--- a/src/f.rs\n",
			"+++ b/src/f.rs\n",
			"@@ -1 +1 @@\n",
			"not a unified-diff row\n",
		);
		assert!(parse(text, "", None).is_empty());
	}

	#[test]
	fn line_comments_use_project_relative_paths_and_skip_outside_paths() {
		let text = concat!(
			"diff --git a/outside.txt b/sub/release notes.txt\n",
			"--- a/outside.txt\n",
			"+++ b/sub/release notes.txt\n",
			"@@ -5 +7 @@\n",
			"-old\n",
			"+new\n",
		);
		let anchors = parse(text, "sub/", None);
		let [anchor] = anchors.as_slice() else {
			panic!("only the in-project addition is commentable")
		};
		assert_eq!((&*anchor.path, anchor.side, anchor.line), ("release notes.txt", Side::Added, 7));
	}

	#[test]
	fn untracked_preview_anchors_the_selected_path_not_the_resolved_label() {
		let text = "--- /dev/null\n+++ b/sub/actual-target.txt\n@@ -0,0 +1 @@\n+hello\n";
		let anchors = parse(text, "sub/", Some("notes\\today.txt"));
		let [anchor] = anchors.as_slice() else {
			panic!("added line expected")
		};
		assert_eq!((&*anchor.path, anchor.side, anchor.line), ("notes\\today.txt", Side::Added, 1));
	}
}
