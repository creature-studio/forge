//! Named bindings shared by dispatch, shortcut settings and key labels.
use super::*;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};
use std::collections::BTreeMap;

struct Binding {
    id: &'static str,
    name: &'static str,
    editor: bool,
    default: &'static str,
    canonical: &'static str,
}
macro_rules! binding {
    ($id:literal,$name:literal,$editor:literal,$default:literal,$canonical:literal) => {
        Binding {
            id: $id,
            name: $name,
            editor: $editor,
            default: $default,
            canonical: $canonical,
        }
    };
}
static BINDINGS: &[Binding] = &[
    binding!("edit", "Edit file", false, "Ctrl+e", "e"),
    binding!("open_file", "Open file in Files", false, "o", "o"),
    binding!("settings", "Settings", false, "F9", "F9"),
    binding!("find_file", "Find file", false, "Ctrl+p", "Ctrl+p"),
    binding!("find_content", "Search contents", false, "Ctrl+f", "Ctrl+f"),
    binding!(
        "commands_vscode",
        "Command palette (VS Code)",
        false,
        "Ctrl+Shift+p",
        "Ctrl+k"
    ),
    binding!(
        "commands_alt",
        "Command palette (alternative)",
        false,
        "Ctrl+k",
        "Ctrl+k"
    ),
    binding!("refresh", "Refresh workspace", false, "Ctrl+r", "Ctrl+r"),
    binding!("files_tab", "Files tab", false, "F1", "F1"),
    binding!("git_tab", "Git tab", false, "F2", "F2"),
    binding!("focus_pane", "Switch pane", false, "Tab", "Tab"),
    binding!("shortcuts", "Shortcut settings", false, "F4", "F4"),
    binding!("open_item", "Open / expand", false, "Enter", "Enter"),
    binding!("back", "Back / cancel", false, "Esc", "Esc"),
    binding!("move_up", "Move up", false, "k", "k"),
    binding!("move_down", "Move down", false, "j", "j"),
    binding!("page_up", "Scroll up one page", false, "PageUp", "PageUp"),
    binding!(
        "page_down",
        "Scroll down one page",
        false,
        "PageDown",
        "PageDown"
    ),
    binding!("scroll_start", "Scroll to beginning", false, "Home", "Home"),
    binding!("scroll_end", "Scroll to end", false, "End", "End"),
    binding!("pan_left", "Pan code left", false, "Alt+Left", "Alt+Left"),
    binding!(
        "pan_right",
        "Pan code right",
        false,
        "Alt+Right",
        "Alt+Right"
    ),
    binding!(
        "pan_start",
        "Pan to left edge",
        false,
        "Alt+Home",
        "Alt+Home"
    ),
    binding!("pan_end", "Pan to right edge", false, "Alt+End", "Alt+End"),
    binding!(
        "move_parent",
        "Collapse / parent folder (h / Left)",
        false,
        "h",
        "h"
    ),
    binding!("move_child", "Open child", false, "l", "l"),
    binding!("preview_mode", "Markdown Preview / Code", false, "F3", "F3"),
    binding!("help", "Help", false, "F5", "F5"),
    binding!("quit", "Quit workspace", false, "Ctrl+q", "Ctrl+q"),
    binding!(
        "ctrl_c_guard",
        "Ctrl-C never exits",
        false,
        "Ctrl+c",
        "Ctrl+c"
    ),
    binding!("selection", "Toggle selection", false, "v", "v"),
    binding!("selection_all", "Select visible files", false, "Alt+v", "V"),
    binding!("commit", "Commit staged changes", false, "c", "c"),
    binding!("stage", "Stage selection / hunk", false, "Alt+a", "s"),
    binding!("unstage", "Unstage selection / hunk", false, "Alt+u", "u"),
    binding!("discard", "Revert changes", false, "x", "x"),
    binding!("diff", "View selected diff", false, "d", "d"),
    binding!("pull", "Pull repository", false, "Alt+r", "p"),
    binding!("push", "Push repository", false, "Alt+p", "P"),
    binding!("history", "Show commit history", false, "Alt+g", "G"),
    binding!(
        "line_commit",
        "Line blame / commit details",
        false,
        "F6",
        "F6"
    ),
    binding!("file_history", "File history", false, "Alt+h", "H"),
    binding!("inline_peek", "Source change peek", false, "F7", "F7"),
    binding!(
        "commit_history",
        "Commit history dialog",
        false,
        "Alt+l",
        "L"
    ),
    binding!("external_editor", "External editor", false, "Alt+e", "E"),
    binding!("filters", "File filters", false, "Alt+f", "F"),
    binding!("branches", "Branches", false, "Alt+b", "B"),
    binding!("stashes", "Stashes", false, "Alt+z", "Z"),
    binding!("sync", "Remote synchronization", false, "Alt+s", "S"),
    binding!("workspaces", "Switch workspace", false, "Alt+o", "Alt+o"),
    binding!("worktrees", "Worktrees", false, "Alt+w", "W"),
    binding!("lines", "Diff line actions", false, "Alt+i", "I"),
    binding!("previous_hunk", "Previous diff hunk", false, "Alt+n", "N"),
    // Editor chords are independent of the workspace and PTY contexts.
    binding!(
        "editor_quick_open",
        "Quick open file",
        true,
        "Ctrl+p",
        "Ctrl+p"
    ),
    binding!("editor_new", "New document", true, "Ctrl+n", "Ctrl+n"),
    binding!("editor_close", "Close document", true, "Ctrl+w", "Ctrl+w"),
    binding!("editor_find", "Find", true, "Ctrl+f", "Ctrl+f"),
    binding!(
        "editor_workspace_search",
        "Search workspace contents",
        true,
        "Ctrl+Shift+f",
        "Ctrl+Shift+f"
    ),
    binding!("editor_replace", "Replace", true, "Ctrl+r", "Ctrl+r"),
    binding!("editor_goto_line", "Go to line", true, "Ctrl+g", "Ctrl+g"),
    binding!(
        "editor_select_word",
        "Select current word",
        true,
        "Ctrl+d",
        "Ctrl+d"
    ),
    binding!("editor_find_next", "Next match", true, "F3", "F3"),
    binding!(
        "editor_find_prev",
        "Previous match",
        true,
        "Shift+F3",
        "Shift+F3"
    ),
    binding!(
        "editor_next_tab",
        "Next open document",
        true,
        "Ctrl+Tab",
        "Ctrl+Tab"
    ),
    binding!(
        "editor_prev_tab",
        "Previous open document",
        true,
        "Ctrl+Shift+Tab",
        "Ctrl+Shift+Tab"
    ),
    binding!("editor_shortcuts", "Shortcut settings", true, "F4", "F4"),
    binding!("save", "Save", true, "Ctrl+s", "Ctrl+s"),
    binding!("copy", "Copy selection / line", true, "Ctrl+c", "Ctrl+c"),
    binding!("cut", "Cut selection / line", true, "Ctrl+x", "Ctrl+x"),
    binding!("paste", "Paste", true, "Ctrl+v", "Ctrl+v"),
    binding!("select_all", "Select all", true, "Ctrl+a", "Ctrl+a"),
    binding!("undo", "Undo", true, "Ctrl+z", "Ctrl+z"),
    binding!("redo", "Redo", true, "Ctrl+y", "Ctrl+y"),
];

// These physical alternatives follow their action's primary binding. An
// explicit reassignment suppresses the defaults instead of stealing a user's
// existing custom chord. Ctrl+H is safe only after the event source has
// distinguished a legacy BS byte from the enhanced Ctrl+H report.
const EDITOR_ALIASES: &[(&str, &str, &str)] = &[
    ("editor_workspace_search", "Alt+/", "Alt+/"),
    ("editor_replace", "Ctrl+h", "Ctrl+H*"),
    ("editor_close", "Ctrl+F4", "Ctrl+F4"),
    // The common xterm Shift+F3 encoding is also a cursor-position reply.
    // Keep CPR unchanged and offer an unambiguous editor-only alternative.
    ("editor_find_prev", "Alt+p", "Alt+P"),
    ("redo", "Ctrl+Shift+z", "Ctrl+Shift+Z*"),
    ("editor_next_tab", "Ctrl+PageDown", "Ctrl+PgDn"),
    ("editor_prev_tab", "Ctrl+PageUp", "Ctrl+PgUp"),
];

const GROUPS: [&str; 5] = ["All", "Files", "Git", "Editor", "Navigation"];

fn category(b: &Binding) -> &'static str {
    if b.editor {
        return "Editor";
    }
    match b.id {
        "edit" | "find_file" | "find_content" | "external_editor" | "filters" | "selection"
        | "selection_all" | "preview_mode" | "open_file" | "inline_peek" => "Files",
        "history" | "line_commit" | "file_history" | "commit_history" | "branches" | "stashes"
        | "sync" | "worktrees" | "lines" | "commit" | "stage" | "unstage" | "discard" | "diff"
        | "pull" | "push" | "previous_hunk" => "Git",
        "files_tab" | "git_tab" | "focus_pane" | "help" | "quit" | "shortcuts" | "open_item"
        | "back" | "move_up" | "move_down" | "move_parent" | "move_child" => "Navigation",
        _ => "Navigation",
    }
}

// The keys required to escape a modal, navigate panes and exit deliberately are
// fixed; exposing them in F4 is useful, but rebinding could strand the user.
fn fixed(b: &Binding) -> bool {
    matches!(
        b.id,
        "files_tab"
            | "git_tab"
            | "focus_pane"
            | "help"
            | "quit"
            | "shortcuts"
            | "open_item"
            | "back"
            | "move_up"
            | "move_down"
            | "page_up"
            | "page_down"
            | "scroll_start"
            | "scroll_end"
            | "pan_left"
            | "pan_right"
            | "pan_start"
            | "pan_end"
            | "move_parent"
            | "move_child"
            | "preview_mode"
            | "ctrl_c_guard"
            | "settings"
            | "editor_find_next"
            | "editor_find_prev"
            | "editor_next_tab"
            | "editor_prev_tab"
            | "editor_shortcuts"
    )
}

pub(super) struct Keybindings {
    pub open: bool,
    overrides: BTreeMap<String, String>,
    query: String,
    selected: usize,
    group: usize,
    recording: bool,
    pub message: String,
    path: Option<PathBuf>,
}
impl Default for Keybindings {
    fn default() -> Self {
        #[allow(unused_mut)]
        let mut state = Self {
            open: false,
            overrides: BTreeMap::new(),
            query: String::new(),
            selected: 0,
            group: 0,
            recording: false,
            message: String::new(),
            path: None,
        };
        #[cfg(not(test))]
        {
            state.path = forge_config::user_directory().map(|p| p.join("keybindings.conf"));
            if let Some(path) = &state.path {
                match std::fs::read_to_string(path) {
                    Ok(text) => {
                        let mut loaded = BTreeMap::new();
                        let result = (|| -> Result<(), String> {
                            for line in text
                                .lines()
                                .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
                            {
                                let (id, chord) =
                                    line.split_once('=').ok_or("Invalid keybinding line")?;
                                if !BINDINGS.iter().any(|b| b.id == id.trim()) {
                                    return Err(format!("Unknown action: {id}"));
                                }
                                parse(chord.trim())
                                    .ok_or_else(|| format!("Invalid shortcut: {chord}"))?;
                                loaded.insert(id.trim().into(), chord.trim().into());
                            }
                            validate(&loaded)?;
                            Ok(())
                        })();
                        match result {
                            Ok(()) => state.overrides = loaded,
                            Err(e) => state.message = format!("Bindings not loaded: {e}"),
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => state.message = format!("Bindings not loaded: {e}"),
                }
            }
        }
        state
    }
}
fn parse(chord: &str) -> Option<KeyEvent> {
    let mut mods = KeyModifiers::NONE;
    let mut tail = chord;
    loop {
        if let Some(rest) = tail.strip_prefix("Ctrl+") {
            mods |= KeyModifiers::CONTROL;
            tail = rest;
        } else if let Some(rest) = tail.strip_prefix("Alt+") {
            mods |= KeyModifiers::ALT;
            tail = rest;
        } else if let Some(rest) = tail.strip_prefix("Shift+") {
            mods |= KeyModifiers::SHIFT;
            tail = rest;
        } else {
            break;
        }
    }
    let code = if tail.starts_with('F') && tail.len() > 1 {
        KeyCode::F(tail[1..].parse().ok()?)
    } else if tail == "Tab" {
        KeyCode::Tab
    } else if tail == "Enter" {
        KeyCode::Enter
    } else if tail == "Esc" {
        KeyCode::Esc
    } else if tail == "Left" {
        KeyCode::Left
    } else if tail == "Right" {
        KeyCode::Right
    } else if tail == "PageUp" {
        KeyCode::PageUp
    } else if tail == "PageDown" {
        KeyCode::PageDown
    } else if tail == "Home" {
        KeyCode::Home
    } else if tail == "End" {
        KeyCode::End
    } else {
        let mut chars = tail.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        KeyCode::Char(c)
    };
    Some(KeyEvent::new(code, mods))
}
fn same(a: KeyEvent, b: KeyEvent) -> bool {
    let normalized = |mut k: KeyEvent| {
        if k.code == KeyCode::BackTab {
            k.code = KeyCode::Tab;
            k.modifiers.insert(KeyModifiers::SHIFT);
        }
        if let KeyCode::Char(c) = k.code {
            if c.is_ascii_uppercase()
                && k.modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                // Terminals disagree whether modified uppercase letters carry
                // uppercase char codes (e.g. Ctrl+Shift+P or CapsLock Ctrl+R).
                k.code = KeyCode::Char(c.to_ascii_lowercase());
            } else if c.is_ascii_uppercase() || c.is_ascii_punctuation() {
                k.modifiers.remove(KeyModifiers::SHIFT);
            }
        }
        (k.code, k.modifiers)
    };
    normalized(a) == normalized(b)
}
fn chord(k: KeyEvent) -> Option<String> {
    let key = match k.code {
        KeyCode::Char(c)
            if k.modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            c.to_ascii_lowercase().to_string()
        }
        KeyCode::Char(c) => c.to_string(),
        KeyCode::F(n) => format!("F{n}"),
        KeyCode::Left => "Left".into(),
        KeyCode::Right => "Right".into(),
        KeyCode::PageUp => "PageUp".into(),
        KeyCode::PageDown => "PageDown".into(),
        KeyCode::Home => "Home".into(),
        KeyCode::End => "End".into(),
        _ => return None,
    };
    let mut out = String::new();
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        out.push_str("Ctrl+");
    }
    if k.modifiers.contains(KeyModifiers::ALT) {
        out.push_str("Alt+");
    }
    if k.modifiers.contains(KeyModifiers::SHIFT)
        && (k
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            || !matches!(k.code,KeyCode::Char(c) if c.is_ascii_uppercase() || c.is_ascii_punctuation()))
    {
        out.push_str("Shift+");
    }
    out.push_str(&key);
    Some(out)
}
fn effective<'a>(b: &Binding, map: &'a BTreeMap<String, String>) -> &'a str {
    map.get(b.id).map(String::as_str).unwrap_or(b.default)
}
fn allowed(k: KeyEvent) -> bool {
    match k.code {
        KeyCode::F(n) => (5..=12).contains(&n),
        KeyCode::Char(c) => {
            (k.modifiers.contains(KeyModifiers::CONTROL) || k.modifiers.contains(KeyModifiers::ALT))
                && !matches!(c.to_ascii_lowercase(), 'q' | 'i' | 'm' | 'h' | 'j' | '[')
                && c != ' '
        }
        _ => false,
    }
}
// New defaults preserve older explicit assignments to those chords.
fn shadowed_alias(b: &Binding, map: &BTreeMap<String, String>) -> bool {
    matches!(
        b.id,
        "commands_alt"
            | "commands_vscode"
            | "line_commit"
            | "inline_peek"
            | "refresh"
            | "editor_quick_open"
            | "editor_new"
            | "editor_close"
            | "editor_find"
            | "editor_replace"
            | "editor_goto_line"
            | "editor_select_word"
            | "editor_workspace_search"
    ) && !map.contains_key(b.id)
        && BINDINGS.iter().any(|other| {
            other.id != b.id
                && other.editor == b.editor
                && map.contains_key(other.id)
                && same(
                    parse(effective(other, map)).expect("validated chord"),
                    parse(b.default).unwrap(),
                )
        })
}

fn editor_alias_active(id: &str, physical: &str, map: &BTreeMap<String, String>) -> bool {
    let owner = BINDINGS
        .iter()
        .find(|b| b.id == id)
        .expect("editor alias owner");
    if shadowed_alias(owner, map) || effective(owner, map) != owner.default {
        return false;
    }
    let key = parse(physical).expect("editor alias chord");
    !BINDINGS.iter().any(|b| {
        b.editor
            && b.id != id
            && !shadowed_alias(b, map)
            && same(key, parse(effective(b, map)).unwrap())
    })
}

fn validate(map: &BTreeMap<String, String>) -> Result<(), String> {
    for (i, b) in BINDINGS.iter().enumerate() {
        let key = parse(effective(b, map)).ok_or("Invalid shortcut")?;
        if map.contains_key(b.id) && effective(b, map) != b.default {
            if fixed(b) {
                return Err(format!("{} is a fixed navigation shortcut", b.name));
            }
            if !allowed(key) || same(key, parse("Ctrl+c").unwrap()) {
                return Err(
                    "Use Ctrl/Alt + letter or F6–F12; Ctrl-C, navigation, Esc and F4/F5 are reserved"
                        .into(),
                );
            }
        }
        for other in &BINDINGS[..i] {
            if b.editor == other.editor && same(key, parse(effective(other, map)).unwrap()) {
                if shadowed_alias(b, map) || shadowed_alias(other, map) {
                    continue;
                }
                return Err(format!("Already bound to {}", other.name));
            }
        }
    }
    Ok(())
}
impl Keybindings {
    pub fn recording(&self) -> bool {
        self.recording
    }

    // Host events such as F8/F9 otherwise bypass editor dispatch. Preserve
    // the user's existing explicit editor reassignment without grabbing PTY
    // chords in other contexts.
    pub(super) fn explicit_editor_binding(&self, key: KeyEvent) -> bool {
        BINDINGS.iter().any(|b| {
            b.editor
                && self.overrides.contains_key(b.id)
                && same(key, parse(effective(b, &self.overrides)).unwrap())
        })
    }

    pub fn remap(&self, key: KeyEvent, editor: bool) -> Option<KeyEvent> {
        let configured = BINDINGS.iter().find(|b| {
            b.editor == editor
                && self.overrides.contains_key(b.id)
                && same(key, parse(effective(b, &self.overrides)).unwrap())
        });
        let active = configured.or_else(|| {
            BINDINGS.iter().find(|b| {
                b.editor == editor
                    && !shadowed_alias(b, &self.overrides)
                    && same(key, parse(effective(b, &self.overrides)).unwrap())
            })
        });
        if let Some(b) = active {
            return parse(b.canonical);
        }
        if editor {
            if let Some((id, physical, _)) = EDITOR_ALIASES
                .iter()
                .find(|(_, physical, _)| same(key, parse(physical).expect("editor alias chord")))
            {
                if editor_alias_active(id, physical, &self.overrides) {
                    let b = BINDINGS
                        .iter()
                        .find(|b| b.id == *id)
                        .expect("editor alias owner");
                    return parse(b.canonical);
                }
                // Do not fall through to the previous action after rebinding.
                return None;
            }
        }
        // No implicit plain-uppercase aliases: CSI/SS3 terminal reports may
        // leak a trailing B/F/H/P/S/Z when the escape prefix is lost.
        // Alt+letter still maps to its canonical action via BINDINGS.
        if BINDINGS.iter().any(|b| {
            b.editor == editor
                && (same(key, parse(b.canonical).unwrap()) || same(key, parse(b.default).unwrap()))
        }) {
            return None;
        }
        Some(key)
    }
    pub fn label(&self, default: &str) -> String {
        let normalized = if default.contains('-') || default == "Ctrl+R" {
            let plus = default
                .replace("Ctrl-", "Ctrl+")
                .replace("Alt-", "Alt+")
                .replace("Shift-", "Shift+");
            match plus.rsplit_once('+') {
                Some((prefix, tail)) if tail.len() == 1 => {
                    format!("{prefix}+{}", tail.to_ascii_lowercase())
                }
                _ => plus,
            }
        } else {
            default.to_owned()
        };
        BINDINGS
            .iter()
            .find(|b| !b.editor && (b.canonical == normalized || b.default == normalized))
            .map(|b| {
                let raw = effective(b, &self.overrides);
                if let Some((prefix, tail)) = raw.rsplit_once('+') {
                    format!("{}-{}", prefix.replace('+', "-"), tail.to_uppercase())
                } else {
                    raw.to_owned()
                }
            })
            .unwrap_or_else(|| default.into())
    }
    pub fn action_key(&self, id: &str) -> &str {
        let binding = BINDINGS.iter().find(|b| b.id == id).expect("known action");
        effective(binding, &self.overrides)
    }
    pub fn command_label(&self, label: &str) -> String {
        if let Some((text, key)) = label.rsplit_once("  ") {
            return format!("{}  {}", text, self.label(key.trim()));
        }
        label.into()
    }
    pub fn editor_help(&self) -> String {
        format!(
            "{} Open · {} Save · {} Find · {} Close · F4 Shortcuts",
            self.short_editor_label("editor_quick_open"),
            self.short_editor_label("save"),
            self.short_editor_label("editor_find"),
            self.short_editor_label("editor_close")
        )
    }
    fn short_editor_label(&self, id: &str) -> &str {
        let b = BINDINGS
            .iter()
            .find(|b| b.id == id)
            .expect("known editor action");
        if shadowed_alias(b, &self.overrides) {
            "—"
        } else {
            effective(b, &self.overrides)
        }
    }
    fn binding_label(&self, b: &Binding) -> String {
        if shadowed_alias(b, &self.overrides) {
            return "—".into();
        }
        let primary = effective(b, &self.overrides);
        let mut label = primary.to_owned();
        if matches!(
            b.id,
            "editor_next_tab" | "editor_prev_tab" | "editor_find_prev"
        ) {
            label.push('*');
        }
        if b.editor {
            for (id, physical, display) in EDITOR_ALIASES {
                if *id == b.id && editor_alias_active(id, physical, &self.overrides) {
                    label.push_str(" / ");
                    label.push_str(display);
                }
            }
        }
        label
    }

    fn rows(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        BINDINGS
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                let group = GROUPS[self.group];
                (group == "All" || category(b) == group)
                    && format!("{} {} {}", category(b), b.name, self.binding_label(b))
                        .to_lowercase()
                        .contains(&q)
            })
            .map(|(i, _)| i)
            .collect()
    }
    fn update(&mut self, id: &str, value: Option<String>) -> Result<(), String> {
        let mut next = self.overrides.clone();
        if let Some(v) = value {
            next.insert(id.into(), v);
        } else {
            next.remove(id);
        }
        validate(&next)?;
        let path = self
            .path
            .as_ref()
            .ok_or("No configuration directory available")?;
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        let text = format!(
            "# Forge keyboard shortcuts. F4 opens settings.\n{}",
            next.iter()
                .map(|(k, v)| format!("{k}={v}\n"))
                .collect::<String>()
        );
        let temp = path.with_extension(format!("tmp-{}", std::process::id()));
        std::fs::write(&temp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&temp, path).map_err(|e| e.to_string())?;
        self.overrides = next;
        Ok(())
    }
    pub fn handle(&mut self, key: KeyEvent) {
        if self.recording {
            if key.code == KeyCode::Esc {
                self.recording = false;
                self.message = "Binding cancelled".into();
                return;
            }
            let rows = self.rows();
            let Some(&idx) = rows.get(self.selected) else {
                self.recording = false;
                return;
            };
            let Some(value) = chord(key) else {
                self.message = "Use Ctrl/Alt + letter or F6–F12".into();
                return;
            };
            let id = BINDINGS[idx].id;
            if fixed(&BINDINGS[idx]) {
                self.recording = false;
                self.message = "This navigation shortcut is fixed".into();
                return;
            }
            match self.update(id, Some(value)) {
                Ok(()) => {
                    self.recording = false;
                    self.message = "Saved · active now and after restart".into();
                }
                Err(e) => self.message = e,
            }
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::F(4) => self.open = false,
            KeyCode::Tab | KeyCode::BackTab => {
                self.group = if key.code == KeyCode::BackTab {
                    (self.group + GROUPS.len() - 1) % GROUPS.len()
                } else {
                    (self.group + 1) % GROUPS.len()
                };
                self.selected = 0;
                self.message.clear();
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.rows().len().saturating_sub(1))
            }
            KeyCode::Enter => {
                if let Some(&i) = self.rows().get(self.selected) {
                    if fixed(&BINDINGS[i]) {
                        self.message = "Fixed navigation shortcut · cannot rebind".into();
                    } else {
                        self.recording = true;
                        self.message = "Press Ctrl/Alt + letter or F5–F12 · Esc cancel".into();
                    }
                }
            }
            KeyCode::Delete => {
                if let Some(&i) = self.rows().get(self.selected) {
                    self.message = if fixed(&BINDINGS[i]) {
                        "Fixed navigation shortcut".into()
                    } else {
                        match self.update(BINDINGS[i].id, None) {
                            Ok(()) => "Default restored".into(),
                            Err(e) => e,
                        }
                    };
                }
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.selected = 0;
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.query.push(c);
                self.selected = 0;
            }
            _ => {}
        }
    }

    pub fn paste(&mut self, text: &str) {
        if !self.open || self.recording {
            return;
        }
        let mut changed = false;
        for c in text.chars().filter(|c| !c.is_control()) {
            self.query.push(c);
            changed = true;
        }
        if changed {
            self.selected = 0;
        }
    }
}
pub(super) fn draw(frame: &mut Frame<'_>, area: Rect, keys: &Keybindings, p: Palette) {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Keyboard shortcuts · F4 ")
        .title_bottom(if keys.recording {
            " Press shortcut · Esc Cancel recording "
        } else {
            " Tab Group · ↑/↓ Select · Enter Rebind · Del Reset · Esc Close "
        })
        .style(Style::default().fg(p.fg).bg(p.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let height = inner.height.saturating_sub(6) as usize;
    let mut groups = Vec::new();
    for (i, group) in GROUPS.iter().enumerate() {
        groups.push(Span::styled(
            format!(" {} ", group),
            Style::default()
                .fg(if keys.group == i {
                    p.on_accent
                } else {
                    p.fg_dim
                })
                .bg(if keys.group == i { p.selection } else { p.bg })
                .add_modifier(if keys.group == i {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        ));
        groups.push(Span::raw(" "));
    }
    let mut lines = vec![
        Line::from(groups),
        Line::from(format!("Search: {}   [Tab: filter group]", keys.query)),
        Line::from("  CONTEXT       ACTION                              SHORTCUT"),
        Line::from(Span::styled("* when terminal reports distinct keys; legacy: Ctrl+R / Ctrl+Y / Alt+P / Ctrl+PgDn/PgUp.",
            Style::default().fg(p.fg_dim))),
    ];
    let rows = keys.rows();
    let start = keys.selected.saturating_sub(height.saturating_sub(1));
    for (index, &id) in rows.iter().enumerate().skip(start).take(height) {
        let b = &BINDINGS[id];
        let selected = index == keys.selected;
        let base = if selected {
            Style::default().bg(p.selection).fg(p.on_accent)
        } else {
            Style::default().fg(p.fg)
        };
        let key = keys.binding_label(b);
        lines.push(Line::from(vec![
            Span::styled(
                format!(
                    "{} {:12} {:35} ",
                    if selected { "›" } else { " " },
                    category(b),
                    b.name
                ),
                base,
            ),
            Span::styled(
                format!(" {key} "),
                base.fg(p.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if fixed(b) {
                    "  fixed"
                } else if shadowed_alias(b, &keys.overrides) {
                    "  assigned elsewhere"
                } else if keys.overrides.contains_key(b.id) {
                    "  modified"
                } else {
                    ""
                },
                base,
            ),
        ]));
    }
    if rows.is_empty() {
        lines.push(Line::from("No matching shortcuts"));
    }
    frame.render_widget(Paragraph::new(lines), inner);
    if inner.height > 1 {
        frame.render_widget(
            Paragraph::new(&*keys.message).style(Style::default().fg(p.warning)),
            Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_standard_keys_and_legacy_compatible_aliases_are_contextual() {
        let keys = Keybindings::default();
        validate(&keys.overrides).unwrap();
        for (physical, canonical) in [
            ("Ctrl+p", "Ctrl+p"),
            ("Ctrl+n", "Ctrl+n"),
            ("Ctrl+w", "Ctrl+w"),
            ("Ctrl+d", "Ctrl+d"),
            ("Ctrl+f", "Ctrl+f"),
            ("Ctrl+g", "Ctrl+g"),
            ("Ctrl+r", "Ctrl+r"),
            ("Ctrl+h", "Ctrl+r"),
            ("F3", "F3"),
            ("Shift+F3", "Shift+F3"),
            ("Ctrl+Shift+z", "Ctrl+y"),
            ("Ctrl+Shift+Z", "Ctrl+y"),
            ("Ctrl+PageDown", "Ctrl+Tab"),
            ("Ctrl+PageUp", "Ctrl+Shift+Tab"),
        ] {
            assert!(
                same(
                    keys.remap(parse(physical).unwrap(), true).unwrap(),
                    parse(canonical).unwrap()
                ),
                "{physical}"
            );
        }
        assert!(same(
            keys.remap(
                KeyEvent::new(
                    KeyCode::BackTab,
                    KeyModifiers::CONTROL | KeyModifiers::SHIFT
                ),
                true
            )
            .unwrap(),
            parse("Ctrl+Shift+Tab").unwrap()
        ));
        let backspace = KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE);
        assert!(same(keys.remap(backspace, true).unwrap(), backspace));
        assert!(same(
            keys.remap(parse("Ctrl+h").unwrap(), false).unwrap(),
            parse("Ctrl+h").unwrap()
        ));
        assert!(same(
            keys.remap(parse("Ctrl+Shift+z").unwrap(), false).unwrap(),
            parse("Ctrl+Shift+z").unwrap()
        ));
        assert_eq!(
            chord(parse("Ctrl+Shift+Z").unwrap()).as_deref(),
            Some("Ctrl+Shift+z")
        );
    }

    #[test]
    fn workspace_search_alias_is_editor_only_and_respects_custom_keys() {
        let mut keys = Keybindings::default();
        let alt = parse("Alt+/").unwrap();
        let primary = parse("Ctrl+Shift+f").unwrap();
        assert!(same(keys.remap(alt, true).unwrap(), primary));
        assert!(same(keys.remap(alt, false).unwrap(), alt));
        keys.overrides
            .insert("editor_workspace_search".into(), "Alt+u".into());
        validate(&keys.overrides).unwrap();
        assert!(same(
            keys.remap(parse("Alt+u").unwrap(), true).unwrap(),
            primary
        ));
        assert!(keys.remap(primary, true).is_none() && keys.remap(alt, true).is_none());
    }

    #[test]
    fn editor_registration_preserves_explicit_overrides_and_suppresses_stale_aliases() {
        let mut keys = Keybindings::default();
        keys.overrides.insert("save".into(), "Ctrl+p".into());
        validate(&keys.overrides).unwrap();
        assert!(same(
            keys.remap(parse("Ctrl+p").unwrap(), true).unwrap(),
            parse("Ctrl+s").unwrap()
        ));
        let quick = BINDINGS
            .iter()
            .find(|b| b.id == "editor_quick_open")
            .unwrap();
        assert_eq!(keys.binding_label(quick), "—");
        assert!(same(
            keys.remap(parse("Ctrl+p").unwrap(), false).unwrap(),
            parse("Ctrl+p").unwrap()
        ));
        keys.overrides
            .insert("editor_replace".into(), "Alt+r".into());
        validate(&keys.overrides).unwrap();
        assert!(same(
            keys.remap(parse("Alt+r").unwrap(), true).unwrap(),
            parse("Ctrl+r").unwrap()
        ));
        assert!(keys.remap(parse("Ctrl+h").unwrap(), true).is_none());
        assert!(keys.remap(parse("Ctrl+r").unwrap(), true).is_none());
        keys.overrides.insert("editor_new".into(), "Alt+n".into());
        validate(&keys.overrides).unwrap();
        assert!(same(
            keys.remap(parse("Alt+n").unwrap(), true).unwrap(),
            parse("Ctrl+n").unwrap()
        ));
        assert!(keys.remap(parse("Ctrl+n").unwrap(), true).is_none());
        keys.overrides.insert("undo".into(), "F8".into());
        validate(&keys.overrides).unwrap();
        assert!(keys.explicit_editor_binding(parse("F8").unwrap()));
        assert!(!keys.explicit_editor_binding(parse("Ctrl+w").unwrap()));
        keys.overrides.insert("copy".into(), "Ctrl+p".into());
        assert!(validate(&keys.overrides).is_err());
    }
    #[test]
    fn settings_and_help_use_safe_function_keys_without_bare_punctuation() {
        let mut keys = Keybindings::default();
        assert_eq!(keys.action_key("settings"), "F9");
        assert_eq!(keys.action_key("help"), "F5");
        for source in ["F5", "F9"] {
            let actual = keys.remap(parse(source).unwrap(), false).unwrap();
            assert!(same(actual, parse(source).unwrap()), "{source}");
        }
        for source in [",", "?", ":", "[", "]", "g"] {
            // Unbound characters may still be passed to the workspace;
            // the dispatcher has no corresponding navigation action.
            assert!(
                keys.remap(parse(source).unwrap(), false).is_some(),
                "{source}"
            );
        }
        let folder = tempfile::tempdir().unwrap();
        keys.path = Some(folder.path().join("keys.conf"));
        assert!(keys.update("settings", Some("F10".into())).is_err());
        assert!(keys.update("help", Some("F10".into())).is_err());
    }

    #[test]
    fn uppercase_actions_require_explicit_alt_chords() {
        let mut keys = Keybindings::default();
        for (id, alt, canonical) in [
            ("push", "Alt+p", "P"),
            ("history", "Alt+g", "G"),
            ("external_editor", "Alt+e", "E"),
            ("branches", "Alt+b", "B"),
            ("stashes", "Alt+z", "Z"),
            ("previous_hunk", "Alt+n", "N"),
            ("selection_all", "Alt+v", "V"),
        ] {
            assert_eq!(keys.action_key(id), alt);
            assert!(
                same(
                    keys.remap(parse(alt).unwrap(), false).unwrap(),
                    parse(canonical).unwrap()
                ),
                "{id}"
            );
            assert!(
                keys.remap(parse(canonical).unwrap(), false).is_none(),
                "bare uppercase {canonical} must never trigger {id}"
            );
        }
        for (id, physical, action) in [
            ("stage", "Alt+a", "s"),
            ("unstage", "Alt+u", "u"),
            ("pull", "Alt+r", "p"),
        ] {
            assert_eq!(keys.action_key(id), physical);
            assert!(same(
                keys.remap(parse(physical).unwrap(), false).unwrap(),
                parse(action).unwrap()
            ));
            assert!(keys.remap(parse(action).unwrap(), false).is_none());
        }
        assert_eq!(keys.label("P"), "Alt-P");
        assert_eq!(keys.label("s"), "Alt-A");
        assert_eq!(keys.label("u"), "Alt-U");
        assert!(keys.remap(parse("p").unwrap(), false).is_none());
        let directory = tempfile::tempdir().unwrap();
        keys.path = Some(directory.path().join("bindings.conf"));
        keys.update("push", Some("F8".into())).unwrap();
        assert!(keys.remap(parse("Alt+p").unwrap(), false).is_none());
        assert!(keys.remap(parse("P").unwrap(), false).is_none());
        assert!(same(
            keys.remap(parse("F8").unwrap(), false).unwrap(),
            parse("P").unwrap()
        ));
    }

    #[test]
    fn rebind_conflicts_persistence_reset_and_old_key_suppression() {
        let dir = tempfile::tempdir().unwrap();
        let mut keys = Keybindings {
            path: Some(dir.path().join("keys.conf")),
            ..Default::default()
        };
        assert!(same(
            keys.remap(parse("Ctrl+e").unwrap(), false).unwrap(),
            parse("e").unwrap()
        ));
        assert!(keys.remap(parse("e").unwrap(), false).is_none());
        assert!(keys.update("edit", Some("Ctrl+p".into())).is_err());
        assert!(!keys.path.as_ref().unwrap().exists());
        keys.update("edit", Some("F6".into())).unwrap();
        assert!(std::fs::read_to_string(keys.path.as_ref().unwrap())
            .unwrap()
            .contains("edit=F6"));
        assert!(keys.remap(parse("Ctrl+e").unwrap(), false).is_none());
        assert!(same(
            keys.remap(parse("F6").unwrap(), false).unwrap(),
            parse("e").unwrap()
        ));
        // Identical chords in independent editor and workspace contexts are valid.
        keys.update("save", Some("F6".into())).unwrap();
        assert!(same(
            keys.remap(parse("F6").unwrap(), true).unwrap(),
            parse("Ctrl+s").unwrap()
        ));
        assert!(keys.update("edit", Some("F4".into())).is_err());
        assert!(keys.update("edit", Some("Ctrl+q".into())).is_err());
        keys.update("edit", None).unwrap();
        assert!(keys.remap(parse("Ctrl+e").unwrap(), false).is_some());
    }
    #[test]
    fn expanded_action_registry_preserves_alias_and_rebinding_contract() {
        let dir = tempfile::tempdir().unwrap();
        let mut keys = Keybindings {
            path: Some(dir.path().join("forge.conf")),
            ..Default::default()
        };
        assert!(same(
            keys.remap(parse("Ctrl+k").unwrap(), false).unwrap(),
            parse("Ctrl+k").unwrap()
        ));
        keys.update("stage", Some("F6".into())).unwrap();
        assert!(keys.remap(parse("s").unwrap(), false).is_none());
        assert!(same(
            keys.remap(parse("F6").unwrap(), false).unwrap(),
            parse("s").unwrap()
        ));
        assert!(keys.update("unstage", Some("F6".into())).is_err());
        assert!(keys.update("discard", Some("Ctrl+c".into())).is_err());
        assert!(keys.update("files_tab", Some("F8".into())).is_err());
        // Existing custom Ctrl-K bindings should not invalidate the whole
        // config when the optional new palette alias is introduced.
        keys.update("stage", Some("Ctrl+k".into())).unwrap();
        assert!(same(
            keys.remap(parse("Ctrl+k").unwrap(), false).unwrap(),
            parse("s").unwrap()
        ));
        keys.update("stage", Some("F6".into())).unwrap();
        keys.update("commands_alt", Some("F7".into())).unwrap();
        assert!(keys.remap(parse("Ctrl+k").unwrap(), false).is_none());
        assert!(same(
            keys.remap(parse("F7").unwrap(), false).unwrap(),
            parse("Ctrl+k").unwrap()
        ));
        let config = std::fs::read_to_string(keys.path.as_ref().unwrap()).unwrap();
        assert!(config.contains("stage=F6") && config.contains("commands_alt=F7"));
    }

    #[test]
    fn vscode_command_palette_alias_accepts_both_terminal_shift_forms() {
        let keys = Keybindings::default();
        for input in [
            parse("Ctrl+Shift+p").unwrap(),
            parse("Ctrl+Shift+P").unwrap(),
        ] {
            assert!(same(
                keys.remap(input, false).unwrap(),
                parse("Ctrl+k").unwrap()
            ));
        }
        assert!(same(
            keys.remap(parse("Ctrl+k").unwrap(), false).unwrap(),
            parse("Ctrl+k").unwrap()
        ));
    }

    #[test]
    fn grouped_shortcuts_show_fixed_navigation_without_capturing_them() {
        let mut keys = Keybindings {
            open: true,
            ..Default::default()
        };
        keys.handle(parse("Tab").unwrap());
        assert_eq!(keys.group, 1);
        assert!(keys
            .rows()
            .iter()
            .all(|&i| category(&BINDINGS[i]) == "Files"));
        keys.handle(parse("Tab").unwrap());
        assert_eq!(keys.group, 2);
        assert!(keys.rows().iter().all(|&i| category(&BINDINGS[i]) == "Git"));
        keys.handle(parse("Tab").unwrap());
        assert_eq!(keys.group, 3);
        assert!(keys
            .rows()
            .iter()
            .all(|&i| category(&BINDINGS[i]) == "Editor"));
        keys.handle(parse("Tab").unwrap());
        assert_eq!(keys.group, 4);
        let fixed_i = keys
            .rows()
            .iter()
            .position(|&i| BINDINGS[i].id == "focus_pane")
            .unwrap();
        keys.selected = fixed_i;
        keys.handle(parse("Enter").unwrap());
        assert!(!keys.recording);
        assert!(keys.message.contains("Fixed"));
    }

    #[tokio::test]
    async fn ctrl_c_in_context_menu_is_safe_and_ctrl_k_opens_commands() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("one.txt"), "one").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.files.install_listing(
            dir.path().to_owned(),
            vec![Entry {
                id: forge_model::PathId(42),
                name: "one.txt".into(),
                path: dir.path().join("one.txt"),
                kind: EntryKind::File,
            }],
        );
        app.rebuild_visible();
        app.open_file_context_menu(0, 5, 5);
        assert!(app.session.context_menu.is_some());
        app.handle_key(parse("Ctrl+c").unwrap());
        assert!(!app.session.should_quit);
        assert!(app.session.context_menu.is_none());
        app.handle_key(parse("Ctrl+k").unwrap());
        assert!(app
            .tools
            .panel
            .as_ref()
            .is_some_and(|p| matches!(p.kind, tools::PanelKind::Commands)));
    }

    #[test]
    fn search_capture_cancel_and_highlight_render() {
        let mut keys = Keybindings {
            open: true,
            ..Default::default()
        };
        for c in "Edit file".chars() {
            keys.handle(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(keys.rows(), vec![0]);
        keys.handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(keys.recording);
        keys.handle(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!keys.recording);
        assert!(keys.open);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 15)).unwrap();
        term.draw(|f| draw(f, f.area(), &keys, Palette::default()))
            .unwrap();
        assert!(term
            .backend()
            .buffer()
            .content()
            .iter()
            .any(|c| c.fg == Palette::default().accent && c.modifier.contains(Modifier::BOLD)));
        // Tiny terminals must remain safe.
        let mut tiny = ratatui::Terminal::new(ratatui::backend::TestBackend::new(2, 2)).unwrap();
        tiny.draw(|f| draw(f, f.area(), &keys, Palette::default()))
            .unwrap();
    }
    #[tokio::test]
    async fn ctrl_e_opens_editor_and_shortcuts_do_not_edit_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.txt");
        std::fs::write(&path, "original").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        tokio::time::timeout(Duration::from_secs(3), async {
            while !app.files.pending_lists.is_empty() {
                app.poll_pending_list();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        app.handle_key(parse("Ctrl+e").unwrap());
        assert!(app.editing.active());
        app.handle_key(KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE));
        assert!(app.keys.open);
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(app.keys.query, "s");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "original");
    }

    #[tokio::test]
    async fn refresh_defaults_to_ctrl_r_supports_rebinding_and_updates_labels() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.keys.path = Some(dir.path().join("keybindings.conf"));
        assert_eq!(app.keys.action_key("refresh"), "Ctrl+r");
        assert_eq!(app.keys.label("Ctrl+R"), "Ctrl-R");

        app.files.pending_lists.clear();
        app.scm.pending_status = None;
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(
            app.files.pending_lists.is_empty(),
            "bare r must not trigger refresh"
        );

        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(
            !app.files.pending_lists.is_empty(),
            "Ctrl+r must refresh files"
        );

        app.keys.update("refresh", Some("F6".into())).unwrap();
        assert_eq!(app.keys.label("Ctrl+R"), "F6");
        app.files.pending_lists.clear();
        app.scm.pending_status = None;
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(
            app.files.pending_lists.is_empty(),
            "old Ctrl+r must be suppressed after rebind"
        );

        app.handle_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE));
        assert!(
            !app.files.pending_lists.is_empty(),
            "rebound F6 must trigger refresh"
        );
    }

    #[test]
    fn shortcuts_search_accepts_bracketed_paste_when_not_recording() {
        let mut keys = Keybindings {
            open: true,
            ..Default::default()
        };
        keys.paste("Refresh\n\tworkspace");
        assert_eq!(keys.query, "Refreshworkspace");

        keys.query.clear();
        keys.paste("Refresh workspace");
        assert_eq!(keys.rows().len(), 1);
        assert_eq!(BINDINGS[keys.rows()[0]].id, "refresh");

        keys.recording = true;
        keys.paste("ignored");
        assert_eq!(keys.query, "Refresh workspace");
    }
}
