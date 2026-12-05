//! N-API entry for the in-process Rune desktop window.
//!
//! The Bun main thread builds and runs a Rune `App`; the agent runs on a Bun
//! Worker in the same process and talks to it through the frame-safe
//! `AppHandle` queue in this file. User gestures call back into the worker
//! through an N-API thread-safe function. There is no transport between them.

use std::{
	cell::RefCell,
	collections::HashMap,
	io::Cursor,
	sync::{
		Arc, LazyLock, Mutex,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
	time::{Duration, SystemTime, UNIX_EPOCH},
};

use napi::{bindgen_prelude::Uint8Array, threadsafe_function::ThreadsafeFunction};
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
	pub session_id:   String,
	pub label:        String,
	pub group:        String,
	pub project_path: String,
	pub pinned:       bool,
	pub archived:     bool,
}

#[napi(object)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopModel {
	pub id:          String,
	pub label:       String,
	pub provider:    String,
	pub provider_id: String,
	pub hidden:      bool,
	pub favorite:    bool,
	pub free:        bool,
	pub recent_rank: Option<u32>,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopProvider {
	pub id:             String,
	pub label:          String,
	pub connected:      bool,
	pub enabled:        bool,
	pub can_set_key:    bool,
	pub has_stored_key: bool,
	pub source:         String,
	pub notice:         String,
	pub login_methods:  Vec<DesktopChoice>,
	pub accounts:       Vec<DesktopProviderAccount>,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopProviderAccount {
	pub id:      String,
	pub label:   String,
	pub detail:  String,
	pub active:  bool,
	pub can_use: bool,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopProviderPrompt {
	pub id:          String,
	pub label:       String,
	pub placeholder: String,
	pub allow_empty: bool,
	pub secret:      bool,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopProviderLogin {
	pub id:           String,
	pub provider_id:  String,
	pub title:        String,
	pub message:      String,
	pub url:          String,
	pub instructions: String,
	pub prompt:       Option<DesktopProviderPrompt>,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopPaneEntry {
	pub path:   String,
	pub label:  String,
	pub kind:   String,
	pub status: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopPane {
	pub request_id:     String,
	pub kind:           String,
	pub path:           String,
	pub entries:        Vec<DesktopPaneEntry>,
	pub text:           String,
	pub error:          String,
	pub truncated:      bool,
	pub diff_prefix:    Option<String>,
	pub diff_untracked: Option<bool>,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopTerminal {
	pub id:         String,
	pub state:      String,
	pub lines:      Vec<String>,
	pub status:     String,
	pub cursor_row: Option<u32>,
	pub cursor_col: Option<u32>,
	pub selected:   Option<String>,
	pub shells:     Option<Vec<DesktopTerminalTab>>,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopTerminalTab {
	pub id:    String,
	pub label: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopContextUsage {
	pub used:  Option<u32>,
	pub limit: Option<u32>,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopContextMessage {
	pub id:   String,
	pub role: String,
	pub time: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopContextPage {
	pub request_id:  String,
	pub fields:      Vec<DesktopAnswer>,
	pub messages:    Vec<DesktopContextMessage>,
	pub next_cursor: String,
	pub reset:       bool,
	pub error:       String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopContextBody {
	pub request_id: String,
	pub id:         String,
	pub text:       String,
	pub error:      String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopExtensionItem {
	pub id:         String,
	pub label:      String,
	pub kind:       String,
	pub detail:     String,
	pub path:       String,
	pub state:      String,
	pub enabled:    Option<bool>,
	pub toggleable: bool,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopExtensions {
	pub request_id:  String,
	pub rows:        Vec<DesktopExtensionItem>,
	pub config_path: String,
	pub error:       String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopBrowserTab {
	pub id:    String,
	pub title: String,
	pub url:   String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopBrowser {
	pub state:           String,
	pub error:           String,
	pub tabs:            Vec<DesktopBrowserTab>,
	pub active_id:       String,
	pub recent:          Vec<DesktopBrowserTab>,
	pub loading:         bool,
	pub can_back:        bool,
	pub can_forward:     bool,
	pub tool_enabled:    bool,
	pub open_links:      bool,
	pub agent_reference: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopPairing {
	pub state:   String,
	pub access:  String,
	pub title:   String,
	pub link:    String,
	pub qr:      Vec<String>,
	pub device:  String,
	pub message: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopWorktreeEntry {
	pub path:       String,
	pub branch:     String,
	pub detail:     String,
	pub current:    bool,
	pub can_remove: bool,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopWorktrees {
	pub state:      String,
	pub message:    String,
	pub root:       String,
	pub can_create: bool,
	pub entries:    Vec<DesktopWorktreeEntry>,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopServerUnit {
	pub id:     String,
	pub label:  String,
	pub kind:   String,
	pub state:  String,
	pub detail: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopServer {
	pub state:    String,
	pub message:  String,
	pub endpoint: String,
	pub pid:      Option<u32>,
	pub units:    Vec<DesktopServerUnit>,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopPreferences {
	pub color_scheme:       String,
	pub tab_layout:         String,
	pub steering_mode:      String,
	pub title_generator:    String,
	pub title_model_id:     String,
	pub default_model_id:   String,
	pub follow_up_behavior: String,
	pub keep_panel_open:    bool,
	pub zoom_percent:       u32,
	pub notifications:      bool,
	pub default_worktree:   bool,
	pub pinch_to_zoom:      bool,
	pub wrap_code:          bool,
	pub question_submit:    String,
}

/// One chat open in the window. The coordinator publishes every ready tab so
/// the native strip and session lists can switch between live conversations.
#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopTab {
	pub id:           String,
	pub session_id:   String,
	pub session_file: String,
	pub title:        String,
	pub project_path: String,
	pub remote_alias: Option<String>,
	pub busy:         bool,
	pub waiting:      bool,
	pub unread:       bool,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopSessionSource {
	pub alias:   String,
	pub project: String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopSessionMatch {
	pub key:    String,
	pub title:  String,
	pub detail: String,
	pub server: String,
}

#[napi(object)]
#[derive(Debug, Default)]
pub struct DesktopSessionSearch {
	pub request_id: String,
	pub matches:    Vec<DesktopSessionMatch>,
	pub pending:    bool,
	pub notice:     String,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopAutomationTarget {
	pub key:        String,
	pub session_id: String,
	pub title:      String,
	pub project:    String,
	pub live:       bool,
	pub open:       bool,
}

#[napi(object)]
#[derive(Debug, Default)]
pub struct DesktopAutomationRow {
	pub key:         String,
	pub session_id:  String,
	pub title:       String,
	pub project:     String,
	pub live:        bool,
	pub open:        bool,
	pub id:          String,
	pub text:        String,
	pub due:         String,
	pub paused:      bool,
	pub background:  bool,
	pub cadence:     String,
	pub last_run:    String,
	pub status:      String,
	pub detail:      String,
	pub event_state: Option<String>,
}

#[napi(object)]
#[derive(Debug, Default)]
pub struct DesktopAutomationsDashboard {
	pub rows:        Vec<DesktopAutomationRow>,
	pub targets:     Vec<DesktopAutomationTarget>,
	pub loading:     bool,
	pub request_id:  String,
	pub message:     String,
	pub error:       bool,
	pub event_names: Option<Vec<String>>,
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopWorkspace {
	/// The coordinator's live tab id. Optional for tests and the first boot
	/// snapshot; when present, a changed id means the window switched chats.
	pub tab_id:            Option<String>,
	pub remote:            Option<DesktopSessionSource>,
	pub session_servers:   Option<Vec<String>>,
	pub title:             String,
	pub project_name:      String,
	pub project_path:      String,
	pub branch:            String,
	pub active_session_id: String,
	pub session_id:        String,
	pub model_id:          String,
	pub model_label:       String,
	pub model_provider:    String,
	pub effort_id:         String,
	pub plan_available:    bool,
	pub plan_active:       bool,
	pub start_on_home:     bool,
	pub session_switched:  bool,
	pub efforts:           Vec<DesktopChoice>,
	pub sessions:          Vec<DesktopSession>,
	pub models:            Vec<DesktopModel>,
	pub projects:          Vec<DesktopProject>,
	pub preferences:       DesktopPreferences,
	pub opened_project:    String,
	pub projects_loading:  bool,
	pub providers:         Vec<DesktopProvider>,
	pub version:           String,
}

/// One rendered workspace row: a user prompt, assistant text, tool call,
/// tool result, notice or error.
#[napi(object)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopRow {
	pub kind:    String,
	pub label:   String,
	pub text:    String,
	pub id:      Option<String>,
	pub summary: Option<String>,
}

#[napi(object)]
#[derive(Debug)]
pub struct DesktopChatPreview {
	pub session_id: String,
	pub title:      String,
	pub project:    String,
	pub rows:       Vec<DesktopRow>,
}

#[napi(object)]
pub struct DesktopActiveChat {
	pub workspace: DesktopWorkspace,
	pub rows:      Vec<DesktopRow>,
	pub busy:      bool,
	pub status:    String,
	pub usage:     DesktopContextUsage,
	pub dialog:    Option<DesktopDialog>,
	pub terminal:  Option<DesktopTerminal>,
}

#[napi(object)]
pub struct DesktopPromptHistory {
	pub request_id: Option<String>,
	pub prompts:    Vec<DesktopChoice>,
}

#[napi(object)]
#[derive(Default)]
pub struct DesktopSideQuestionTurn {
	pub question: String,
	pub answer:   String,
	pub status:   String,
	pub error:    Option<String>,
}

#[napi(object)]
#[derive(Default)]
pub struct DesktopSideQuestionTopic {
	pub id:    String,
	pub title: String,
	pub turns: Vec<DesktopSideQuestionTurn>,
}

#[napi(object)]
#[derive(Default)]
pub struct DesktopSideQuestionUpdate {
	pub kind:     String,
	pub topics:   Option<Vec<DesktopSideQuestionTopic>>,
	pub topic:    Option<DesktopSideQuestionTopic>,
	pub topic_id: Option<String>,
	pub text:     Option<String>,
	pub error:    Option<String>,
}

/// One form field or a read-only Markdown preview for a plan review.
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
/// action is the requested project; a `resume` carries the saved session path,
/// `select-tab` and `close-tab` carry a live tab id.
#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct DesktopAction {
	pub kind:    String,
	pub value:   String,
	pub answers: Vec<DesktopAnswer>,
	/// The chat that raised the gesture. A worker that switches tabs while
	/// settling a gesture still knows where the user was looking.
	pub tab_id:  Option<String>,
}

type ActionFn = ThreadsafeFunction<DesktopAction, (), DesktopAction>;
pub(crate) type Emitter = Arc<Mutex<Option<Arc<ActionFn>>>>;

/// The shared half of one window: the running app's thread-safe handle, the
/// callback into the agent worker, and liveness for the watchdog.
struct Slot {
	handle:           Mutex<Option<rune::AppHandle<State>>>,
	/// The detached Settings window's handle: it receives settings publications
	/// only, never transcript rows or browser frames.
	settings:         Mutex<Option<rune::AppHandle<State>>>,
	/// Updates that arrived before the app existed; replayed once its handle is
	/// published.
	pending:          Mutex<Vec<Command>>,
	settings_pending: Mutex<Vec<Command>>,
	browser_frame:    Arc<Mutex<Option<BrowserFrame>>>,
	emitter:          Emitter,
	last_beat:        AtomicU64,
	closed:           AtomicBool,
	stalled:          AtomicBool,
}

static SLOTS: LazyLock<Mutex<HashMap<String, Arc<Slot>>>> =
	LazyLock::new(|| Mutex::new(HashMap::new()));

fn slot(token: &str) -> Arc<Slot> {
	let mut slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
	Arc::clone(slots.entry(token.to_owned()).or_insert_with(|| {
		Arc::new(Slot {
			handle:           Mutex::new(None),
			settings:         Mutex::new(None),
			pending:          Mutex::new(Vec::new()),
			settings_pending: Mutex::new(Vec::new()),
			browser_frame:    Arc::default(),
			emitter:          Arc::new(Mutex::new(None)),
			last_beat:        AtomicU64::new(now_ms()),
			closed:           AtomicBool::new(false),
			stalled:          AtomicBool::new(false),
		})
	}))
}

fn now_ms() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

struct BrowserFrame {
	tab:    String,
	width:  u32,
	height: u32,
	pixels: Vec<u8>,
}

impl BrowserFrame {
	fn decode(tab: String, jpeg: &[u8]) -> Option<Self> {
		if jpeg.len() > 2 * 1024 * 1024 {
			return None;
		}
		let mut reader = image::ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg);
		let mut limits = image::Limits::default();
		limits.max_image_width = Some(2048);
		limits.max_image_height = Some(2048);
		limits.max_alloc = Some(32 * 1024 * 1024);
		reader.limits(limits);
		let image = reader.decode().ok()?.into_rgba8();
		let (width, height) = image.dimensions();
		Some(Self { tab, width, height, pixels: image.into_raw() })
	}
}

/// Updates the window applies on the UI thread. Values are owned so a worker
/// can queue them without borrowing its own state.
enum Command {
	Workspace(Box<DesktopWorkspace>),
	ActiveChat(Box<DesktopActiveChat>),
	Tabs(Vec<DesktopTab>, Vec<DesktopTab>),
	Rows(Vec<DesktopRow>),
	Row(u32, DesktopRow),
	PromptHistory(DesktopPromptHistory),
	SideQuestions(String, Box<DesktopSideQuestionUpdate>),
	RevealPrompt(String),
	Busy(bool),
	ChatPreview(Box<DesktopChatPreview>),
	Switching(bool),
	ResumePending,
	ProjectOpenError(String),
	SettingsStatus(String, Option<String>),
	ProviderLogin(Option<Box<DesktopProviderLogin>>),
	SessionStatus(String),
	SendResult(String, String),
	Pane(Box<DesktopPane>),
	Terminal(Box<DesktopTerminal>),
	ContextUsage(DesktopContextUsage),
	ContextPage(Box<DesktopContextPage>),
	ContextBody(Box<DesktopContextBody>),
	Extensions(Box<DesktopExtensions>),
	Browser(Box<DesktopBrowser>),
	Pairing(Box<DesktopPairing>),
	Worktrees(Box<DesktopWorktrees>),
	Server(Box<DesktopServer>),
	Automations(Box<DesktopAutomationsDashboard>),
	SessionSearch(Box<DesktopSessionSearch>),
	TurnFinished(bool),
	Dialog(Option<DesktopDialog>),
	Status(String),
	RequestClose,
	Close,
}

/// The subset of worker publications the detached Settings window mirrors.
/// Transcript rows, tabs, browser frames, terminal output, palettes and dialogs
/// stay with the chat window.
fn settings_command(command: &Command) -> Option<Command> {
	match command {
		Command::Workspace(workspace) => Some(Command::Workspace(workspace.clone())),
		Command::ActiveChat(chat) => Some(Command::Workspace(Box::new(chat.workspace.clone()))),
		Command::SettingsStatus(message, section) => {
			Some(Command::SettingsStatus(message.clone(), section.clone()))
		},
		Command::ProviderLogin(login) => Some(Command::ProviderLogin(login.clone())),
		Command::Extensions(menu) if view::is_settings_extensions_request(&menu.request_id) => {
			Some(Command::Extensions(menu.clone()))
		},
		Command::Pairing(pairing) => Some(Command::Pairing(pairing.clone())),
		Command::Browser(browser) => Some(Command::Browser(browser.clone())),
		Command::Worktrees(worktrees) => Some(Command::Worktrees(worktrees.clone())),
		Command::Server(server) => Some(Command::Server(server.clone())),
		Command::ProjectOpenError(message) => Some(Command::ProjectOpenError(message.clone())),
		Command::Status(message) => Some(Command::Status(message.clone())),
		_ => None,
	}
}

impl Slot {
	fn apply(&self, command: Command) {
		if let Some(forwarded) = settings_command(&command) {
			self.apply_settings(forwarded);
		}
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
				handle.update(move |state, tx| state.apply_update(command, tx));
			},
		}
	}

	/// Publish a settings subset to the detached window. Its state has no
	/// transcript, so ordinary chat deltas never reach it.
	fn apply_settings(&self, command: Command) {
		let handle = self
			.settings
			.lock()
			.unwrap_or_else(|e| e.into_inner())
			.clone();
		match handle {
			None => self
				.settings_pending
				.lock()
				.unwrap_or_else(|e| e.into_inner())
				.push(command),
			Some(handle) => handle.update(move |state, _| state.apply(command)),
		}
	}

	// Keep at most one unpainted frame. The Bun worker decodes JPEG; the
	// window moves the newest pixels into its live texture without rebuilding
	// the workbench on every frame.
	fn paint_browser(&self, frame: BrowserFrame) {
		if self.closed.load(Ordering::Acquire) {
			return;
		}
		let Some(handle) = self
			.handle
			.lock()
			.unwrap_or_else(|e| e.into_inner())
			.clone()
		else {
			return;
		};
		let schedule = self
			.browser_frame
			.lock()
			.unwrap_or_else(|e| e.into_inner())
			.replace(frame)
			.is_none();
		if schedule {
			let inbox = Arc::clone(&self.browser_frame);
			handle.update(move |state, tx| {
				let newest = inbox.lock().unwrap_or_else(|e| e.into_inner()).take();
				if let Some(frame) = newest
					&& state.apply_browser_frame(frame)
				{
					return;
				}
				tx.live_only();
			});
		}
	}

	fn publish(&self, handle: rune::AppHandle<State>, settings: rune::AppHandle<State>) {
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
		let pending = {
			let mut pending = self
				.settings_pending
				.lock()
				.unwrap_or_else(|e| e.into_inner());
			std::mem::take(&mut *pending)
		};
		for command in pending {
			settings
				.clone()
				.update(move |state, _| state.apply(command));
		}
		*self.settings.lock().unwrap_or_else(|e| e.into_inner()) = Some(settings);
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
		let settings_emitter = Arc::clone(&emitter);
		let settings_window = Arc::new(Mutex::new(None));
		let main_window = Arc::clone(&settings_window);
		let settings_spec =
			view::settings_window_spec(settings_emitter, Arc::clone(&settings_window));
		#[cfg(target_os = "linux")]
		let settings_spec = settings_spec.titlebar(rune::Titlebar::new(view::TITLEBAR_H));
		let app = rune::App::new(spec)
			.args(Vec::new())
			.on_key_capture(view::tab_shortcut)
			.init(move || {
				let mut state = State::default();
				state.emitter = emitter;
				state.status = "Starting…".to_owned();
				if let Some(window) = main_window
					.lock()
					.unwrap_or_else(|e| e.into_inner())
					.clone()
				{
					state.set_settings_window(window);
				}
				state
			})
			.on_close_request(|state: &mut State, _| {
				state.request_close();
				rune::CloseResponse::Defer
			});
		#[cfg(target_os = "linux")]
		let app = app.titlebar(rune::Titlebar::new(view::TITLEBAR_H));
		let mut app = app;
		let (settings_handle, window) = app.window(settings_spec);
		*settings_window.lock().unwrap_or_else(|e| e.into_inner()) = Some(window);
		slot.publish(app.handle(), settings_handle);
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
	pub fn set_active_chat(&self, chat: DesktopActiveChat) {
		slot(&self.token).apply(Command::ActiveChat(Box::new(chat)));
	}

	#[napi]
	pub fn set_tabs(&self, tabs: Vec<DesktopTab>, recently_closed: Vec<DesktopTab>) {
		slot(&self.token).apply(Command::Tabs(tabs, recently_closed));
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
	pub fn set_prompt_history(&self, history: DesktopPromptHistory) {
		slot(&self.token).apply(Command::PromptHistory(history));
	}

	#[napi]
	pub fn reveal_prompt(&self, row_id: String) {
		slot(&self.token).apply(Command::RevealPrompt(row_id));
	}

	#[napi]
	pub fn set_busy(&self, busy: bool) {
		slot(&self.token).apply(Command::Busy(busy));
	}

	#[napi]
	pub fn set_chat_preview(&self, preview: DesktopChatPreview) {
		slot(&self.token).apply(Command::ChatPreview(Box::new(preview)));
	}

	#[napi]
	pub fn set_switching(&self, switching: bool, cancelable: Option<bool>) {
		let command = if switching && cancelable == Some(true) {
			Command::ResumePending
		} else {
			Command::Switching(switching)
		};
		slot(&self.token).apply(command);
	}

	#[napi]
	pub fn set_automations_dashboard(&self, snapshot: DesktopAutomationsDashboard) {
		slot(&self.token).apply(Command::Automations(Box::new(snapshot)));
	}

	#[napi]
	pub fn set_session_search(&self, snapshot: DesktopSessionSearch) {
		slot(&self.token).apply(Command::SessionSearch(Box::new(snapshot)));
	}

	#[napi]
	pub fn set_project_open_error(&self, message: String) {
		slot(&self.token).apply(Command::ProjectOpenError(message));
	}

	#[napi]
	pub fn set_settings_status(&self, message: String, section: Option<String>) {
		slot(&self.token).apply(Command::SettingsStatus(message, section));
	}

	#[napi]
	pub fn set_provider_login(&self, login: Option<DesktopProviderLogin>) {
		slot(&self.token).apply(Command::ProviderLogin(login.map(Box::new)));
	}

	#[napi]
	pub fn set_session_status(&self, message: String) {
		slot(&self.token).apply(Command::SessionStatus(message));
	}

	#[napi]
	pub fn set_tab_send_result(&self, tab_id: String, error: String) {
		slot(&self.token).apply(Command::SendResult(tab_id, error));
	}

	#[napi]
	pub fn update_side_questions(&self, tab_id: String, update: DesktopSideQuestionUpdate) {
		slot(&self.token).apply(Command::SideQuestions(tab_id, Box::new(update)));
	}

	#[napi]
	pub fn set_pane(&self, panel: DesktopPane) {
		slot(&self.token).apply(Command::Pane(Box::new(panel)));
	}

	#[napi]
	pub fn set_terminal(&self, terminal: DesktopTerminal) {
		slot(&self.token).apply(Command::Terminal(Box::new(terminal)));
	}

	#[napi]
	pub fn set_context_usage(&self, usage: DesktopContextUsage) {
		slot(&self.token).apply(Command::ContextUsage(usage));
	}

	#[napi]
	pub fn set_context_page(&self, page: DesktopContextPage) {
		slot(&self.token).apply(Command::ContextPage(Box::new(page)));
	}

	#[napi]
	pub fn set_context_body(&self, body: DesktopContextBody) {
		slot(&self.token).apply(Command::ContextBody(Box::new(body)));
	}

	#[napi]
	pub fn set_extensions(&self, extensions: DesktopExtensions) {
		slot(&self.token).apply(Command::Extensions(Box::new(extensions)));
	}

	#[napi]
	pub fn set_browser(&self, browser: DesktopBrowser) {
		slot(&self.token).apply(Command::Browser(Box::new(browser)));
	}

	#[napi]
	pub fn set_browser_frame(&self, tab_id: String, jpeg: Uint8Array) {
		if let Some(frame) = BrowserFrame::decode(tab_id, &jpeg) {
			slot(&self.token).paint_browser(frame);
		}
	}

	#[napi]
	pub fn set_pairing(&self, pairing: DesktopPairing) {
		slot(&self.token).apply(Command::Pairing(Box::new(pairing)));
	}

	#[napi]
	pub fn set_worktrees(&self, worktrees: DesktopWorktrees) {
		slot(&self.token).apply(Command::Worktrees(Box::new(worktrees)));
	}

	#[napi]
	pub fn set_server(&self, server: DesktopServer) {
		slot(&self.token).apply(Command::Server(Box::new(server)));
	}

	#[napi]
	pub fn turn_finished(&self, notify: bool) {
		slot(&self.token).apply(Command::TurnFinished(notify));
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
}
