//! Local file browser model. Remote filesystem access is explicitly unavailable.
//!
//! Features:
//! - Full 7-column MetroTerm Filer model: 名称 (`Name`), 修改日期 (`Modified`), 类型 (`Type`),
//!   大小 (`Size`), 权限 (`Permissions`), 所有者 (`Owner`), 组 (`Group`)
//! - Interactive per-column width resizing + double-click default-width reset
//! - Click-to-sort on every column header (ascending/descending toggle; directories always first)
//! - Unix `uid`/`gid` -> `owner`/`group` name resolution via cached `/etc/passwd` & `/etc/group`
//! - Exact Chinese file type classification (`文件夹`, `文件夹链接`, `链接`, `Rust 源文件`, `TOML 文件`, etc.)

mod snapshot;
pub use snapshot::FileSnapshot;

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
#[derive(Debug)]
pub enum FilerError {
    Io(std::io::Error),
    /// No remote file backend is implemented; never fall back to the local filesystem.
    RemoteUnavailable,
}

impl std::fmt::Display for FilerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::RemoteUnavailable => write!(f, "remote filesystem is unavailable"),
        }
    }
}

impl std::error::Error for FilerError {}

impl From<std::io::Error> for FilerError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

pub type Result<T> = std::result::Result<T, FilerError>;

/// Binds an in-progress local file operation to the terminal that opened it.
/// Callers must invalidate the lease whenever the active terminal changes, and
/// check it immediately before touching the filesystem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalFilerOperationLease {
    tab_id: String,
}

impl LocalFilerOperationLease {
    /// Issue a lease only for an explicitly local and active terminal.
    #[must_use]
    pub fn acquire(local_allowed: bool, active_tab_id: Option<&str>) -> Option<Self> {
        if !local_allowed {
            return None;
        }
        Some(Self {
            tab_id: active_tab_id?.to_owned(),
        })
    }

    /// Require the same active terminal and a still-local filesystem scope.
    #[must_use]
    pub fn permits(&self, local_allowed: bool, active_tab_id: Option<&str>) -> bool {
        local_allowed && active_tab_id == Some(self.tab_id.as_str())
    }
}

/// Records the last observed directory independently for each terminal.
///
/// The first observation of a session reports `true` when following is enabled,
/// so opening the panel (or switching to a tab) starts in the terminal's current
/// directory instead of the process directory. `baseline` records a directory
/// without emitting, which is what "follow terminal" does when it is turned on.
#[derive(Debug, Default)]
pub struct TerminalCwdTracker {
    observed: HashMap<String, PathBuf>,
}
impl TerminalCwdTracker {
    pub fn observe(&mut self, session: String, cwd: PathBuf, enabled: bool) -> bool {
        let previous = self.observed.insert(session, cwd.clone());
        enabled && previous.is_none_or(|old| old != cwd)
    }
    /// Record a directory without emitting a change (used when following is
    /// switched on and the panel jumps there directly).
    pub fn baseline(&mut self, session: String, cwd: PathBuf) {
        self.observed.insert(session, cwd);
    }
    pub fn remove(&mut self, session: &str) {
        self.observed.remove(session);
    }
}

/// Default column widths. The name column uses a compact 150px default;
/// the remaining widths follow `MetroTerm/src/components/filer/listing.ts` (`COLUMNS`).
pub const DEFAULT_FILER_COLUMN_WIDTHS: [f32; 7] = [150.0, 126.0, 98.0, 68.0, 88.0, 68.0, 68.0];

/// Minimum column widths matching `MetroTerm/src/components/filer/listing.ts` (`minWidth`).
pub const MIN_FILER_COLUMN_WIDTHS: [f32; 7] = [80.0, 44.0, 44.0, 44.0, 44.0, 40.0, 40.0];

/// Gap between adjacent columns in `.filer-head` / `.filer-list` (`COLUMN_GAP = 12`).
pub const FILER_COLUMN_GAP_PX: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileKind {
    Directory,
    File,
    Symlink,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilerSortBy {
    #[default]
    Name,
    Modified,
    Type,
    Size,
    Permissions,
    Owner,
    Group,
}

impl FilerSortBy {
    pub const ALL: [Self; 7] = [
        Self::Name,
        Self::Modified,
        Self::Type,
        Self::Size,
        Self::Permissions,
        Self::Owner,
        Self::Group,
    ];

    #[must_use]
    pub const fn col_index(self) -> usize {
        match self {
            Self::Name => 0,
            Self::Modified => 1,
            Self::Type => 2,
            Self::Size => 3,
            Self::Permissions => 4,
            Self::Owner => 5,
            Self::Group => 6,
        }
    }

    #[must_use]
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Name => "名称",
            Self::Modified => "修改日期",
            Self::Type => "类型",
            Self::Size => "大小",
            Self::Permissions => "权限",
            Self::Owner => "所有者",
            Self::Group => "组",
        }
    }

    #[must_use]
    pub const fn is_right_aligned(self) -> bool {
        matches!(self, Self::Modified | Self::Size)
    }

    #[must_use]
    pub const fn default_width(self) -> f32 {
        DEFAULT_FILER_COLUMN_WIDTHS[self.col_index()]
    }

    #[must_use]
    pub const fn min_width(self) -> f32 {
        MIN_FILER_COLUMN_WIDTHS[self.col_index()]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilerEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: FileKind,
    /// `true` for directories AND symlinks resolving to directories (`file.isDir` in `MetroTerm`).
    pub is_dir_target: bool,
    pub size_bytes: u64,
    pub modified_epoch_secs: i64,
    pub permissions: String,
    pub owner: String,
    pub group: String,
    pub hidden: bool,
    /// Listing-time identity, not serialized; operations must revalidate it.
    #[serde(skip)]
    pub snapshot: Option<FileSnapshot>,
}

impl FilerEntry {
    /// Human-readable size for the `大小` column (`""` for directories, matching `Filer.tsx`).
    #[must_use]
    pub fn human_size(&self) -> String {
        if self.is_dir_target || self.kind == FileKind::Directory {
            return String::new();
        }
        format_bytes(self.size_bytes)
    }

    #[must_use]
    pub fn modified_label(&self) -> String {
        modified_label_from_epoch(self.modified_epoch_secs)
    }

    #[must_use]
    pub fn formatted_modified(&self) -> String {
        self.modified_label()
    }

    /// Exact Chinese file type label matching `MetroTerm/src/components/filer/listing.ts` + `src/i18n/zh.json`.
    #[must_use]
    pub fn file_type_zh(&self) -> String {
        if self.kind == FileKind::Symlink {
            return if self.is_dir_target {
                "文件夹链接".to_owned()
            } else {
                "链接".to_owned()
            };
        }
        if self.is_dir_target || self.kind == FileKind::Directory {
            return "文件夹".to_owned();
        }
        classify_file_name_zh(&self.name)
    }
}

/// Formats byte counts identically to `MetroTerm/src/components/filer/listing.ts` (`bytes()`).
#[must_use]
pub fn format_bytes(v: u64) -> String {
    if v < 1024 {
        return format!("{v} B");
    }
    let kb = (v as f64) / 1024.0;
    if kb < 10.0 {
        return format!("{kb:.1} KB");
    }
    if kb < 1024.0 {
        return format!("{:.0} KB", kb.round());
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format!("{mb:.1} MB");
    }
    format!("{:.2} GB", mb / 1024.0)
}

/// Classifies a regular file's display type using `MetroTerm/src/components/filer/listing.ts` + `zh.json`.
#[must_use]
pub fn classify_file_name_zh(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if lower == ".env" || lower.starts_with(".env.") {
        return "环境变量文件".to_owned();
    }
    if matches!(
        lower.as_str(),
        ".bashrc"
            | ".zshrc"
            | ".profile"
            | ".bash_profile"
            | ".gitconfig"
            | ".gitignore"
            | ".dockerignore"
            | ".npmrc"
            | ".editorconfig"
    ) {
        return "设置文件".to_owned();
    }
    if lower.ends_with(".tar.gz") {
        return "TGZ 压缩包".to_owned();
    }
    if lower.ends_with(".tar.xz") {
        return "XZ 压缩包".to_owned();
    }
    if lower.ends_with(".tar.bz2") {
        return "TAR 归档".to_owned();
    }

    let dot = name.rfind('.').unwrap_or(0);
    if dot == 0 || dot + 1 >= name.len() {
        return "文件".to_owned();
    }
    let ext = name[dot + 1..].to_ascii_lowercase();
    let known = match ext.as_str() {
        "md" | "markdown" => Some("Markdown 文件"),
        "json" | "jsonc" => Some("JSON 文件"),
        "yaml" | "yml" => Some("YAML 文件"),
        "toml" => Some("TOML 文件"),
        "xml" => Some("XML 文件"),
        "ini" | "conf" | "cfg" => Some("配置文件"),
        "log" => Some("日志文件"),
        "txt" => Some("文本文件"),
        "csv" => Some("CSV 文件"),
        "sh" | "bash" | "zsh" => Some("Shell 脚本"),
        "ps1" => Some("PowerShell 脚本"),
        "bat" | "cmd" => Some("批处理文件"),
        "py" => Some("Python 文件"),
        "js" | "mjs" | "cjs" | "jsx" => Some("JavaScript 文件"),
        "ts" | "tsx" => Some("TypeScript 文件"),
        "rs" => Some("Rust 源文件"),
        "go" => Some("Go 源文件"),
        "c" => Some("C 源文件"),
        "h" | "hpp" => Some("C 头文件"),
        "cpp" | "cc" | "cxx" => Some("C++ 源文件"),
        "java" => Some("Java 源文件"),
        "rb" => Some("Ruby 文件"),
        "php" => Some("PHP 文件"),
        "sql" => Some("SQL 文件"),
        "html" | "htm" => Some("HTML 文件"),
        "css" | "scss" => Some("CSS 文件"),
        "tar" => Some("TAR 归档"),
        "tgz" => Some("TGZ 压缩包"),
        "gz" => Some("GZ 压缩包"),
        "xz" => Some("XZ 压缩包"),
        "zip" => Some("ZIP 压缩包"),
        "7z" => Some("7Z 压缩包"),
        "rar" => Some("RAR 压缩包"),
        "png" => Some("PNG 图像"),
        "jpg" | "jpeg" => Some("JPEG 图像"),
        "gif" => Some("GIF 图像"),
        "svg" => Some("SVG 图像"),
        "webp" => Some("WebP 图像"),
        "mp3" => Some("MP3 音频"),
        "wav" => Some("WAV 音频"),
        "mp4" => Some("MP4 视频"),
        "mkv" => Some("MKV 视频"),
        "pdf" => Some("PDF 文档"),
        "doc" | "docx" => Some("Word 文档"),
        "xls" | "xlsx" => Some("Excel 表格"),
        "ppt" | "pptx" => Some("PowerPoint 演示文稿"),
        "deb" => Some("Debian 软件包"),
        "rpm" => Some("RPM 软件包"),
        "iso" => Some("光盘映像"),
        "pub" => Some("公钥"),
        "pem" | "key" => Some("密钥文件"),
        "crt" | "cer" => Some("证书"),
        "lock" => Some("LOCK 文件"),
        _ => None,
    };

    if let Some(lbl) = known {
        lbl.to_owned()
    } else {
        format!("{} 文件", ext.to_ascii_uppercase())
    }
}

/// Interactive Filer panel state backing all docked Filer views.
#[derive(Clone, Debug)]
pub struct FilerState {
    pub current_dir: PathBuf,
    pub history: Vec<PathBuf>,
    pub entries: Vec<FilerEntry>,
    pub show_hidden: bool,
    pub follow_terminal: bool,
    pub sort_by: FilerSortBy,
    pub sort_ascending: bool,
    pub selected_path: Option<PathBuf>,
    pub selected_paths: HashSet<PathBuf>,
    pub selection_anchor: Option<PathBuf>,
    pub remote_mode: bool,
    pub remote_host_label: Option<String>,
    pub search_open: bool,
    pub search_query: String,
    pub column_widths: [f32; 7],
}

impl Default for FilerState {
    fn default() -> Self {
        let start_dir = std::env::current_dir()
            .ok()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut s = Self {
            current_dir: start_dir,
            history: Vec::new(),
            entries: Vec::new(),
            show_hidden: false,
            follow_terminal: true,
            sort_by: FilerSortBy::Name,
            sort_ascending: true,
            selected_path: None,
            selected_paths: HashSet::new(),
            selection_anchor: None,
            remote_mode: false,
            remote_host_label: None,
            search_open: false,
            search_query: String::new(),
            column_widths: DEFAULT_FILER_COLUMN_WIDTHS,
        };
        let _ = s.refresh();
        s
    }
}

impl FilerState {
    fn reconcile_selection(&mut self) {
        self.selected_paths
            .retain(|path| self.entries.iter().any(|entry| &entry.path == path));
        if self
            .selected_path
            .as_ref()
            .is_some_and(|path| !self.selected_paths.contains(path))
        {
            self.selected_path = self
                .entries
                .iter()
                .find(|entry| self.selected_paths.contains(&entry.path))
                .map(|entry| entry.path.clone());
        }
        if self
            .selection_anchor
            .as_ref()
            .is_some_and(|path| !self.entries.iter().any(|entry| &entry.path == path))
        {
            self.selection_anchor = self.selected_path.clone();
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected_path = None;
        self.selected_paths.clear();
        self.selection_anchor = None;
    }

    /// Selection follows the currently visible, sorted list. The anchor stays fixed
    /// while Shift extends or contracts the range; Ctrl-click toggles a single row.
    pub fn select_path(&mut self, path: &Path, control: bool, shift: bool) {
        let paths: Vec<PathBuf> = self
            .visible_entries()
            .into_iter()
            .take(250)
            .map(|entry| entry.path.clone())
            .collect();
        let Some(target) = paths.iter().position(|p| p == path) else {
            return;
        };
        if shift {
            let anchor = self
                .selection_anchor
                .as_ref()
                .and_then(|a| paths.iter().position(|p| p == a))
                .or_else(|| {
                    self.selected_path
                        .as_ref()
                        .and_then(|a| paths.iter().position(|p| p == a))
                })
                .unwrap_or(target);
            if !control {
                self.selected_paths.clear();
            }
            self.selected_paths.extend(
                paths[anchor.min(target)..=anchor.max(target)]
                    .iter()
                    .cloned(),
            );
            self.selection_anchor = Some(paths[anchor].clone());
            self.selected_path = Some(paths[target].clone());
        } else if control {
            if !self.selected_paths.remove(path) {
                self.selected_paths.insert(path.to_owned());
                self.selected_path = Some(path.to_owned());
                self.selection_anchor = Some(path.to_owned());
            } else {
                self.selected_path = paths
                    .iter()
                    .find(|p| self.selected_paths.contains(*p))
                    .cloned();
                self.selection_anchor = self.selected_path.clone();
            }
        } else {
            self.selected_paths.clear();
            self.selected_paths.insert(path.to_owned());
            self.selected_path = Some(path.to_owned());
            self.selection_anchor = Some(path.to_owned());
        }
    }

    pub fn move_selection(&mut self, direction: i32, extend: bool) {
        let paths: Vec<PathBuf> = self
            .visible_entries()
            .into_iter()
            .take(250)
            .map(|entry| entry.path.clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        let current = self
            .selected_path
            .as_ref()
            .and_then(|p| paths.iter().position(|v| v == p));
        let target = match current {
            Some(i) => (i as i32 + direction.signum()).clamp(0, paths.len() as i32 - 1) as usize,
            None if direction < 0 => paths.len() - 1,
            None => 0,
        };
        self.select_path(&paths[target], false, extend);
    }

    pub fn refresh(&mut self) -> Result<()> {
        if self.remote_mode {
            self.entries.clear();
            self.clear_selection();
            return Err(FilerError::RemoteUnavailable);
        }

        let mut list = Vec::new();
        let read_dir = fs::read_dir(&self.current_dir)?;
        for item in read_dir.flatten() {
            let path = item.path();
            let name = item.file_name().to_string_lossy().to_string();
            let hidden = name.starts_with('.');
            let Ok(sym_meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let ft = sym_meta.file_type();
            let (kind, is_dir_target, target_meta) = if ft.is_symlink() {
                let target_m = fs::metadata(&path).ok();
                let dir_target = target_m.as_ref().is_some_and(fs::Metadata::is_dir);
                (FileKind::Symlink, dir_target, target_m)
            } else if ft.is_dir() {
                (FileKind::Directory, true, None)
            } else {
                (FileKind::File, false, None)
            };

            let effective_meta = target_meta.as_ref().unwrap_or(&sym_meta);
            let size_bytes = if is_dir_target {
                0
            } else {
                effective_meta.len()
            };
            let modified_epoch_secs = sym_meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            let permissions = format_permissions(&sym_meta, kind);
            let (owner, group) = resolve_owner_and_group(&sym_meta);

            list.push(FilerEntry {
                name,
                path,
                kind,
                is_dir_target,
                size_bytes,
                modified_epoch_secs,
                permissions,
                owner,
                group,
                hidden,
                snapshot: Some(FileSnapshot::from_metadata(&sym_meta)),
            });
        }
        self.entries = list;
        self.sort_entries();
        self.reconcile_selection();
        Ok(())
    }

    pub fn navigate_to(&mut self, dir: impl Into<PathBuf>) {
        let candidate = dir.into();
        if !self.remote_mode && candidate.is_dir() {
            if candidate != self.current_dir {
                self.history.push(self.current_dir.clone());
                if self.history.len() > 64 {
                    self.history.remove(0);
                }
            }
            self.current_dir = candidate;
            self.clear_selection();
            let _ = self.refresh();
        }
    }

    pub fn navigate_up(&mut self) {
        if let Some(parent) = self.current_dir.parent().map(Path::to_path_buf) {
            self.navigate_to(parent);
        }
    }

    pub fn navigate_back(&mut self) {
        if self.remote_mode {
            return;
        }
        if let Some(prev) = self.history.pop()
            && prev.is_dir()
        {
            self.current_dir = prev;
            self.clear_selection();
            let _ = self.refresh();
        }
    }

    pub fn sync_from_terminal_cwd(&mut self, cwd: &Path) {
        if self.follow_terminal && !self.remote_mode && cwd != self.current_dir && cwd.is_dir() {
            self.clear_selection();
            self.current_dir = cwd.to_path_buf();
            let _ = self.refresh();
        }
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
    }

    pub fn cycle_sort(&mut self, by: FilerSortBy) {
        if self.sort_by == by {
            self.sort_ascending = !self.sort_ascending;
        } else {
            self.sort_by = by;
            self.sort_ascending = true;
        }
        self.sort_entries();
    }

    pub fn resize_column(&mut self, col_idx: usize, new_width: f32) {
        if let Some(slot) = self.column_widths.get_mut(col_idx) {
            let min_w = MIN_FILER_COLUMN_WIDTHS
                .get(col_idx)
                .copied()
                .unwrap_or(40.0);
            *slot = new_width.round().clamp(min_w, 640.0);
        }
    }

    pub fn reset_column_width(&mut self, col_idx: usize) {
        if let Some(slot) = self.column_widths.get_mut(col_idx)
            && let Some(&def_w) = DEFAULT_FILER_COLUMN_WIDTHS.get(col_idx)
        {
            *slot = def_w;
        }
    }

    #[must_use]
    pub fn total_columns_width(&self) -> f32 {
        let sum: f32 = self.column_widths.iter().sum();
        let gaps = FILER_COLUMN_GAP_PX * ((self.column_widths.len() - 1) as f32);
        // 8px left + 8px right row padding (`--pad-x: 8px`)
        sum + gaps + 16.0
    }

    #[must_use]
    pub fn visible_entries(&self) -> Vec<&FilerEntry> {
        if self.remote_mode {
            return Vec::new();
        }
        let q = self.search_query.trim().to_lowercase();
        self.entries
            .iter()
            .filter(|e| {
                (self.show_hidden || !e.hidden)
                    && (q.is_empty() || e.name.to_lowercase().contains(&q))
            })
            .collect()
    }

    /// Breadcrumb path segments for clickable top path bar (`Filer.tsx`).
    #[must_use]
    pub fn breadcrumbs(&self) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        let mut acc = PathBuf::new();
        for comp in self.current_dir.components() {
            acc.push(comp);
            let label = comp.as_os_str().to_string_lossy().to_string();
            out.push((
                if label.is_empty() { "/".into() } else { label },
                acc.clone(),
            ));
        }
        out
    }

    /// Footer summary matching `MetroTerm/src/components/filer/Filer.tsx`.
    #[must_use]
    pub fn footer_summary_zh(&self) -> String {
        self.summary_footer_zh()
    }

    #[must_use]
    pub fn summary_footer_zh(&self) -> String {
        let visible = self.visible_entries();
        if self.selected_paths.len() > 1 {
            return format!("已选择 {} 项", self.selected_paths.len());
        }
        if let Some(sel_path) = &self.selected_path
            && let Some(sel) = visible.iter().find(|e| &e.path == sel_path)
        {
            let detail = if sel.is_dir_target {
                sel.file_type_zh()
            } else {
                format_bytes(sel.size_bytes)
            };
            return format!("{}  ·  {}", sel.name, detail);
        }

        let total_file_bytes: u64 = visible
            .iter()
            .filter(|e| !e.is_dir_target)
            .map(|e| e.size_bytes)
            .sum();
        let hidden_count = self.entries.iter().filter(|e| e.hidden).count();
        let mut parts = vec![format!("{} 项", visible.len())];
        if total_file_bytes > 0 {
            parts.push(format_bytes(total_file_bytes));
        }
        if !self.show_hidden && hidden_count > 0 {
            parts.push(format!("· {hidden_count} 个隐藏"));
        }
        parts.join("  ")
    }

    pub fn sort_entries(&mut self) {
        let asc = self.sort_ascending;
        let by = self.sort_by;
        self.entries.sort_by(|a, b| {
            // Folders ALWAYS stay first in both ascending and descending order (`listing.ts` line 125).
            if a.is_dir_target != b.is_dir_target {
                return b.is_dir_target.cmp(&a.is_dir_target);
            }
            let raw = match by {
                FilerSortBy::Name => natural_case_cmp(&a.name, &b.name),
                FilerSortBy::Modified => a
                    .modified_epoch_secs
                    .cmp(&b.modified_epoch_secs)
                    .then_with(|| natural_case_cmp(&a.name, &b.name)),
                FilerSortBy::Type => natural_case_cmp(&a.file_type_zh(), &b.file_type_zh())
                    .then_with(|| natural_case_cmp(&a.name, &b.name)),
                FilerSortBy::Size => a
                    .size_bytes
                    .cmp(&b.size_bytes)
                    .then_with(|| natural_case_cmp(&a.name, &b.name)),
                FilerSortBy::Permissions => a
                    .permissions
                    .cmp(&b.permissions)
                    .then_with(|| natural_case_cmp(&a.name, &b.name)),
                FilerSortBy::Owner => natural_case_cmp(&a.owner, &b.owner)
                    .then_with(|| natural_case_cmp(&a.name, &b.name)),
                FilerSortBy::Group => natural_case_cmp(&a.group, &b.group)
                    .then_with(|| natural_case_cmp(&a.name, &b.name)),
            };
            if asc { raw } else { raw.reverse() }
        });
    }
}

/// Consume a run of ASCII digits, saturating its numeric value.
fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> (u64, usize) {
    let mut value = 0u64;
    let mut len = 0usize;
    while let Some(&d) = chars.peek() {
        if !d.is_ascii_digit() {
            break;
        }
        value = value
            .saturating_mul(10)
            .saturating_add(u64::from(d as u8 - b'0'));
        len += 1;
        chars.next();
    }
    (value, len)
}

/// Case-insensitive natural numeric comparator (`file2` < `file10`), matching `Intl.Collator(..., { numeric: true })`.
fn natural_case_cmp(a: &str, b: &str) -> Ordering {
    let mut ia = a.chars().peekable();
    let mut ib = b.chars().peekable();

    loop {
        match (ia.peek(), ib.peek()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(&ca), Some(&cb)) => {
                if ca.is_ascii_digit() && cb.is_ascii_digit() {
                    let (na, lena) = take_digits(&mut ia);
                    let (nb, lenb) = take_digits(&mut ib);
                    match na.cmp(&nb).then_with(|| lena.cmp(&lenb)) {
                        Ordering::Equal => continue,
                        non_eq => return non_eq,
                    }
                }
                let la = ca.to_ascii_lowercase();
                let lb = cb.to_ascii_lowercase();
                match la.cmp(&lb) {
                    Ordering::Equal => {
                        ia.next();
                        ib.next();
                    }
                    non_eq => return non_eq,
                }
            }
        }
    }
}

/// Timestamp label shared by local and remote listings.
#[must_use]
pub fn modified_label_from_epoch(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    DateTime::from_timestamp(secs, 0).map_or_else(String::new, |dt| {
        dt.with_timezone(&Local)
            .format("%Y/%m/%d %H:%M")
            .to_string()
    })
}

/// `drwxr-xr-x`-style permissions from a POSIX mode.
#[must_use]
pub fn permissions_from_mode(mode: u32, is_dir: bool, is_symlink: bool) -> String {
    let prefix = if is_dir {
        'd'
    } else if is_symlink {
        'l'
    } else {
        '-'
    };
    let flags = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    let mut out = String::with_capacity(10);
    out.push(prefix);
    for (bit, ch) in flags {
        out.push(if mode & bit != 0 { ch } else { '-' });
    }
    out
}

fn format_permissions(meta: &fs::Metadata, kind: FileKind) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions_from_mode(
            meta.permissions().mode(),
            kind == FileKind::Directory,
            kind == FileKind::Symlink,
        )
    }
    #[cfg(not(unix))]
    {
        let prefix = match kind {
            FileKind::Directory => 'd',
            FileKind::Symlink => 'l',
            FileKind::File => '-',
        };
        let ro = meta.permissions().readonly();
        format!("{prefix}rw{}r--r--", if ro { '-' } else { 'w' })
    }
}

#[cfg(unix)]
fn uid_map() -> &'static HashMap<u32, String> {
    static UIDS: OnceLock<HashMap<u32, String>> = OnceLock::new();
    UIDS.get_or_init(|| parse_colon_id_file("/etc/passwd"))
}

#[cfg(unix)]
fn gid_map() -> &'static HashMap<u32, String> {
    static GIDS: OnceLock<HashMap<u32, String>> = OnceLock::new();
    GIDS.get_or_init(|| parse_colon_id_file("/etc/group"))
}

#[cfg(unix)]
fn parse_colon_id_file(path: &str) -> HashMap<u32, String> {
    let mut map = HashMap::new();
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let mut parts = trimmed.split(':');
            let Some(name) = parts.next() else { continue };
            let _passwd = parts.next();
            let Some(id_str) = parts.next() else { continue };
            if let Ok(id) = id_str.parse::<u32>() {
                map.entry(id).or_insert_with(|| name.to_owned());
            }
        }
    }
    map
}

fn resolve_owner_and_group(meta: &fs::Metadata) -> (String, String) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = meta.uid();
        let gid = meta.gid();
        let owner = uid_map()
            .get(&uid)
            .cloned()
            .unwrap_or_else(|| uid.to_string());
        let group = gid_map()
            .get(&gid)
            .cloned()
            .unwrap_or_else(|| gid.to_string());
        (owner, group)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        ("user".to_owned(), "staff".to_owned())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn follows_only_directory_changes_and_tracks_sessions_independently() {
        let mut tracker = super::TerminalCwdTracker::default();
        let p = |v: &str| std::path::PathBuf::from(v);
        // The first observation follows immediately (startup / tab switch).
        assert!(tracker.observe("one".into(), p("/a"), true));
        assert!(!tracker.observe("one".into(), p("/a"), true));
        assert!(tracker.observe("one".into(), p("/b"), true));
        assert!(!tracker.observe("one".into(), p("/b"), true));
        // A different session follows on its own first observation.
        assert!(tracker.observe("two".into(), p("/x"), true));
        // Following disabled: no emission, but the position is remembered.
        assert!(!tracker.observe("one".into(), p("/c"), false));
        tracker.baseline("one".into(), p("/c"));
        assert!(!tracker.observe("one".into(), p("/c"), true));
        assert!(tracker.observe("one".into(), p("/d"), true));
        tracker.remove("one");
        assert!(tracker.observe("one".into(), p("/e"), true));
    }

    use super::*;

    #[test]
    fn local_operation_lease_requires_same_active_local_tab() {
        assert!(LocalFilerOperationLease::acquire(false, Some("remote")).is_none());
        assert!(LocalFilerOperationLease::acquire(true, None).is_none());
        let lease = LocalFilerOperationLease::acquire(true, Some("local-a")).unwrap();
        assert!(lease.permits(true, Some("local-a")));
        assert!(!lease.permits(true, Some("local-b")));
        assert!(!lease.permits(false, Some("local-a")));
        assert!(!lease.permits(false, Some("ssh")));
        assert!(!lease.permits(true, None));
    }

    #[test]
    fn remote_flag_never_lists_synthetic_or_local_files_and_blocks_navigation() {
        let root =
            std::env::temp_dir().join(format!("metroterm-filer-isolation-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("child")).unwrap();
        std::fs::write(root.join("private-local.txt"), b"keep").unwrap();
        let mut filer = FilerState::default();
        filer.navigate_to(&root);
        let file = root.join("private-local.txt");
        filer.select_path(&file, false, false);
        assert_eq!(filer.selected_path.as_deref(), Some(file.as_path()));
        filer.remote_mode = true;
        assert!(filer.visible_entries().is_empty());
        assert!(matches!(
            filer.refresh(),
            Err(FilerError::RemoteUnavailable)
        ));
        assert!(filer.entries.is_empty());
        assert!(filer.selected_path.is_none());
        let history = filer.history.clone();
        filer.navigate_to(root.join("child"));
        filer.navigate_up();
        filer.navigate_back();
        filer.sync_from_terminal_cwd(&root.join("child"));
        assert_eq!(filer.current_dir, root);
        assert_eq!(filer.history, history);
        assert!(filer.visible_entries().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), b"keep");
        filer.remote_mode = false;
        filer.refresh().unwrap();
        assert!(
            filer
                .visible_entries()
                .iter()
                .any(|entry| entry.path == file)
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn name_column_defaults_and_resets_to_150() {
        let mut filer = FilerState::default();
        assert_eq!(FilerSortBy::Name.default_width(), 150.0);
        assert_eq!(filer.column_widths[0], 150.0);
        let initial_table_width = filer.total_columns_width();
        filer.resize_column(0, 220.0);
        assert_eq!(filer.column_widths[0], 220.0);
        assert_eq!(filer.total_columns_width(), initial_table_width + 70.0);
        filer.reset_column_width(0);
        assert_eq!(filer.column_widths[0], 150.0);
        assert_eq!(filer.total_columns_width(), initial_table_width);
    }

    #[test]
    fn lists_real_directory_with_owner_group_type_and_sorts_all_seven_columns() {
        let mut filer = FilerState::default();
        filer.navigate_to("/home/user");
        assert!(!filer.entries.is_empty());

        let visible = filer.visible_entries();
        assert!(visible.iter().all(|e| !e.hidden));
        assert!(
            visible
                .iter()
                .all(|e| !e.owner.is_empty() && !e.group.is_empty())
        );
        assert!(visible.iter().all(|e| !e.file_type_zh().is_empty()));

        // Folders never display raw byte size in `human_size()`, files do:
        for entry in &visible {
            if entry.is_dir_target {
                assert_eq!(entry.human_size(), "");
                assert_eq!(entry.file_type_zh(), "文件夹");
            } else {
                assert!(!entry.human_size().is_empty());
            }
        }

        // Cycle through all 7 columns (`Name`, `Modified`, `Type`, `Size`, `Permissions`, `Owner`, `Group`)
        // in both ascending & descending directions, verifying directories ALWAYS stay grouped first!
        for col in FilerSortBy::ALL {
            let was_same_col = filer.sort_by == col;
            let prev_asc = filer.sort_ascending;
            filer.cycle_sort(col);
            assert_eq!(filer.sort_by, col);
            if was_same_col {
                assert_eq!(filer.sort_ascending, !prev_asc);
            } else {
                assert!(filer.sort_ascending);
            }
            assert_Folders_first(&filer.entries);

            let first_pass_asc = filer.sort_ascending;
            filer.cycle_sort(col);
            assert_eq!(filer.sort_by, col);
            assert_eq!(filer.sort_ascending, !first_pass_asc);
            assert_Folders_first(&filer.entries);
        }

        // Column resize + min-width clamp + reset to default
        filer.resize_column(0, 25.0);
        assert_eq!(filer.column_widths[0], 80.0);
        filer.resize_column(3, 140.0);
        assert_eq!(filer.column_widths[3], 140.0);
        filer.reset_column_width(3);
        assert_eq!(filer.column_widths[3], DEFAULT_FILER_COLUMN_WIDTHS[3]);
    }

    #[allow(non_snake_case)]
    fn assert_Folders_first(entries: &[FilerEntry]) {
        let mut seen_file = false;
        for e in entries {
            if e.is_dir_target {
                assert!(
                    !seen_file,
                    "directory '{}' appeared after regular file",
                    e.name
                );
            } else {
                seen_file = true;
            }
        }
    }

    #[test]
    fn multiple_selection_clicks_ranges_and_navigation_follow_visible_order() {
        let root =
            std::env::temp_dir().join(format!("metroterm-selection-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for name in ["a", "b", "c", "d", "e"] {
            std::fs::write(root.join(name), b"x").unwrap();
        }
        let mut f = FilerState::default();
        f.navigate_to(&root);
        let names: Vec<_> = f
            .visible_entries()
            .into_iter()
            .map(|e| e.path.clone())
            .collect();
        f.select_path(&names[0], false, false);
        f.select_path(&names[2], true, false);
        assert_eq!(f.selected_paths.len(), 2);
        f.select_path(&names[2], true, false);
        assert_eq!(f.selected_paths.len(), 1);
        f.select_path(&names[3], false, true);
        assert_eq!(f.selected_paths.len(), 4);
        f.move_selection(-1, true);
        assert_eq!(f.selected_paths.len(), 3);
        assert!(f.selected_paths.contains(&names[0]) && f.selected_paths.contains(&names[2]));
        f.move_selection(1, false);
        assert_eq!(f.selected_paths.len(), 1);
        assert_eq!(f.selected_path.as_ref(), Some(&names[3]));
        f.navigate_up();
        assert!(f.selected_paths.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn classifies_chinese_file_types_matching_metroterm_i18n() {
        assert_eq!(classify_file_name_zh("Cargo.toml"), "TOML 文件");
        assert_eq!(classify_file_name_zh("main.rs"), "Rust 源文件");
        assert_eq!(classify_file_name_zh("README.md"), "Markdown 文件");
        assert_eq!(classify_file_name_zh("package-deb.sh"), "Shell 脚本");
        assert_eq!(classify_file_name_zh("metroterm.deb"), "Debian 软件包");
        assert_eq!(classify_file_name_zh(".bashrc"), "设置文件");
        assert_eq!(classify_file_name_zh(".env.local"), "环境变量文件");
        assert_eq!(classify_file_name_zh("Makefile"), "文件");
        assert_eq!(classify_file_name_zh("archive.tar.gz"), "TGZ 压缩包");
    }
}
