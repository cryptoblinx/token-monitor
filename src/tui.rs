//! The live console screen: alternate screen, a redraw every second, fresh data from the reader
//! thread as soon as it arrives, and the keys. All the content comes from `view.rs`.
//! The terminal is always put back as it was: on quit, on error and even on a panic.

use crate::collect::Snapshot;
use crate::lang::Lang;
use crate::view::{self, Action, Layout, Line, Style, UiState};
use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{execute, queue};
use std::io::{self, BufWriter, Write};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

/// How often the screen is redrawn while nothing else happens (keeps the "N s ago" age moving).
const TICK: Duration = Duration::from_secs(1);
const MIN_COLS: u16 = 60;
const MIN_ROWS: u16 = 10;

enum Command {
    Quit,
    Refresh,
    Act(Action),
}

fn map_key(key: KeyEvent) -> Option<Command> {
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return matches!(key.code, KeyCode::Char('c' | 'C')).then_some(Command::Quit);
    }
    Some(match key.code {
        KeyCode::Char('q' | 'Q') | KeyCode::Esc => Command::Quit,
        KeyCode::Char('r' | 'R') => Command::Refresh,
        KeyCode::Right | KeyCode::Tab => Command::Act(Action::NextTab),
        KeyCode::Left | KeyCode::BackTab => Command::Act(Action::PrevTab),
        // h/s are the Spanish mnemonics (hoy, semana), t/w the English ones; both always work.
        KeyCode::Char('h' | 'H' | 't' | 'T') => Command::Act(Action::Window(0)),
        KeyCode::Char('s' | 'S' | 'w' | 'W') => Command::Act(Action::Window(1)),
        KeyCode::Char('m' | 'M') => Command::Act(Action::Window(2)),
        KeyCode::Up | KeyCode::Char('k') => Command::Act(Action::Up),
        KeyCode::Down | KeyCode::Char('j') => Command::Act(Action::Down),
        KeyCode::PageUp => Command::Act(Action::PageUp),
        KeyCode::PageDown => Command::Act(Action::PageDown),
        KeyCode::Home => Command::Act(Action::Home),
        KeyCode::End => Command::Act(Action::End),
        _ => return None,
    })
}

fn restore_terminal() {
    let _ = execute!(io::stdout(), Show, LeaveAlternateScreen);
    let _ = terminal::disable_raw_mode();
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        if let Err(e) = execute!(io::stdout(), EnterAlternateScreen, Hide) {
            let _ = terminal::disable_raw_mode();
            return Err(e);
        }
        // Release builds abort on panic (no unwinding), so Drop would never run: restore first.
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal();
            previous(info);
        }));
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

fn attrs(style: Style) -> (Option<Color>, bool) {
    match style {
        Style::Plain => (None, false),
        Style::Dim => (Some(Color::DarkGrey), false),
        Style::Heading => (Some(Color::Grey), true),
        Style::Accent => (Some(Color::Yellow), false),
        Style::Ok => (Some(Color::Green), false),
        Style::Alert => (Some(Color::Red), true),
        Style::Bold => (None, true),
    }
}

fn draw_line(out: &mut impl Write, line: &Line, width: usize) -> io::Result<()> {
    let mut used = 0;
    for seg in &line.segs {
        if used >= width {
            break;
        }
        let text: String = seg.text.chars().take(width - used).collect();
        used += text.chars().count();
        let (color, bold) = attrs(seg.style);
        if let Some(color) = color {
            queue!(out, SetForegroundColor(color))?;
        }
        if bold {
            queue!(out, SetAttribute(Attribute::Bold))?;
        }
        queue!(out, Print(text), ResetColor)?;
        if bold {
            queue!(out, SetAttribute(Attribute::NormalIntensity))?;
        }
    }
    queue!(
        out,
        SetAttribute(Attribute::Reset),
        Clear(ClearType::UntilNewLine)
    )
}

/// Rows left for the scrollable part: everything except the pinned header and the footer.
pub fn body_height(layout: &Layout, rows: u16) -> usize {
    (rows as usize).saturating_sub(layout.pinned.len() + 1)
}

fn draw(
    out: &mut impl Write,
    layout: &Layout,
    scroll: usize,
    cols: u16,
    rows: u16,
) -> io::Result<()> {
    let width = cols as usize;
    let mut row = 0u16;
    for line in &layout.pinned {
        queue!(out, MoveTo(0, row))?;
        draw_line(out, line, width)?;
        row += 1;
    }
    for line in layout
        .body
        .iter()
        .skip(scroll)
        .take(body_height(layout, rows))
    {
        queue!(out, MoveTo(0, row))?;
        draw_line(out, line, width)?;
        row += 1;
    }
    while row + 1 < rows {
        queue!(out, MoveTo(0, row), Clear(ClearType::CurrentLine))?;
        row += 1;
    }
    // Stay out of the very last column of the last row: writing there can scroll the screen.
    queue!(out, MoveTo(0, rows.saturating_sub(1)))?;
    draw_line(out, &layout.footer, width.saturating_sub(1))?;
    out.flush()
}

fn draw_message(out: &mut impl Write, message: &str) -> io::Result<()> {
    queue!(out, Clear(ClearType::All), MoveTo(0, 0), Print(message))?;
    out.flush()
}

pub fn run(snapshots: Receiver<Snapshot>, refresh: Sender<()>, lang: Lang) -> io::Result<()> {
    let texts = lang.texts();
    let _guard = TerminalGuard::enter()?;
    let mut out = BufWriter::with_capacity(1 << 16, io::stdout());
    draw_message(&mut out, texts.reading_sessions)?;
    let mut ui = UiState {
        lang,
        ..UiState::default()
    };
    let mut current: Option<(Snapshot, Instant)> = None;

    loop {
        while let Ok(snap) = snapshots.try_recv() {
            current = Some((snap, Instant::now()));
        }
        let (cols, rows) = terminal::size()?;
        let mut body_len = 0;
        let mut view_h = 0;
        if cols < MIN_COLS || rows < MIN_ROWS {
            draw_message(&mut out, texts.small_window)?;
        } else if let Some((snap, taken)) = &current {
            let clock = chrono::Local::now().format("%H:%M").to_string();
            let layout = view::layout(snap, &ui, cols as usize, &clock, taken.elapsed().as_secs());
            body_len = layout.body.len();
            view_h = body_height(&layout, rows);
            ui.apply(Action::Down, body_len, view_h); // keeps the scroll inside the new bounds
            ui.apply(Action::Up, body_len, view_h);
            draw(&mut out, &layout, ui.scroll, cols, rows)?;
        }

        if !event::poll(TICK)? {
            continue;
        }
        match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => match map_key(key) {
                Some(Command::Quit) => return Ok(()),
                Some(Command::Refresh) => {
                    let _ = refresh.send(());
                }
                Some(Command::Act(action)) => ui.apply(action, body_len, view_h),
                None => {}
            },
            _ => {} // resize and the rest: the next loop redraws with the new size
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn name(c: Option<Command>) -> String {
        match c {
            None => "none".into(),
            Some(Command::Quit) => "quit".into(),
            Some(Command::Refresh) => "refresh".into(),
            Some(Command::Act(a)) => format!("{a:?}").to_lowercase(),
        }
    }

    #[test]
    fn keys_map_to_the_documented_commands() {
        let none = KeyModifiers::NONE;
        let cases = [
            (KeyCode::Char('q'), none, "quit"),
            (KeyCode::Esc, none, "quit"),
            (KeyCode::Char('c'), KeyModifiers::CONTROL, "quit"),
            (KeyCode::Char('r'), none, "refresh"),
            (KeyCode::Right, none, "nexttab"),
            (KeyCode::Tab, none, "nexttab"),
            (KeyCode::Left, none, "prevtab"),
            (KeyCode::Char('h'), none, "window(0)"),
            (KeyCode::Char('t'), none, "window(0)"),
            (KeyCode::Char('s'), none, "window(1)"),
            (KeyCode::Char('w'), none, "window(1)"),
            (KeyCode::Char('m'), none, "window(2)"),
            (KeyCode::Up, none, "up"),
            (KeyCode::Down, none, "down"),
            (KeyCode::PageDown, none, "pagedown"),
            (KeyCode::End, none, "end"),
            (KeyCode::Char('x'), none, "none"),
            (KeyCode::Char('q'), KeyModifiers::CONTROL, "none"),
        ];
        for (code, modifiers, expected) in cases {
            assert_eq!(name(map_key(key(code, modifiers))), expected, "{code:?}");
        }
    }

    fn sample_layout() -> Layout {
        let line = |t: &str| Line {
            segs: vec![view::Seg {
                text: t.into(),
                style: Style::Plain,
            }],
        };
        Layout {
            pinned: vec![line("a"), line("b")],
            body: (0..40).map(|i| line(&format!("row {i}"))).collect(),
            footer: line("footer"),
        }
    }

    #[test]
    fn the_start_and_small_window_messages_come_out_in_the_chosen_language() {
        for (lang, reading, small) in [
            (Lang::En, "Reading sessions…", "Window too small"),
            (Lang::Es, "Leyendo las sesiones…", "Ventana pequeña"),
        ] {
            let mut out: Vec<u8> = Vec::new();
            draw_message(&mut out, lang.texts().reading_sessions).unwrap();
            assert!(String::from_utf8_lossy(&out).contains(reading));
            let mut out: Vec<u8> = Vec::new();
            draw_message(&mut out, lang.texts().small_window).unwrap();
            assert!(String::from_utf8_lossy(&out).contains(small));
        }
    }

    #[test]
    fn the_body_gets_the_rows_left_after_the_header_and_footer() {
        let l = sample_layout();
        assert_eq!(body_height(&l, 30), 27);
        assert_eq!(body_height(&l, 2), 0, "never underflows");
    }

    #[test]
    fn drawing_fills_the_screen_and_crops_to_its_width() {
        let l = sample_layout();
        let mut out: Vec<u8> = Vec::new();
        draw(&mut out, &l, 5, 20, 10).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains("row 5") && text.contains("row 11"),
            "scrolled body is drawn"
        );
        assert!(
            !text.contains("row 4") && !text.contains("row 12"),
            "outside the window is not drawn"
        );
        assert!(text.contains("footer"));
        let mut tiny: Vec<u8> = Vec::new();
        draw(&mut tiny, &l, 0, 3, 10).unwrap();
        assert!(
            !String::from_utf8_lossy(&tiny).contains("row 0"),
            "text is cut to the width"
        );
    }
}
