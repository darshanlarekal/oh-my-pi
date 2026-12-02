//! N-API entry for the in-process Rune desktop window.
//!
//! The Bun main thread builds and runs a Rune `App`; the agent runs on a Bun
//! Worker in the same process and talks to it through the frame-safe
//! `AppHandle` queue in this file. User gestures call back into the worker
//! through an N-API thread-safe function. There is no transport between them.

use std::{
	cell::RefCell,
	collections::HashMap,
	sync::{
		Arc, LazyLock, Mutex,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
	time::{Duration, SystemTime, UNIX_EPOCH},
};

use napi::threadsafe_function::ThreadsafeFunction;
use napi_derive::napi;

mod view;

use view::State;

/// One selectable effort or dialog option.
#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopChoice {
	pub id:    String,
	pub label: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopProject {
	pub path:  String,
	pub label: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopSession {
	pub id:           String,
	pub label:        String,
	pub group:        String,
	pub project_path: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopModel {
	pub id:       String,
	pub label:    String,
	pub provider: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopPreferences {
	pub color_scheme:     String,
	pub tab_layout:       String,
	pub steering_mode:    String,
	pub title_generator:  String,
	pub default_model_id: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopWorkspace {
	pub title:             String,
	pub project_name:      String,
	pub project_path:      String,
	pub branch:            String,
	pub active_session_id: String,
	pub model_id:          String,
	pub model_label:       String,
	pub model_provider:    String,
	pub effort_id:         String,
	pub start_on_home:     bool,
	pub session_switched:  bool,
	pub efforts:           Vec<DesktopChoice>,
	pub sessions:          Vec<DesktopSession>,
	pub models:            Vec<DesktopModel>,
	pub projects:          Vec<DesktopProject>,
	pub preferences:       DesktopPreferences,
	pub opened_project:    String,
	pub projects_loading:  bool,
}

/// One rendered workspace row: a user prompt, assistant text, tool call,
/// tool result, notice or error.
#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopRow {
	pub kind:    String,
	pub label:   String,
	pub text:    String,
	pub id:      Option<String>,
	pub summary: Option<String>,
}

/// One form field the window renders. `kind` is `text`, `password`, `number`,
/// `select`, `multi` or `checkbox`.
#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopField {
	pub id:       String,
	pub label:    String,
	pub kind:     String,
	pub options:  Vec<DesktopChoice>,
	pub value:    String,
	pub required: bool,
}

/// A question or approval the agent is waiting on.
#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopDialog {
	pub id:     String,
	pub title:  String,
	pub fields: Vec<DesktopField>,
}

/// One submitted form value. The TypeScript side folds these into the
/// `Record<string, string>` its private binding exposes.
#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopAnswer {
	pub id:    String,
	pub value: String,
}

/// A gesture the window sends to the agent worker. The context for a `new`
/// action is the requested project; a `resume` carries the saved session path.
#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopAction {
	pub kind:    String,
	pub value:   String,
	pub answers: Vec<DesktopAnswer>,
}

type ActionFn = ThreadsafeFunction<DesktopAction, (), DesktopAction>;
pub(crate) type Emitter = Arc<Mutex<Option<Arc<ActionFn>>>>;

/// The shared half of one window: the running app's thread-safe handle, the
/// callback into the agent worker, and liveness for the watchdog.
struct Slot {
	handle:    Mutex<Option<rune::AppHandle<State>>>,
	/// Updates that arrived before the app existed; replayed once its handle is
	/// published.
	pending:   Mutex<Vec<Command>>,
	emitter:   Emitter,
	last_beat: AtomicU64,
	closed:    AtomicBool,
	stalled:   AtomicBool,
}

static SLOTS: LazyLock<Mutex<HashMap<String, Arc<Slot>>>> =
	LazyLock::new(|| Mutex::new(HashMap::new()));

fn slot(token: &str) -> Arc<Slot> {
	let mut slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
	Arc::clone(slots.entry(token.to_owned()).or_insert_with(|| {
		Arc::new(Slot {
			handle:    Mutex::new(None),
			pending:   Mutex::new(Vec::new()),
			emitter:   Arc::new(Mutex::new(None)),
			last_beat: AtomicU64::new(now_ms()),
			closed:    AtomicBool::new(false),
			stalled:   AtomicBool::new(false),
		})
	}))
}

fn now_ms() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Updates the window applies on the UI thread. Values are owned so a worker
/// can queue them without borrowing its own state.
enum Command {
	Workspace(Box<DesktopWorkspace>),
	Rows(Vec<DesktopRow>),
	Row(u32, DesktopRow),
	Busy(bool),
	Switching(bool),
	ProjectOpenError(String),
	SettingsStatus(String),
	Dialog(Option<DesktopDialog>),
	Status(String),
	RequestClose,
	Close,
}

impl Slot {
	fn apply(&self, command: Command) {
		let handle = self
			.handle
			.lock()
			.unwrap_or_else(|e| e.into_inner())
			.clone();
		match handle {
			// The window is created before its worker, but a controller can still
			// win the race during a restart; replay its snapshot once the app
			// exists.
			None => self
				.pending
				.lock()
				.unwrap_or_else(|e| e.into_inner())
				.push(command),
			Some(handle) => {
				handle.update(move |state, tx| match command {
					Command::Close => tx.quit(),
					Command::RequestClose => state.request_close(),
					other => state.apply(other),
				});
			},
		}
	}

	fn publish(&self, handle: rune::AppHandle<State>) {
		let pending = {
			let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
			std::mem::take(&mut *pending)
		};
		for command in pending {
			handle.clone().update(move |state, tx| match command {
				Command::Close => tx.quit(),
				other => state.apply(other),
			});
		}
		*self.handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
	}

	fn close(&self) {
		let handle = self
			.handle
			.lock()
			.unwrap_or_else(|e| e.into_inner())
			.clone();
		match handle {
			Some(handle) => handle.quit(),
			None => self
				.pending
				.lock()
				.unwrap_or_else(|e| e.into_inner())
				.push(Command::Close),
		}
	}

	/// Ask the worker to settle the session, then let it quit. A watchdog
	/// force-quits if the worker never answers, so a stuck agent cannot leave an
	/// unclosable window.
	fn request_close(self: &Arc<Self>) {
		let handle = self
			.handle
			.lock()
			.unwrap_or_else(|e| e.into_inner())
			.clone();
		match handle {
			Some(handle) => {
				handle.update(|state, _| state.request_close());
				let slot = Arc::clone(self);
				std::thread::Builder::new()
					.name("omp-desktop-close".into())
					.spawn(move || {
						std::thread::sleep(Duration::from_secs(5));
						if !slot.closed.load(Ordering::Acquire) {
							slot.close();
						}
					})
					.ok();
			},
			None => self
				.pending
				.lock()
				.unwrap_or_else(|e| e.into_inner())
				.push(Command::RequestClose),
		}
	}
}

thread_local! {
	/// Apps built on this thread but not yet run. Both calls happen on the Bun
	/// main thread, which is also the Rune UI thread.
	static PENDING: RefCell<HashMap<String, rune::App<State>>> = RefCell::new(HashMap::new());
}

/// The Rune window half of the bridge. Construct on the Bun main thread, then
/// call `run` with the same thread; it blocks until the window closes.
#[napi]
pub struct DesktopApp {
	token: String,
}

#[napi]
impl DesktopApp {
	#[napi(constructor)]
	pub fn new(token: String) -> napi::Result<Self> {
		let slot = slot(&token);
		let emitter = Arc::clone(&slot.emitter);
		let spec = view::spec();
		let app = rune::App::new(spec)
			.args(Vec::new())
			.init(move || {
				let mut state = State::default();
				state.emitter = emitter;
				state.status = "Starting…".to_owned();
				state
			})
			.on_close_request(|state: &mut State, _| {
				state.request_close();
				rune::CloseResponse::Defer
			});
		#[cfg(target_os = "linux")]
		let app = app.titlebar(rune::Titlebar::new(view::TITLEBAR_H));
		slot.publish(app.handle());
		PENDING.with(|pending| {
			pending.borrow_mut().insert(token.clone(), app);
		});
		Ok(Self { token })
	}

	/// Run the event loop on the calling (main) thread until the window closes.
	#[napi]
	pub fn run(&self) -> napi::Result<()> {
		let app = PENDING
			.with(|pending| pending.borrow_mut().remove(&self.token))
			.ok_or_else(|| napi::Error::from_reason("desktop window was already run"))?;
		let slot = slot(&self.token);
		let watchdog = {
			let slot = Arc::clone(&slot);
			std::thread::Builder::new()
				.name("omp-desktop-watchdog".into())
				.spawn(move || {
					while !slot.closed.load(Ordering::Acquire) {
						std::thread::sleep(Duration::from_secs(1));
						if slot.stalled.load(Ordering::Acquire) {
							continue;
						}
						let beat = slot.last_beat.load(Ordering::Acquire);
						if now_ms().saturating_sub(beat) > 6_000 {
							slot.stalled.store(true, Ordering::Release);
							slot.apply(Command::Status("The agent stopped responding.".into()));
						}
					}
				})
				.ok()
		};
		// A smoke/test launch can bound itself; the window still exits through
		// the same quit path a user's Close uses.
		if let Ok(ms) = std::env::var("OMP_DESKTOP_EXIT_AFTER_MS")
			&& let Ok(ms) = ms.parse::<u64>()
		{
			let slot = Arc::clone(&slot);
			std::thread::Builder::new()
				.name("omp-desktop-exit-timer".into())
				.spawn(move || {
					std::thread::sleep(Duration::from_millis(ms));
					slot.request_close();
				})
				.ok();
		}
		let result = app.try_run();
		slot.closed.store(true, Ordering::Release);
		drop(watchdog);
		result.map_err(napi::Error::from_reason)
	}

	/// Close the window, ending `run` on the main thread.
	#[napi]
	pub fn close(&self) {
		slot(&self.token).close();
	}
}

/// The agent half of the bridge. Construct on the Bun Worker with the token the
/// main thread gave the window and the callback that receives user gestures.
#[napi]
pub struct DesktopController {
	token: String,
}

#[napi]
impl DesktopController {
	#[napi(constructor)]
	pub fn new(token: String, on_action: ActionFn) -> napi::Result<Self> {
		let slot = slot(&token);
		*slot.emitter.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(on_action));
		slot.last_beat.store(now_ms(), Ordering::Release);
		Ok(Self { token })
	}

	#[napi]
	pub fn set_workspace(&self, workspace: DesktopWorkspace) {
		slot(&self.token).apply(Command::Workspace(Box::new(workspace)));
	}

	#[napi]
	pub fn set_rows(&self, rows: Vec<DesktopRow>) {
		slot(&self.token).apply(Command::Rows(rows));
	}

	#[napi]
	pub fn set_row(&self, index: u32, row: DesktopRow) {
		slot(&self.token).apply(Command::Row(index, row));
	}

	#[napi]
	pub fn set_busy(&self, busy: bool) {
		slot(&self.token).apply(Command::Busy(busy));
	}

	#[napi]
	pub fn set_switching(&self, switching: bool) {
		slot(&self.token).apply(Command::Switching(switching));
	}

	#[napi]
	pub fn set_project_open_error(&self, message: String) {
		slot(&self.token).apply(Command::ProjectOpenError(message));
	}

	#[napi]
	pub fn set_settings_status(&self, message: String) {
		slot(&self.token).apply(Command::SettingsStatus(message));
	}

	#[napi]
	pub fn set_dialog(&self, dialog: Option<DesktopDialog>) {
		slot(&self.token).apply(Command::Dialog(dialog));
	}

	#[napi]
	pub fn set_status(&self, status: String) {
		slot(&self.token).apply(Command::Status(status));
	}

	/// Liveness for the window watchdog while the agent does long work.
	#[napi]
	pub fn heartbeat(&self) {
		let slot = slot(&self.token);
		slot.last_beat.store(now_ms(), Ordering::Release);
		slot.stalled.store(false, Ordering::Release);
	}

	#[napi]
	pub fn close(&self) {
		slot(&self.token).close();
	}

	/// End the whole process with `code`; a failed startup closes the native
	/// window behind a worker that cannot host a session.
	#[napi]
	pub fn exit(&self, code: i32) {
		std::process::exit(code);
	}
}
