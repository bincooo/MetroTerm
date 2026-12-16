//! Alacritty terminal engine and session adapter.

mod adapter;
mod events;
mod images;
mod input;
mod metadata;
mod search;
mod selection;
mod snapshot;
mod text;
pub use adapter::TerminalEmulator;
pub use events::{EventProxy, event_channel};
pub use text::extract_abs_selection;

use std::sync::Arc;

use alacritty_terminal::{
    Term,
    event::{Event, WindowSize},
    grid::{Dimensions, Scroll},
    sync::FairMutex,
    term::{Config, Osc52},
    vte::ansi::Processor,
};

use crate::{
    PromptMark, PromptMarkKind, PromptPoint, PromptState, Result, SharedTerm, TerminalGridSize,
    VtEngineError, VtSideEffects,
};
use metroterm_theme::TerminalScheme;

#[derive(Clone, Copy)]
struct GridSize(TerminalGridSize);

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }
    fn screen_lines(&self) -> usize {
        usize::from(self.0.rows)
    }
    fn columns(&self) -> usize {
        usize::from(self.0.cols)
    }
}

/// Parser, screen and bounded event state for the terminal engine.
pub struct AlacrittyCore {
    terminal: SharedTerm,
    event_proxy: EventProxy,
    events_rx: async_channel::Receiver<Event>,
    parser: Processor,
    size: TerminalGridSize,
    scheme: TerminalScheme,
    revision: u64,
    title: std::sync::Arc<str>,
    cwd: Option<std::sync::Arc<str>>,
    prompt: PromptState,
    metadata: metadata::MetadataObserver,
    image_framer: crate::media::ImageFramer,
    kitty_gate: crate::media::KittyGate,
    graphics_controls: crate::media::GraphicsControls,
    images: images::ImageStore,
    search: Option<search::SearchWorker>,
    max_scrollback: usize,
    last_mouse_motion: Option<(u32, u32, Option<crate::VtMouseButton>, crate::VtModifiers)>,
}

impl AlacrittyCore {
    /// Tick kitty animations to `now_ms` (milliseconds on the caller's
    /// clock); true when displayed pixels changed.
    pub fn advance_animations_at(&mut self, now_ms: u64) -> bool {
        self.images.tick_animations(now_ms)
    }
    pub fn new(size: TerminalGridSize, max_scrollback: usize) -> Result<Self> {
        validate_size(size)?;
        let config = Config {
            scrolling_history: max_scrollback.min(200_000),
            kitty_keyboard: true,
            erase_display_in_place: true,
            osc52: Osc52::OnlyCopy,
            ..Config::default()
        };
        let (event_proxy, events_rx) = event_channel();
        let terminal = Arc::new(FairMutex::new(Term::new(
            config,
            &GridSize(size),
            event_proxy.clone(),
        )));
        Ok(Self {
            terminal,
            event_proxy,
            events_rx,
            parser: Processor::new(),
            size,
            scheme: TerminalScheme::dark(),
            revision: 0,
            title: std::sync::Arc::from("shell"),
            cwd: None,
            prompt: PromptState::default(),
            metadata: metadata::MetadataObserver::default(),
            image_framer: crate::media::ImageFramer::default(),
            kitty_gate: crate::media::KittyGate::default(),
            graphics_controls: crate::media::GraphicsControls::default(),
            images: images::ImageStore::default(),
            search: None,
            max_scrollback: max_scrollback.min(200_000),
            last_mouse_motion: None,
        })
    }

    /// Feed incrementally and capture a bounded subset of terminal events.
    pub fn feed(&mut self, bytes: &[u8]) -> VtSideEffects {
        let mut effects = VtSideEffects::default();
        self.flush_expired_sync(&mut effects);
        for chunk in bytes.chunks(16 * 1024) {
            for frame in self.image_framer.feed(chunk) {
                match frame {
                    crate::media::Frame::Terminal(data) => {
                        let metadata_events = self.metadata.feed(&data);
                        if let Some(cwd) = metadata_events.cwd {
                            self.cwd = Some(std::sync::Arc::from(cwd.as_str()));
                            effects.cwd_changed = Some(cwd);
                        }
                        if self.graphics_controls.observe(&data) {
                            self.images = images::ImageStore::default();
                            let _ = self.kitty_gate.discard();
                        }
                        let mouse_modes = alacritty_terminal::term::TermMode::MOUSE_MODE
                            | alacritty_terminal::term::TermMode::SGR_MOUSE
                            | alacritty_terminal::term::TermMode::UTF8_MOUSE;
                        // Lock only for the parse and mode comparison; release before
                        // draining events so the ColorRequest handler can lock on its own.
                        let mouse_mode_changed = {
                            let mut term = self.terminal.lock();
                            let previous_mouse_mode = *term.mode() & mouse_modes;
                            // Mark offsets point at the mark's terminator. Parse the
                            // bytes preceding each terminator, then sample the cursor
                            // while this lock is still held. The terminator (and any
                            // following bytes) is fed to the parser in the next
                            // segment, so a mark split across chunks still resolves.
                            let mut start = 0;
                            for (offset, mark) in &metadata_events.marks {
                                let offset = (*offset).min(data.len());
                                if offset > start {
                                    self.parser.advance(&mut *term, &data[start..offset]);
                                }
                                let point = term.grid().cursor.point;
                                apply_prompt_mark(
                                    &mut self.prompt,
                                    mark,
                                    PromptPoint {
                                        line: point.line.0,
                                        col: point.column.0 as u16,
                                    },
                                );
                                start = offset;
                            }
                            if start < data.len() {
                                self.parser.advance(&mut *term, &data[start..]);
                            }
                            *term.mode() & mouse_modes != previous_mouse_mode
                        };
                        if mouse_mode_changed {
                            self.last_mouse_motion = None;
                        }
                        self.drain_events(&mut effects);
                    }
                    crate::media::Frame::Image(crate::media::ImageProtocol::Kitty, data) => {
                        let reply = match self.kitty_gate.accept(data) {
                            crate::media::GateResult::Pending => Vec::new(),
                            crate::media::GateResult::Rejected(reply) => reply,
                            crate::media::GateResult::Ready { frames } => {
                                self.accept_kitty(&frames)
                            }
                        };
                        if effects.pty_replies.len().saturating_add(reply.len()) <= 256 * 1024 {
                            effects.pty_replies.extend(reply);
                        }
                    }
                    crate::media::Frame::Dropped(crate::media::ImageProtocol::Kitty) => {
                        let reply = self.kitty_gate.discard();
                        if effects.pty_replies.len().saturating_add(reply.len()) <= 256 * 1024 {
                            effects.pty_replies.extend(reply);
                        }
                    }
                    crate::media::Frame::Image(protocol, data) => {
                        self.accept_inline_image(protocol, data);
                    }
                    crate::media::Frame::Dropped(_) => {}
                }
            }
        }
        if !bytes.is_empty() {
            self.invalidate_search();
        }
        effects
    }

    /// Flush an expired synchronized-update buffer and return the delayed VT
    /// replies/events. The session worker must poll this even when output stops.
    pub fn poll_synchronized_output(&mut self) -> Option<VtSideEffects> {
        let mut effects = VtSideEffects::default();
        self.flush_expired_sync(&mut effects).then_some(effects)
    }

    fn flush_expired_sync(&mut self, effects: &mut VtSideEffects) -> bool {
        let expired = self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|deadline| std::time::Instant::now() >= deadline);
        if !expired {
            return false;
        }
        {
            let mut term = self.terminal.lock();
            self.parser.stop_sync(&mut *term);
        }
        self.last_mouse_motion = None;
        self.invalidate_search();
        self.drain_events(effects);
        true
    }

    fn invalidate_search(&mut self) {
        let Some(search) = self.search.as_mut() else {
            return;
        };
        let history = self.terminal.lock().grid().history_size();
        search.restart(history);
    }

    pub fn apply_scheme(&mut self, scheme: TerminalScheme) {
        self.scheme = scheme;
    }

    fn drain_events(&mut self, effects: &mut VtSideEffects) {
        const MAX_REPLY_BYTES: usize = 256 * 1024;
        while let Ok(event) = self.events_rx.try_recv() {
            let reply = match event {
                Event::Title(title) => {
                    self.title = std::sync::Arc::from(title.as_str());
                    effects.title_changed = Some(title);
                    None
                }
                Event::ResetTitle => {
                    self.title = std::sync::Arc::from("shell");
                    effects.title_changed = Some(String::new());
                    None
                }
                Event::Bell => {
                    effects.bells = effects.bells.saturating_add(1);
                    None
                }
                Event::ClipboardStore(_, text) => {
                    if effects.clipboard_writes.len() < 64 {
                        effects.clipboard_writes.push(text);
                    }
                    None
                }
                Event::PtyWrite(text) => Some(text),
                Event::TextAreaSizeRequest(format) => Some(format(WindowSize {
                    num_lines: self.size.rows,
                    num_cols: self.size.cols,
                    cell_width: self.size.cell_width_px,
                    cell_height: self.size.cell_height_px,
                })),
                Event::ColorRequest(index, format) => {
                    let default = match index {
                        0..=255 => self.scheme.palette_256()[index],
                        256 => self.scheme.foreground,
                        257 => self.scheme.background,
                        258 => self.scheme.cursor,
                        _ => continue,
                    };
                    // Lock independently here: this arm must not run under a
                    // guard held by a caller of `drain_events`.
                    let rgb = self.terminal.lock().renderable_content().colors[index].unwrap_or(
                        alacritty_terminal::vte::ansi::Rgb {
                            r: default.r,
                            g: default.g,
                            b: default.b,
                        },
                    );
                    Some(format(rgb))
                }
                _ => None,
            };
            if let Some(reply) = reply {
                if effects.pty_replies.len().saturating_add(reply.len()) <= MAX_REPLY_BYTES {
                    effects.pty_replies.extend_from_slice(reply.as_bytes());
                }
            }
        }
    }

    pub fn resize(&mut self, size: TerminalGridSize) -> Result<()> {
        validate_size(size)?;
        let narrowed = size.cols < self.size.cols;
        {
            let mut term = self.terminal.lock();
            term.resize(GridSize(size));
            if narrowed {
                self.images
                    .remap_narrowed_primary(term.primary_grid_mut(), size.cols);
            }
        }
        self.images.clamp_columns(size.cols);
        self.size = size;
        self.invalidate_search();
        Ok(())
    }

    /// Clear retained normal-screen history, even while the alternate screen is active.
    pub fn clear_scrollback(&mut self) {
        use alacritty_terminal::event::EventListener;
        // Preserve events already queued; set_options emits synthetic title
        // events that must not reach the consumer.
        let mut pending = Vec::new();
        while let Ok(event) = self.events_rx.try_recv() {
            pending.push(event);
        }
        let config = |history| Config {
            scrolling_history: history,
            kitty_keyboard: true,
            erase_display_in_place: true,
            osc52: Osc52::OnlyCopy,
            ..Config::default()
        };
        {
            let mut term = self.terminal.lock();
            term.set_options(config(0));
            term.set_options(config(self.max_scrollback));
        }
        // Drop the synthetic events before re-sending the preserved ones.
        while self.events_rx.try_recv().is_ok() {}
        // Re-send without holding the terminal lock.
        for event in pending {
            self.event_proxy.send_event(event);
        }
        self.invalidate_search();
    }

    pub fn scroll(&mut self, scroll: Scroll) {
        self.terminal.lock().scroll_display(scroll);
    }

    /// Clone a handle to the shared terminal state for cross-thread reads.
    #[must_use]
    pub fn term_handle(&self) -> SharedTerm {
        Arc::clone(&self.terminal)
    }

    /// Current scrollback offset of the visible viewport (`0` at the bottom).
    pub fn display_offset(&self) -> usize {
        self.terminal.lock().grid().display_offset()
    }

    /// Number of retained scrollback lines.
    pub fn history_size(&self) -> usize {
        self.terminal.lock().grid().history_size()
    }

    /// True when the viewport is pinned to the live screen (no scrollback offset).
    pub fn is_viewport_active(&self) -> bool {
        self.terminal.lock().grid().display_offset() == 0
    }
}

fn apply_prompt_mark(prompt: &mut PromptState, mark: &PromptMark, point: PromptPoint) {
    // `point` is a mark-time viewport coordinate: it is sampled from the
    // cursor at this instant and goes stale as the screen scrolls/reflows.
    match mark.kind {
        PromptMarkKind::PromptStart => {
            prompt.at_prompt = true;
            prompt.prompt_start = Some(point);
        }
        PromptMarkKind::PromptEnd => prompt.prompt_end = Some(point),
        PromptMarkKind::CommandStart => {
            prompt.at_prompt = false;
            // A new command starts with no result: keeping the previous exit
            // code would let a prompt editor show a stale failure while the
            // command is still running.
            prompt.exit_code = None;
            prompt.command_start = Some(point);
        }
        PromptMarkKind::CommandEnd => {
            prompt.at_prompt = true;
            prompt.exit_code = mark.exit_code;
        }
    }
}

fn validate_size(size: TerminalGridSize) -> Result<()> {
    if size.cols == 0 || size.rows == 0 {
        return Err(VtEngineError::InvalidDimensions {
            cols: size.cols,
            rows: size.rows,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::{
        index::{Column, Line, Point},
        term::TermMode,
    };

    #[test]
    fn shared_term_is_readable_from_another_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<crate::SharedTerm>();
        let mut core = AlacrittyCore::new(TerminalGridSize::default(), 1000).unwrap();
        let handle = core.term_handle();
        core.feed(b"hello");
        let h = handle.clone();
        let seen = std::thread::spawn(move || {
            let term = h.lock();
            format!("{}", term.grid()[Point::new(Line(0), Column(0))].c)
        })
        .join()
        .unwrap();
        assert_eq!(seen, "h");
        // 快照与共享 Term 一致
        let snap = core.snapshot();
        assert!(snap.rows[0].text.starts_with("hello"));
    }

    #[test]
    fn concurrent_feed_and_shared_reads_do_not_deadlock() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let mut core = AlacrittyCore::new(TerminalGridSize::default(), 1000).unwrap();
        let handle = core.term_handle();
        let stop = Arc::new(AtomicBool::new(false));
        let reader_stop = Arc::clone(&stop);
        let reader = std::thread::spawn(move || {
            while !reader_stop.load(Ordering::Relaxed) {
                let _ = handle.lock().grid().history_size();
            }
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1000);
        while std::time::Instant::now() < deadline {
            core.feed(b"x");
        }
        stop.store(true, Ordering::Relaxed);
        reader.join().unwrap();
    }

    #[test]
    fn synchronized_text_flushes_on_end_or_timeout_and_emits_delayed_replies() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 10).unwrap();
        let effects = vt.feed(b"\x1b[?2026hHELLO\x1b[6n");
        assert!(effects.pty_replies.is_empty());
        assert!(!vt.snapshot().rows[0].text.contains("HELLO"));
        assert!(vt.poll_synchronized_output().is_none());
        let end = vt.feed(b"\x1b[?2026l");
        assert_eq!(end.pty_replies, b"\x1b[1;6R");
        assert!(vt.snapshot().rows[0].text.contains("HELLO"));
        vt.feed(b"\x1b[?2026h world\x1b[6n");
        assert!(!vt.snapshot().rows[0].text.contains("world"));
        std::thread::sleep(std::time::Duration::from_millis(200));
        let timeout = vt.poll_synchronized_output().expect("expired sync update");
        assert_eq!(timeout.pty_replies, b"\x1b[1;12R");
        assert!(vt.snapshot().rows[0].text.contains("HELLO world"));
        assert!(vt.poll_synchronized_output().is_none());
    }

    #[test]
    fn new_input_after_sync_deadline_flushes_old_buffer_first() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 10).unwrap();
        vt.feed(b"\x1b[?2026hA\x1b[6n");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let effects = vt.feed(b"B\x1b[6n");
        assert_eq!(effects.pty_replies, b"\x1b[1;2R\x1b[1;3R");
        assert!(vt.snapshot().rows[0].text.starts_with("AB"));
    }

    #[test]
    fn prompt_marks_track_cursor_points_and_state_transitions() {
        let mut core = AlacrittyCore::new(TerminalGridSize::default(), 10).unwrap();
        core.feed(b"\x1b]133;A\x07$ ");
        let started = core.snapshot();
        assert!(started.prompt.at_prompt);
        assert_eq!(
            started.prompt.prompt_start,
            Some(PromptPoint { line: 0, col: 0 })
        );
        core.feed(b"\x1b]133;B\x07ls\r\n");
        let typed = core.snapshot();
        assert_eq!(
            typed.prompt.prompt_end,
            Some(PromptPoint { line: 0, col: 2 })
        );
        core.feed(b"\x1b]133;C\x07out\r\n");
        let running = core.snapshot();
        assert!(!running.prompt.at_prompt);
        assert!(!running.modes.at_prompt);
        assert_eq!(
            running.prompt.command_start,
            Some(PromptPoint { line: 1, col: 0 })
        );
        core.feed(b"\x1b]133;D;3\x07");
        let done = core.snapshot();
        assert!(done.prompt.at_prompt);
        assert!(done.modes.at_prompt);
        assert_eq!(done.prompt.exit_code, Some(3));
        assert_eq!(
            done.prompt.prompt_start,
            Some(PromptPoint { line: 0, col: 0 })
        );
    }

    #[test]
    fn command_start_clears_the_previous_exit_code() {
        let mut core = AlacrittyCore::new(TerminalGridSize::default(), 10).unwrap();
        core.feed(b"\x1b]133;C\x07out\r\n");
        core.feed(b"\x1b]133;D;3\x07");
        assert_eq!(core.snapshot().prompt.exit_code, Some(3));
        core.feed(b"\x1b]133;C\x07");
        let running = core.snapshot();
        assert!(!running.prompt.at_prompt);
        assert_eq!(running.prompt.exit_code, None);
        // D still reports the new command's own result.
        core.feed(b"\x1b]133;D;0\x07");
        let done = core.snapshot();
        assert!(done.prompt.at_prompt);
        assert_eq!(done.prompt.exit_code, Some(0));
    }

    #[test]
    fn parses_split_stream_and_tracks_screen_modes() {
        let mut vt = AlacrittyCore::new(
            TerminalGridSize {
                cols: 20,
                rows: 4,
                ..Default::default()
            },
            100,
        )
        .unwrap();
        vt.feed(b"hello\x1b[");
        vt.feed(b"31m!\x1b[?2004h");
        assert_eq!(
            vt.term_handle().lock().grid()[Point::new(Line(0), Column(0))].c,
            'h'
        );
        assert_eq!(
            vt.term_handle().lock().grid()[Point::new(Line(0), Column(5))].c,
            '!'
        );
        assert!(
            vt.term_handle()
                .lock()
                .mode()
                .contains(TermMode::BRACKETED_PASTE)
        );
        vt.feed(b"\x1b[?1049h");
        assert!(
            vt.term_handle()
                .lock()
                .mode()
                .contains(TermMode::ALT_SCREEN)
        );
        vt.feed(b"\x1b[?1049l");
        assert_eq!(
            vt.term_handle().lock().grid()[Point::new(Line(0), Column(0))].c,
            'h'
        );
    }

    #[test]
    fn emits_title_bell_and_cursor_report_without_clipboard_reads() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 100).unwrap();
        let effects = vt.feed(b"\x1b]2;test title\x07hello\x07\x1b[6n\x1b]52;c;?\x07");
        assert_eq!(effects.title_changed.as_deref(), Some("test title"));
        assert_eq!(effects.bells, 1);
        assert_eq!(effects.pty_replies, b"\x1b[1;6R");
        assert!(effects.clipboard_writes.is_empty());
    }

    #[test]
    fn snapshot_keeps_unicode_attributes_links_and_modes() {
        let mut vt = AlacrittyCore::new(
            TerminalGridSize {
                cols: 30,
                rows: 4,
                ..Default::default()
            },
            100,
        )
        .unwrap();
        vt.feed("a界e\u{301}\x1b[31;1mR\x1b[0m\x1b]8;;https://example.org\x1b\\L\x1b]8;;\x1b\\\x1b[?2004h".as_bytes());
        let frame = vt.snapshot();
        let row = &frame.rows[0];
        assert!(row.text.starts_with("a界e\u{301}RL"));
        assert_eq!(row.cells[1].width, 2);
        assert!(row.cells[2].is_wide_spacer);
        assert_eq!(&row.text[row.cells[3].byte_range.clone()], "e\u{301}");
        let red = row.runs.iter().find(|r| r.col_range.contains(&4)).unwrap();
        assert_eq!(red.fg, TerminalScheme::dark().ansi[9]);
        assert!(red.attrs.contains(crate::VtCellAttrs::BOLD));
        assert_eq!(
            row.cells[5].hyperlink.as_deref(),
            Some("https://example.org")
        );
        assert!(frame.modes.bracketed_paste);
        assert_eq!(frame.find_matches("界e", true).len(), 1);
    }

    #[test]
    fn bold_ansi_shell_colors_use_bright_palette_without_changing_other_color_types() {
        let mut vt = AlacrittyCore::new(
            TerminalGridSize {
                cols: 40,
                rows: 2,
                ..Default::default()
            },
            10,
        )
        .unwrap();
        vt.feed(
            b"\x1b[32mG\x1b[1;32mB\x1b[1;36mL\x1b[1;38;5;2mI\x1b[1;38;2;1;2;3mT\x1b[0;1;32;42mD\x1b[0m",
        );
        let frame = vt.snapshot();
        let row = &frame.rows[0];
        let at = |col| {
            row.runs
                .iter()
                .find(|run| run.col_range.contains(&col))
                .unwrap()
        };
        let scheme = TerminalScheme::dark();
        assert_eq!(at(0).fg, scheme.ansi[2]);
        assert_eq!(at(1).fg, scheme.ansi[10]);
        assert_eq!(at(2).fg, scheme.ansi[14]);
        assert_eq!(at(3).fg, scheme.ansi[2]);
        assert_eq!(at(4).fg, metroterm_theme::ColorRgba::rgb(0x010203));
        assert_eq!(at(5).fg, scheme.ansi[10]);
        assert_eq!(at(5).bg, Some(scheme.ansi[2]));
    }

    #[test]
    fn snapshot_tracks_scrollback_and_cursor_visibility() {
        let mut vt = AlacrittyCore::new(
            TerminalGridSize {
                cols: 10,
                rows: 2,
                ..Default::default()
            },
            100,
        )
        .unwrap();
        vt.feed(b"first\r\nsecond\r\nthird");
        let bottom = vt.snapshot();
        assert!(bottom.rows[1].text.starts_with("third"));
        assert!(bottom.scrollbar.viewport_active);
        vt.scroll(Scroll::Top);
        let top = vt.snapshot();
        assert!(top.rows[0].text.starts_with("first"));
        assert!(!top.scrollbar.viewport_active);
        assert!(!top.cursor.visible);
    }

    #[test]
    fn row_times_follow_output_history_and_alternate_screen() {
        let mut vt = AlacrittyCore::new(
            TerminalGridSize {
                cols: 10,
                rows: 2,
                ..Default::default()
            },
            100,
        )
        .unwrap();
        assert_eq!(&*vt.snapshot().rows[0].timestamp_hms, "--:--:--");
        vt.feed(b"first");
        let time = vt.snapshot().rows[0].timestamp_hms.clone();
        assert_eq!(time.len(), 8);
        assert_eq!(time.as_bytes()[2], b':');
        assert_eq!(time.as_bytes()[5], b':');
        vt.feed(b"\r\nsecond\r\nthird");
        vt.scroll(Scroll::Top);
        assert_eq!(vt.snapshot().rows[0].timestamp_hms, time);
        vt.scroll(Scroll::Bottom);
        vt.feed(b"\x1b[?1049hother\x1b[?1049l");
        vt.scroll(Scroll::Top);
        assert_eq!(vt.snapshot().rows[0].timestamp_hms, time);
        vt.scroll(Scroll::Bottom);
        vt.feed(b"\x1b[2J");
        assert_eq!(&*vt.snapshot().rows[0].timestamp_hms, "--:--:--");
    }

    #[test]
    fn reflow_splits_preserve_first_output_time() {
        let mut vt = AlacrittyCore::new(
            TerminalGridSize {
                cols: 10,
                rows: 3,
                ..Default::default()
            },
            100,
        )
        .unwrap();
        vt.feed(b"abcdefghij");
        let time = vt.snapshot().rows[0].timestamp_hms.clone();
        vt.resize(TerminalGridSize {
            cols: 5,
            rows: 3,
            ..Default::default()
        })
        .unwrap();
        vt.scroll(Scroll::Top);
        let frame = vt.snapshot();
        for row in frame
            .rows
            .iter()
            .filter(|row| row.text.contains("abcde") || row.text.contains("fghij"))
        {
            assert_eq!(row.timestamp_hms, time);
        }
        assert_eq!(
            frame
                .rows
                .iter()
                .filter(|row| row.text.contains("abcde") || row.text.contains("fghij"))
                .count(),
            2
        );
    }

    #[test]
    fn rejects_zero_dimensions_without_mutating_grid() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 100).unwrap();
        let zero = TerminalGridSize {
            cols: 0,
            ..Default::default()
        };
        assert!(vt.resize(zero).is_err());
        assert_eq!(vt.term_handle().lock().grid().columns(), 100);
        assert!(AlacrittyCore::new(zero, 100).is_err());
    }
}
