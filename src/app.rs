use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::render::NotePreview;
use crate::storage::{AppConfig, Storage};

#[derive(Clone, Debug)]
pub struct Note {
    pub id: String,
    pub author_pubkey: String,
    pub author_name: Option<String>,
    pub created_at: u64,
    pub content: String,
    pub mine: bool,
    pub reply_to_id: Option<String>,
    pub thread_root_id: Option<String>,
}

impl Note {
    pub fn author_label(&self) -> &str {
        self.author_name.as_deref().unwrap_or(&self.author_pubkey)
    }
}

#[derive(Clone, Debug)]
pub struct Person {
    pub pubkey: String,
    pub name: Option<String>,
}

impl Person {
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.pubkey)
    }
}

const QUIT_CONFIRMATION_WINDOW: Duration = Duration::from_secs(2);
/// Coalesces rapid timeline navigation so we issue at most one thread
/// fetch per selection that sticks for this long. The user's working
/// expectation was "microseconds"; human keypresses are milliseconds
/// apart, so 150ms is the smallest window that actually coalesces
/// j/k spam. Tune freely.
const THREAD_LOAD_DEBOUNCE: Duration = Duration::from_millis(150);
/// Number of items moved by Ctrl+B / Ctrl+G page navigation. Fixed
/// rather than tied to the rendered viewport because the App layer
/// does not know the current list height.
const PAGE_SIZE: isize = 10;

#[derive(Debug)]
pub enum AppCommand {
    LaunchNetwork(AppConfig),
    Refresh,
    Publish(String),
    SetFollowing(Vec<String>),
    LoadThread(Vec<String>),
}

#[derive(Debug)]
struct PendingThreadLoad {
    requested_at: Instant,
    selected_note_id: String,
    missing_event_ids: Vec<String>,
}

#[derive(Debug)]
pub enum NetworkEvent {
    Status(String),
    Identity {
        public_key: String,
    },
    Notes(Vec<Note>),
    People {
        following: Vec<Person>,
        followers: Vec<Person>,
    },
    Note(Note),
    Published,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Onboarding,
    ImportKey,
    BackupKey,
    Timeline,
    Compose,
    People,
    AddFollowing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeopleTab {
    Following,
    Followers,
}

#[derive(Debug, Default, Clone)]
pub struct Editor {
    lines: Vec<String>,
    row: usize,
    col: usize,
}

impl Editor {
    pub fn with_text(text: &str) -> Self {
        let mut editor = Self::default();
        if text.is_empty() {
            editor.lines.push(String::new());
            return editor;
        }

        editor.lines = text.lines().map(ToOwned::to_owned).collect();
        if text.ends_with('\n') {
            editor.lines.push(String::new());
        }
        if editor.lines.is_empty() {
            editor.lines.push(String::new());
        }
        editor.row = editor.lines.len().saturating_sub(1);
        editor.col = editor.lines[editor.row].len();
        editor
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.lines.push(String::new());
        self.row = 0;
        self.col = 0;
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.insert_char(c);
            }
            KeyCode::Enter => self.insert_newline(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Left => self.move_left(),
            KeyCode::Right => self.move_right(),
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Home => self.col = 0,
            KeyCode::End => self.col = self.current_line().len(),
            KeyCode::Tab => {
                self.insert_char(' ');
                self.insert_char(' ');
            }
            _ => {}
        }
    }

    fn current_line(&self) -> &String {
        &self.lines[self.row]
    }

    fn current_line_mut(&mut self) -> &mut String {
        &mut self.lines[self.row]
    }

    fn insert_char(&mut self, c: char) {
        let col = self.col;
        self.current_line_mut().insert(col, c);
        self.col += c.len_utf8();
    }

    fn insert_newline(&mut self) {
        let col = self.col;
        let remainder = self.current_line_mut().split_off(col);
        self.row += 1;
        self.col = 0;
        self.lines.insert(self.row, remainder);
    }

    fn backspace(&mut self) {
        if self.col > 0 {
            self.col -= 1;
            let col = self.col;
            self.current_line_mut().remove(col);
            return;
        }

        if self.row == 0 {
            return;
        }

        let current = self.lines.remove(self.row);
        self.row -= 1;
        self.col = self.lines[self.row].len();
        self.lines[self.row].push_str(&current);
    }

    fn move_left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.lines[self.row].len();
        }
    }

    fn move_right(&mut self) {
        if self.col < self.current_line().len() {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    fn move_up(&mut self) {
        if self.row > 0 {
            self.row -= 1;
            self.col = self.col.min(self.current_line().len());
        }
    }

    fn move_down(&mut self) {
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = self.col.min(self.current_line().len());
        }
    }
}

pub struct App {
    storage: Storage,
    config: AppConfig,
    read_ids: HashSet<String>,
    notes: Vec<Note>,
    following: Vec<Person>,
    followers: Vec<Person>,
    mode: Mode,
    selected: usize,
    selected_note_id: Option<String>,
    people_tab: PeopleTab,
    people_selected: usize,
    selected_person_pubkey: Option<String>,
    following_only: bool,
    unread_only: bool,
    help_overlay_visible: bool,
    pending_quit_at: Option<Instant>,
    pending_thread_load: Option<PendingThreadLoad>,
    last_thread_load_for: Option<String>,
    should_quit: bool,
    status: String,
    pub public_key: Option<String>,
    pub composer: Editor,
    pub import_input: String,
    pub follow_input: String,
    pub generated_nsec: Option<String>,
    pub preview: NotePreview,
}

impl App {
    pub fn load() -> Result<Self> {
        let (storage, config, read_ids) = Storage::load()?;
        let mode = if config.secret_key.is_some() {
            Mode::Timeline
        } else {
            Mode::Onboarding
        };

        Ok(Self {
            storage,
            config,
            read_ids,
            notes: Vec::new(),
            following: Vec::new(),
            followers: Vec::new(),
            mode,
            selected: 0,
            selected_note_id: None,
            people_tab: PeopleTab::Following,
            people_selected: 0,
            selected_person_pubkey: None,
            following_only: true,
            unread_only: false,
            help_overlay_visible: false,
            pending_quit_at: None,
            pending_thread_load: None,
            last_thread_load_for: None,
            should_quit: false,
            status: String::from("Ready."),
            public_key: None,
            composer: Editor::with_text(""),
            import_input: String::new(),
            follow_input: String::new(),
            generated_nsec: None,
            preview: NotePreview::new()?,
        })
    }

    pub fn has_identity(&self) -> bool {
        self.config.secret_key.is_some()
    }

    pub fn config(&self) -> AppConfig {
        self.config.clone()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn unread_only(&self) -> bool {
        self.unread_only
    }

    pub fn following_only(&self) -> bool {
        self.following_only
    }

    pub fn help_overlay_visible(&self) -> bool {
        self.help_overlay_visible
    }

    pub fn people_tab(&self) -> PeopleTab {
        self.people_tab
    }

    pub fn should_quit(&self) -> bool {
        self.should_quit
    }

    pub fn unread_count(&self) -> usize {
        self.notes.iter().filter(|note| !self.is_read(note)).count()
    }

    pub fn selected_note(&self) -> Option<&Note> {
        let visible = self.visible_indices();
        let idx = *visible.get(self.selected)?;
        self.notes.get(idx)
    }

    pub fn selected_visible_index(&self) -> Option<usize> {
        if self.visible_indices().is_empty() {
            None
        } else {
            Some(self.selected)
        }
    }

    pub fn visible_notes(&self) -> Vec<&Note> {
        self.visible_indices()
            .into_iter()
            .filter_map(|idx| self.notes.get(idx))
            .collect()
    }

    pub fn selected_note_detail(&self) -> Option<(String, String)> {
        let note = self.selected_note()?;
        let title = format!(
            "{} {}",
            if note.mine {
                "you"
            } else {
                note.author_label()
            },
            self.relative_time(note.created_at)
        );
        Some((title, self.thread_context(note)))
    }

    pub fn following(&self) -> &[Person] {
        &self.following
    }

    pub fn followers(&self) -> &[Person] {
        &self.followers
    }

    pub fn active_people(&self) -> &[Person] {
        match self.people_tab {
            PeopleTab::Following => &self.following,
            PeopleTab::Followers => &self.followers,
        }
    }

    pub fn selected_person(&self) -> Option<&Person> {
        self.active_people().get(self.people_selected)
    }

    pub fn selected_person_index(&self) -> Option<usize> {
        if self.active_people().is_empty() {
            None
        } else {
            Some(self.people_selected)
        }
    }

    pub fn is_read(&self, note: &Note) -> bool {
        self.read_ids.contains(&note.id)
    }

    pub fn handle_key_event(&mut self, key: KeyEvent) -> Option<AppCommand> {
        if self.help_overlay_visible {
            self.clear_quit_confirmation();
            return match key.code {
                KeyCode::Esc => {
                    self.help_overlay_visible = false;
                    None
                }
                _ if is_help_key(key) => None,
                _ => None,
            };
        }

        if !self.is_quit_attempt(key) {
            self.clear_quit_confirmation();
        }

        if is_help_key(key) {
            self.help_overlay_visible = true;
            return None;
        }

        match self.mode {
            Mode::Onboarding => self.handle_onboarding_key(key),
            Mode::ImportKey => self.handle_import_key(key),
            Mode::BackupKey => self.handle_backup_key(key),
            Mode::Compose => self.handle_compose_key(key),
            Mode::People => self.handle_people_key(key),
            Mode::AddFollowing => self.handle_add_following_key(key),
            Mode::Timeline => self.handle_timeline_key(key),
        }
    }

    pub fn apply_network_event(&mut self, event: NetworkEvent) {
        if self.selected_note_id.is_none() {
            self.remember_selected_note();
        }

        match event {
            NetworkEvent::Status(status) => {
                if !self.quit_confirmation_active() {
                    self.status = status;
                }
            }
            NetworkEvent::Identity { public_key } => self.public_key = Some(public_key),
            NetworkEvent::Notes(notes) => {
                for note in notes {
                    self.upsert_note(note);
                }
                self.refresh_pending_thread_load();
                if !self.quit_confirmation_active() {
                    self.status = format!(
                        "Loaded {} notes across {} relay{}.",
                        self.notes.len(),
                        self.config.relays.len(),
                        if self.config.relays.len() == 1 {
                            ""
                        } else {
                            "s"
                        }
                    );
                }
            }
            NetworkEvent::People {
                following,
                followers,
            } => {
                self.following = following;
                self.followers = followers;
                self.clamp_people_selection();
            }
            NetworkEvent::Note(note) => {
                self.upsert_note(note);
                self.refresh_pending_thread_load();
            }
            NetworkEvent::Published => {
                if !self.quit_confirmation_active() {
                    self.status = String::from("Post sent. Pulling fresh notes...");
                }
            }
            NetworkEvent::Error(error) => {
                if !self.quit_confirmation_active() {
                    self.status = format!("Error: {error}");
                }
            }
        }
        self.clamp_selection();
    }

    pub fn relative_time(&self, created_at: u64) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(created_at);
        let delta = now.saturating_sub(created_at);
        match delta {
            0..=59 => format!("{delta}s"),
            60..=3_599 => format!("{}m", delta / 60),
            3_600..=86_399 => format!("{}h", delta / 3_600),
            _ => format!("{}d", delta / 86_400),
        }
    }

    /// Shorten an author label for display.
    ///
    /// We only truncate when the value looks like a bech32 npub fallback
    /// (i.e. no human-readable display name was available). Real display
    /// names are returned untouched so the renderer can let them extend
    /// to the column width and ratatui can clip at the cell boundary.
    pub fn truncate_author(author: &str) -> String {
        if !author.starts_with("npub") {
            return author.to_owned();
        }
        let mut chars = author.chars();
        let prefix: String = chars.by_ref().take(12).collect();
        if chars.next().is_some() {
            format!("{prefix}...")
        } else {
            prefix
        }
    }

    fn handle_onboarding_key(&mut self, key: KeyEvent) -> Option<AppCommand> {
        match key.code {
            KeyCode::Char('g') => {
                if let Err(error) = self.generate_identity() {
                    self.status = format!("Error: {error}");
                }
                None
            }
            KeyCode::Char('i') => {
                self.import_input.clear();
                self.mode = Mode::ImportKey;
                self.status = String::from("Paste an nsec and press Enter.");
                None
            }
            KeyCode::Char('q') => self.request_quit(),
            _ => None,
        }
    }

    fn handle_import_key(&mut self, key: KeyEvent) -> Option<AppCommand> {
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Onboarding;
                self.status = String::from("Identity setup cancelled.");
                None
            }
            KeyCode::Enter => match self.import_identity() {
                Ok(command) => Some(command),
                Err(error) => {
                    self.status = format!("Import failed: {error}");
                    None
                }
            },
            KeyCode::Backspace => {
                self.import_input.pop();
                None
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.import_input.push(c);
                None
            }
            _ => None,
        }
    }

    fn handle_backup_key(&mut self, key: KeyEvent) -> Option<AppCommand> {
        match key.code {
            KeyCode::Enter | KeyCode::Esc => {
                self.generated_nsec = None;
                self.mode = Mode::Timeline;
                self.status = String::from("Identity created and saved.");
                Some(AppCommand::LaunchNetwork(self.config()))
            }
            _ => None,
        }
    }

    fn handle_compose_key(&mut self, key: KeyEvent) -> Option<AppCommand> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('s') {
            let text = self.composer.text();
            if text.trim().is_empty() {
                self.status = String::from("Write something before posting.");
                return None;
            }
            self.composer.clear();
            self.mode = Mode::Timeline;
            self.status = String::from("Sending note...");
            return Some(AppCommand::Publish(text));
        }

        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Timeline;
                self.status = String::from("Composer closed.");
                None
            }
            _ => {
                self.composer.handle_key(key);
                None
            }
        }
    }

    fn handle_people_key(&mut self, key: KeyEvent) -> Option<AppCommand> {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('b') => {
                    self.move_people_selection(-PAGE_SIZE);
                    return None;
                }
                KeyCode::Char('g') => {
                    self.move_people_selection(PAGE_SIZE);
                    return None;
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Esc | KeyCode::Char('u') => {
                self.mode = Mode::Timeline;
                self.status = String::from("Back to timeline.");
                None
            }
            KeyCode::Tab => {
                self.remember_selected_person();
                self.people_tab = match self.people_tab {
                    PeopleTab::Following => PeopleTab::Followers,
                    PeopleTab::Followers => PeopleTab::Following,
                };
                self.clamp_people_selection();
                None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_people_selection(1);
                None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.move_people_selection(-1);
                None
            }
            KeyCode::Char('g') => {
                self.people_selected = 0;
                self.remember_selected_person();
                None
            }
            KeyCode::Char('G') => {
                let count = self.active_people().len();
                if count > 0 {
                    self.people_selected = count - 1;
                }
                self.remember_selected_person();
                None
            }
            KeyCode::Char('a') if self.people_tab == PeopleTab::Following => {
                self.follow_input.clear();
                self.mode = Mode::AddFollowing;
                self.status = String::from("Paste an npub, hex pubkey, or nostr URI.");
                None
            }
            KeyCode::Char('d') if self.people_tab == PeopleTab::Following => {
                self.remove_selected_following()
            }
            KeyCode::Char('r') => Some(AppCommand::Refresh),
            _ => None,
        }
    }

    fn handle_add_following_key(&mut self, key: KeyEvent) -> Option<AppCommand> {
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::People;
                self.status = String::from("Follow add cancelled.");
                None
            }
            KeyCode::Enter => match self.add_following() {
                Ok(command) => Some(command),
                Err(error) => {
                    self.status = format!("Add failed: {error}");
                    None
                }
            },
            KeyCode::Backspace => {
                self.follow_input.pop();
                None
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.follow_input.push(c);
                None
            }
            _ => None,
        }
    }

    fn handle_timeline_key(&mut self, key: KeyEvent) -> Option<AppCommand> {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('b') => {
                    self.move_selection(-PAGE_SIZE);
                    return None;
                }
                KeyCode::Char('g') => {
                    self.move_selection(PAGE_SIZE);
                    return None;
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_selection(1);
                None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.move_selection(-1);
                None
            }
            KeyCode::Char('g') => {
                self.selected = 0;
                self.remember_selected_note();
                None
            }
            KeyCode::Char('G') => {
                let count = self.visible_indices().len();
                if count > 0 {
                    self.selected = count - 1;
                }
                self.remember_selected_note();
                None
            }
            KeyCode::Char('h') => {
                self.following_only = !self.following_only;
                self.clamp_selection();
                self.status = if self.following_only {
                    String::from("Filtering to followed authors.")
                } else {
                    String::from("Showing notes from everyone.")
                };
                None
            }
            KeyCode::Char('f') => {
                self.unread_only = !self.unread_only;
                self.clamp_selection();
                self.status = if self.unread_only {
                    String::from("Filtering to unread notes.")
                } else {
                    String::from("Showing all notes.")
                };
                None
            }
            KeyCode::Char('m') => {
                self.toggle_selected_read();
                None
            }
            KeyCode::Char('A') => {
                self.mark_all_visible_read();
                None
            }
            KeyCode::Char('r') => Some(AppCommand::Refresh),
            KeyCode::Char('p') => {
                self.mode = Mode::Compose;
                self.composer.clear();
                self.status = String::from("Compose a note. Ctrl+S posts it.");
                None
            }
            KeyCode::Char('u') => {
                self.mode = Mode::People;
                self.clamp_people_selection();
                self.status = String::from("People view.");
                None
            }
            _ => None,
        }
    }

    fn visible_indices(&self) -> Vec<usize> {
        self.notes
            .iter()
            .enumerate()
            .filter_map(|(idx, note)| {
                if self.following_only && !self.is_from_following(note) {
                    None
                } else if self.unread_only && self.is_read(note) {
                    None
                } else {
                    Some(idx)
                }
            })
            .collect()
    }

    fn is_from_following(&self, note: &Note) -> bool {
        note.mine
            || self
                .following
                .iter()
                .any(|person| person.pubkey == note.author_pubkey)
    }

    fn move_selection(&mut self, delta: isize) {
        let count = self.visible_indices().len();
        if count == 0 {
            self.selected = 0;
            self.selected_note_id = None;
            return;
        }

        let selected = self.selected as isize + delta;
        self.selected = selected.clamp(0, count.saturating_sub(1) as isize) as usize;
        self.remember_selected_note();
    }

    fn move_people_selection(&mut self, delta: isize) {
        let count = self.active_people().len();
        if count == 0 {
            self.people_selected = 0;
            self.selected_person_pubkey = None;
            return;
        }

        let selected = self.people_selected as isize + delta;
        self.people_selected = selected.clamp(0, count.saturating_sub(1) as isize) as usize;
        self.remember_selected_person();
    }

    fn clamp_selection(&mut self) {
        let visible = self.visible_indices();
        if visible.is_empty() {
            self.selected = 0;
            self.selected_note_id = None;
            return;
        }

        if let Some(selected_id) = self.selected_note_id.as_deref()
            && let Some(position) = visible
                .iter()
                .position(|note_index| self.notes[*note_index].id == selected_id)
        {
            self.selected = position;
            return;
        }

        if self.selected >= visible.len() {
            self.selected = visible.len() - 1;
        }

        self.selected_note_id = Some(self.notes[visible[self.selected]].id.clone());
    }

    fn remember_selected_note(&mut self) {
        self.selected_note_id = self.selected_note().map(|note| note.id.clone());
        self.refresh_pending_thread_load();
    }

    /// Recompute the missing-parent set for the currently selected note.
    /// Cheap and synchronous: navigation keys never wait on this.
    fn refresh_pending_thread_load(&mut self) {
        let Some(note) = self.selected_note() else {
            self.pending_thread_load = None;
            return;
        };

        let mut missing: Vec<String> = Vec::new();
        if let Some(reply_to) = note.reply_to_id.as_deref()
            && !self.notes.iter().any(|other| other.id == reply_to)
        {
            missing.push(reply_to.to_string());
        }
        if let Some(root) = note.thread_root_id.as_deref()
            && !self.notes.iter().any(|other| other.id == root)
            && !missing.iter().any(|id| id == root)
        {
            missing.push(root.to_string());
        }

        if missing.is_empty() {
            self.pending_thread_load = None;
            return;
        }

        let selected_id = note.id.clone();
        if self.last_thread_load_for.as_ref() == Some(&selected_id) {
            // Already dispatched a load for this exact note; don't loop.
            self.pending_thread_load = None;
            return;
        }

        self.pending_thread_load = Some(PendingThreadLoad {
            requested_at: Instant::now(),
            selected_note_id: selected_id,
            missing_event_ids: missing,
        });
    }

    /// Drain a debounced thread-load request when its window has elapsed.
    /// Called from the main loop tick; selection changes inside the
    /// debounce window simply replace the pending request, so the
    /// previously-selected thread never reaches the network.
    pub fn take_due_thread_load(&mut self) -> Option<AppCommand> {
        let due = self
            .pending_thread_load
            .as_ref()
            .is_some_and(|pending| pending.requested_at.elapsed() >= THREAD_LOAD_DEBOUNCE);
        if !due {
            return None;
        }
        let load = self.pending_thread_load.take()?;
        self.last_thread_load_for = Some(load.selected_note_id);
        Some(AppCommand::LoadThread(load.missing_event_ids))
    }

    fn clamp_people_selection(&mut self) {
        let active_len = self.active_people().len();
        if active_len == 0 {
            self.people_selected = 0;
            self.selected_person_pubkey = None;
            return;
        }

        if let Some(selected_pubkey) = self.selected_person_pubkey.as_deref()
            && let Some(position) = self
                .active_people()
                .iter()
                .position(|person| person.pubkey == selected_pubkey)
        {
            self.people_selected = position;
            return;
        }

        if self.people_selected >= active_len {
            self.people_selected = active_len - 1;
        }

        self.selected_person_pubkey = self
            .active_people()
            .get(self.people_selected)
            .map(|person| person.pubkey.clone());
    }

    fn remember_selected_person(&mut self) {
        self.selected_person_pubkey = self.selected_person().map(|person| person.pubkey.clone());
    }

    fn toggle_selected_read(&mut self) {
        let Some(note_id) = self.selected_note().map(|note| note.id.clone()) else {
            return;
        };

        if !self.read_ids.insert(note_id.clone()) {
            self.read_ids.remove(&note_id);
            self.status = String::from("Marked note as unread.");
        } else {
            self.status = String::from("Marked note as read.");
        }

        if let Err(error) = self.storage.save_read_ids(&self.read_ids) {
            self.status = format!("Failed to save read state: {error}");
        }
        self.clamp_selection();
    }

    fn mark_all_visible_read(&mut self) {
        let ids: Vec<String> = self
            .visible_notes()
            .into_iter()
            .map(|note| note.id.clone())
            .collect();
        for id in ids {
            self.read_ids.insert(id);
        }
        match self.storage.save_read_ids(&self.read_ids) {
            Ok(()) => {
                self.status = String::from("Marked visible notes as read.");
            }
            Err(error) => {
                self.status = format!("Failed to save read state: {error}");
            }
        }
        self.clamp_selection();
    }

    fn generate_identity(&mut self) -> Result<()> {
        use nostr_sdk::prelude::*;

        let keys = Keys::generate();
        let secret = keys.secret_key().to_bech32()?;
        self.config.secret_key = Some(secret.clone());
        self.storage.save_config(&self.config)?;
        self.generated_nsec = Some(secret);
        self.mode = Mode::BackupKey;
        self.status = String::from("New identity generated. Save the nsec before continuing.");
        Ok(())
    }

    fn import_identity(&mut self) -> Result<AppCommand> {
        use nostr_sdk::prelude::*;

        let candidate = self.import_input.trim();
        let keys = Keys::parse(candidate)?;
        self.config.secret_key = Some(keys.secret_key().to_bech32()?);
        self.storage.save_config(&self.config)?;
        self.import_input.clear();
        self.mode = Mode::Timeline;
        self.status = String::from("Identity imported.");
        Ok(AppCommand::LaunchNetwork(self.config()))
    }

    fn upsert_note(&mut self, note: Note) {
        if let Some(existing) = self
            .notes
            .iter_mut()
            .find(|existing| existing.id == note.id)
        {
            *existing = note;
        } else {
            self.notes.push(note);
        }
        self.notes
            .sort_by(|left, right| right.created_at.cmp(&left.created_at));
    }

    fn add_following(&mut self) -> Result<AppCommand> {
        use nostr_sdk::{PublicKey, ToBech32};

        let candidate = self.follow_input.trim();
        let public_key = PublicKey::parse(candidate)?;
        let pubkey = public_key.to_bech32()?;

        if self.following.iter().any(|person| person.pubkey == pubkey) {
            self.mode = Mode::People;
            self.follow_input.clear();
            self.status = String::from("Already following that pubkey.");
            return Ok(AppCommand::Refresh);
        }

        self.following.push(Person {
            pubkey: pubkey.clone(),
            name: None,
        });
        sort_people(&mut self.following);
        self.mode = Mode::People;
        self.follow_input.clear();
        self.people_tab = PeopleTab::Following;
        self.selected_person_pubkey = Some(pubkey.clone());
        self.clamp_people_selection();
        self.status = String::from("Updating follow list...");
        Ok(AppCommand::SetFollowing(self.current_following_pubkeys()))
    }

    fn remove_selected_following(&mut self) -> Option<AppCommand> {
        if self.people_tab != PeopleTab::Following {
            return None;
        }

        let pubkey = self.selected_person()?.pubkey.clone();
        self.following.retain(|person| person.pubkey != pubkey);
        self.selected_person_pubkey = None;
        self.clamp_people_selection();
        self.status = String::from("Updating follow list...");
        Some(AppCommand::SetFollowing(self.current_following_pubkeys()))
    }

    fn current_following_pubkeys(&self) -> Vec<String> {
        self.following
            .iter()
            .map(|person| person.pubkey.clone())
            .collect()
    }

    fn is_quit_attempt(&self, key: KeyEvent) -> bool {
        matches!(key.code, KeyCode::Char('q'))
            && matches!(self.mode, Mode::Onboarding | Mode::People | Mode::Timeline)
    }

    fn quit_confirmation_active(&self) -> bool {
        self.pending_quit_at
            .is_some_and(|pending_quit_at| pending_quit_at.elapsed() <= QUIT_CONFIRMATION_WINDOW)
    }

    fn clear_quit_confirmation(&mut self) {
        self.pending_quit_at = None;
    }

    fn request_quit(&mut self) -> Option<AppCommand> {
        if self.quit_confirmation_active() {
            self.should_quit = true;
            return None;
        }

        self.pending_quit_at = Some(Instant::now());
        self.status = String::from("Press q again to quit.");
        None
    }

    fn thread_context(&self, selected_note: &Note) -> String {
        let notes_by_id: HashMap<&str, &Note> = self
            .notes
            .iter()
            .map(|note| (note.id.as_str(), note))
            .collect();
        let thread_root_id = resolved_thread_root(selected_note, &notes_by_id);
        let thread_notes: Vec<&Note> = self
            .notes
            .iter()
            .filter(|note| resolved_thread_root(note, &notes_by_id) == thread_root_id)
            .collect();

        if thread_notes.len() <= 1 && selected_note.reply_to_id.is_none() {
            return selected_note.content.clone();
        }

        let thread_ids: HashSet<&str> = thread_notes.iter().map(|note| note.id.as_str()).collect();
        let mut children_by_parent: HashMap<&str, Vec<&Note>> = HashMap::new();
        let mut top_level = Vec::new();

        for note in thread_notes.iter().copied() {
            if let Some(parent_id) = note.reply_to_id.as_deref()
                && thread_ids.contains(parent_id)
            {
                children_by_parent.entry(parent_id).or_default().push(note);
            } else {
                top_level.push(note);
            }
        }

        top_level.sort_by(thread_note_sort_key);
        for children in children_by_parent.values_mut() {
            children.sort_by(thread_note_sort_key);
        }

        let mut lines = Vec::new();
        if !thread_ids.contains(thread_root_id) {
            lines.push(String::from("[Earlier note in thread not loaded]"));
            lines.push(String::new());
        }

        for note in top_level {
            append_thread_lines(
                self,
                &mut lines,
                note,
                &children_by_parent,
                selected_note.id.as_str(),
                0,
            );
        }

        while matches!(lines.last(), Some(line) if line.is_empty()) {
            lines.pop();
        }

        if lines.is_empty() {
            selected_note.content.clone()
        } else {
            lines.join("\n")
        }
    }
}

fn is_help_key(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('?'))
        || (matches!(key.code, KeyCode::Char('/')) && key.modifiers.contains(KeyModifiers::SHIFT))
}

fn resolved_thread_root<'a>(note: &'a Note, notes_by_id: &HashMap<&'a str, &'a Note>) -> &'a str {
    let mut visited = HashSet::new();
    resolved_thread_root_inner(note, notes_by_id, &mut visited)
}

fn resolved_thread_root_inner<'a>(
    note: &'a Note,
    notes_by_id: &HashMap<&'a str, &'a Note>,
    visited: &mut HashSet<&'a str>,
) -> &'a str {
    if !visited.insert(note.id.as_str()) {
        return note.id.as_str();
    }

    if let Some(thread_root_id) = note.thread_root_id.as_deref() {
        if let Some(root_note) = notes_by_id.get(thread_root_id) {
            return resolved_thread_root_inner(root_note, notes_by_id, visited);
        }
        return thread_root_id;
    }

    if let Some(reply_to_id) = note.reply_to_id.as_deref() {
        if let Some(parent_note) = notes_by_id.get(reply_to_id) {
            return resolved_thread_root_inner(parent_note, notes_by_id, visited);
        }
        return reply_to_id;
    }

    note.id.as_str()
}

fn thread_note_sort_key(left: &&Note, right: &&Note) -> std::cmp::Ordering {
    left.created_at
        .cmp(&right.created_at)
        .then_with(|| left.id.cmp(&right.id))
}

fn append_thread_lines(
    app: &App,
    lines: &mut Vec<String>,
    note: &Note,
    children_by_parent: &HashMap<&str, Vec<&Note>>,
    selected_note_id: &str,
    depth: usize,
) {
    let indent = "  ".repeat(depth);
    let marker = if note.id == selected_note_id {
        '>'
    } else {
        '-'
    };
    let author = if note.mine {
        "you"
    } else {
        note.author_label()
    };

    lines.push(format!(
        "{indent}{marker} {author} {}",
        app.relative_time(note.created_at)
    ));

    if note.content.is_empty() {
        lines.push(format!("{indent}  (empty note)"));
    } else {
        for content_line in note.content.lines() {
            lines.push(format!("{indent}  {content_line}"));
        }
    }
    lines.push(String::new());

    if let Some(children) = children_by_parent.get(note.id.as_str()) {
        for child in children {
            append_thread_lines(
                app,
                lines,
                child,
                children_by_parent,
                selected_note_id,
                depth + 1,
            );
        }
    }
}

fn sort_people(people: &mut [Person]) {
    people.sort_by(|left, right| {
        left.label()
            .to_ascii_lowercase()
            .cmp(&right.label().to_ascii_lowercase())
            .then_with(|| left.pubkey.cmp(&right.pubkey))
    });
}

#[cfg(test)]
mod tests {
    use super::App;

    #[test]
    fn truncate_author_shortens_npub_fallback() {
        let npub = "npub1abcdefghijklmnopqrstuvwxyz0123456789";
        assert_eq!(App::truncate_author(npub), "npub1abcdefg...");
    }

    #[test]
    fn truncate_author_leaves_display_name_intact() {
        let name = "Satoshi Nakamoto with a very long display name";
        assert_eq!(App::truncate_author(name), name);
    }

    #[test]
    fn truncate_author_returns_short_npub_unchanged() {
        // Implausibly short, but still npub-prefixed: under the 12-char
        // window so we shouldn't append the ellipsis.
        let short = "npub1abc";
        assert_eq!(App::truncate_author(short), short);
    }
}
