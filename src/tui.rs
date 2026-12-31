use anyhow::Result;
use crossterm::{
    cursor::Show as ShowCursor,
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    layout::{Constraint, Direction, Layout, Rect},
    prelude::CrosstermBackend,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use std::collections::{HashMap, HashSet};
use std::io;

use crate::backends::{Backend, by_name};
use crate::bookmarks;
use crate::message;
use crate::nicknames;
use crate::search::Searcher;
use crate::session::{Role, Session};
use crate::util::{project_basename, relative_time, truncate};

const PAGE_JUMP: i32 = 10;
const PROJECT_COL_WIDTH: usize = 18;
/// Lines an older turn may take in the preview; the newest one gets more.
const PREVIEW_LINES_PER_TURN: usize = 8;

fn dim<S: Into<std::borrow::Cow<'static, str>>>(s: S) -> Span<'static> {
    Span::styled(s, Style::default().fg(Color::DarkGray))
}

pub enum AppAction {
    Resume(Session),
    /// Start a NEW session in `target` seeded with the source conversation
    /// (the "open in `<tool>`" handoff).
    OpenIn {
        session: Session,
        target: &'static str,
    },
    View(Session),
    Quit,
}

enum Mode {
    List,
    Filter,
    Confirm {
        session: Session,
        pids: Vec<String>,
    },
    Help,
    NicknameInput {
        session_id: String,
        buf: String,
    },
    /// "Open in …" picker: carry the selected conversation into a different
    /// tool as a fresh, context-seeded session.
    OpenIn {
        session: Session,
        targets: Vec<&'static str>,
        sel: usize,
    },
}

/// Backend names a session could be handed off to — every registered
/// backend except the one that owns it.
fn openin_targets(backends: &[Box<dyn Backend>], own: &str) -> Vec<&'static str> {
    backends
        .iter()
        .map(|b| b.name())
        .filter(|n| *n != own)
        .collect()
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, ShowCursor);
    }
}

pub fn run(sessions: Vec<Session>, backends: &[Box<dyn Backend>]) -> Result<AppAction> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    // No mouse capture: ccr never reads mouse events, and capturing them
    // disables the terminal's native click-drag text selection — being able
    // to select and copy text out of the picker matters more.
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let _guard = TerminalGuard;

    let mut state = ListState::default();
    if !sessions.is_empty() {
        state.select(Some(0));
    }
    let mut filter = String::new();
    let mut mode = Mode::List;
    let mut bookmarked: HashSet<String> = bookmarks::load();
    let mut nicknames: HashMap<String, String> = nicknames::load();
    let mut searcher = Searcher::new(&sessions, &nicknames);
    // One-line feedback for transient actions (e.g. "yanked prompt via
    // pbcopy"), shown in the footer until the next key press.
    let mut status: Option<String> = None;

    let result = loop {
        let visible = searcher.search(&filter);
        match state.selected() {
            Some(sel) if sel >= visible.len() => state.select(if visible.is_empty() {
                None
            } else {
                Some(visible.len() - 1)
            }),
            None if !visible.is_empty() => state.select(Some(0)),
            _ => {}
        }

        terminal.draw(|f| {
            ui(
                f,
                &visible,
                &mut state,
                &filter,
                &mode,
                &bookmarked,
                &nicknames,
                status.as_deref(),
            )
        })?;

        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        // Status feedback lasts exactly one key press.
        status = None;

        match &mode {
            Mode::Filter => match key.code {
                KeyCode::Esc => {
                    mode = Mode::List;
                    filter.clear();
                }
                KeyCode::Enter => mode = Mode::List,
                KeyCode::Backspace => {
                    filter.pop();
                }
                KeyCode::Char(c) => filter.push(c),
                _ => {}
            },
            Mode::Help => {
                if matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Char('?') | KeyCode::F(1) | KeyCode::Char('q')
                ) {
                    mode = Mode::List;
                }
            }
            Mode::Confirm { session, .. } => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    break AppAction::Resume(session.clone());
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => mode = Mode::List,
                _ => {}
            },
            Mode::NicknameInput { session_id, buf } => {
                let id = session_id.clone();
                let mut next_buf = buf.clone();
                match key.code {
                    KeyCode::Esc => mode = Mode::List,
                    KeyCode::Enter => {
                        let _ = nicknames::set(&mut nicknames, &id, &next_buf);
                        searcher.set_nicknames(&nicknames);
                        mode = Mode::List;
                    }
                    KeyCode::Backspace => {
                        next_buf.pop();
                        mode = Mode::NicknameInput {
                            session_id: id,
                            buf: next_buf,
                        };
                    }
                    KeyCode::Char(c) => {
                        next_buf.push(c);
                        mode = Mode::NicknameInput {
                            session_id: id,
                            buf: next_buf,
                        };
                    }
                    _ => {}
                }
            }
            Mode::OpenIn {
                session,
                targets,
                sel,
            } => {
                let session = session.clone();
                let targets = targets.clone();
                let mut sel = *sel;
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Left | KeyCode::Char('h') => {
                        mode = Mode::List;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        sel = sel.saturating_sub(1);
                        mode = Mode::OpenIn {
                            session,
                            targets,
                            sel,
                        };
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        sel = (sel + 1).min(targets.len().saturating_sub(1));
                        mode = Mode::OpenIn {
                            session,
                            targets,
                            sel,
                        };
                    }
                    KeyCode::Enter => {
                        if let Some(&target) = targets.get(sel) {
                            break AppAction::OpenIn { session, target };
                        }
                        mode = Mode::List;
                    }
                    _ => {
                        mode = Mode::OpenIn {
                            session,
                            targets,
                            sel,
                        };
                    }
                }
            }
            Mode::List => match key.code {
                KeyCode::Char('q') | KeyCode::Esc => break AppAction::Quit,
                KeyCode::Char('/') => {
                    // Focus the search bar, keeping any existing query so it
                    // can be refined; Esc clears it.
                    mode = Mode::Filter;
                }
                KeyCode::Char('?') | KeyCode::F(1) => mode = Mode::Help,
                KeyCode::Down | KeyCode::Char('j') => move_sel(&mut state, &visible, 1),
                KeyCode::Up | KeyCode::Char('k') => move_sel(&mut state, &visible, -1),
                KeyCode::PageDown => move_sel(&mut state, &visible, PAGE_JUMP),
                KeyCode::PageUp => move_sel(&mut state, &visible, -PAGE_JUMP),
                KeyCode::Home | KeyCode::Char('g') if !visible.is_empty() => {
                    state.select(Some(0));
                }
                KeyCode::End | KeyCode::Char('G') if !visible.is_empty() => {
                    state.select(Some(visible.len() - 1));
                }
                KeyCode::Char('b') | KeyCode::Char('B') => {
                    if let Some(sel) = state.selected()
                        && let Some(s) = visible.get(sel)
                    {
                        let _ = bookmarks::toggle(&mut bookmarked, &s.id);
                    }
                }
                KeyCode::Char('n') | KeyCode::Char('N') => {
                    if let Some(sel) = state.selected()
                        && let Some(s) = visible.get(sel)
                    {
                        let existing = nicknames.get(&s.id).cloned().unwrap_or_default();
                        mode = Mode::NicknameInput {
                            session_id: s.id.clone(),
                            buf: existing,
                        };
                    }
                }
                KeyCode::Char('v') | KeyCode::Char('V') => {
                    if let Some(sel) = state.selected()
                        && let Some(s) = visible.get(sel)
                    {
                        break AppAction::View((*s).clone());
                    }
                }
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    if let Some(sel) = state.selected()
                        && let Some(s) = visible.get(sel)
                    {
                        // Yank the last user prompt (the title's source) —
                        // full text, not the 80-char truncated title.
                        let text = s
                            .preview
                            .iter()
                            .rev()
                            .find(|t| t.role == Role::User)
                            .map(|t| t.text.clone())
                            .unwrap_or_else(|| s.title.clone());
                        status = match crate::util::copy_to_clipboard(&text) {
                            Ok(helper) => Some(format!(
                                " yanked last prompt via {helper} ({} chars)",
                                text.chars().count()
                            )),
                            Err(e) => Some(format!(" yank failed: {e}")),
                        };
                    }
                }
                KeyCode::Char('o') | KeyCode::Char('O') | KeyCode::Right | KeyCode::Char('l') => {
                    if let Some(sel) = state.selected()
                        && let Some(s) = visible.get(sel)
                    {
                        let targets = openin_targets(backends, s.backend);
                        if targets.is_empty() {
                            status = Some(" no other tool to open this in".into());
                        } else {
                            mode = Mode::OpenIn {
                                session: (**s).clone(),
                                targets,
                                sel: 0,
                            };
                        }
                    }
                }
                KeyCode::Enter => {
                    if let Some(sel) = state.selected()
                        && let Some(s) = visible.get(sel)
                    {
                        let pids = by_name(backends, s.backend)
                            .map(|b| b.running(s))
                            .unwrap_or_default();
                        if pids.is_empty() {
                            break AppAction::Resume((*s).clone());
                        }
                        mode = Mode::Confirm {
                            session: (*s).clone(),
                            pids,
                        };
                    }
                }
                _ => {}
            },
        }
    };

    Ok(result)
}

fn move_sel(state: &mut ListState, visible: &[&Session], delta: i32) {
    if visible.is_empty() {
        return;
    }
    let cur = state.selected().unwrap_or(0) as i32;
    let new = (cur + delta).clamp(0, visible.len() as i32 - 1);
    state.select(Some(new as usize));
}

#[allow(clippy::too_many_arguments)]
fn ui(
    f: &mut Frame,
    sessions: &[&Session],
    state: &mut ListState,
    filter: &str,
    mode: &Mode,
    bookmarked: &HashSet<String>,
    nicknames: &HashMap<String, String>,
    status: Option<&str>,
) {
    let size = f.area();
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(size);

    let live = sessions.iter().filter(|s| s.possibly_live).count();
    let header = format!(
        " ccr — {} session{}  {}",
        sessions.len(),
        if sessions.len() == 1 { "" } else { "s" },
        if live > 0 {
            format!("({live} possibly live)")
        } else {
            String::new()
        },
    );
    f.render_widget(
        Paragraph::new(header).style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        outer[0],
    );

    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(outer[2]);

    render_search_bar(
        f,
        outer[1],
        filter,
        matches!(mode, Mode::Filter),
        sessions.len(),
    );
    render_list(f, columns[0], sessions, state, bookmarked, nicknames);
    render_preview(f, columns[1], sessions, state, nicknames);

    let footer = if let Some(status) = status {
        Span::styled(format!(" {status} "), Style::default().fg(Color::Green))
    } else {
        match mode {
            Mode::Filter => Span::styled(
                " typing filters · Enter to apply · Esc to clear and exit ",
                Style::default().fg(Color::Yellow),
            ),
            Mode::Confirm { .. } => Span::styled(
                " confirm: y = resume anyway · n/Esc = cancel ",
                Style::default().fg(Color::Yellow),
            ),
            Mode::NicknameInput { .. } => Span::styled(
                " n: set nickname  (Enter save · Esc cancel · empty = remove) ",
                Style::default().fg(Color::Yellow),
            ),
            Mode::OpenIn { .. } => Span::styled(
                " open in: ↑/↓ choose · Enter open · Esc cancel ",
                Style::default().fg(Color::Yellow),
            ),
            Mode::Help => Span::styled(" ? / Esc to close ", Style::default().fg(Color::DarkGray)),
            Mode::List => Span::styled(
                " Enter resume · o open in… · y yank prompt · b bookmark · n nickname · / search · ? help · q quit ",
                Style::default().fg(Color::DarkGray),
            ),
        }
    };
    f.render_widget(Paragraph::new(Line::from(footer)), outer[3]);

    match mode {
        Mode::Confirm { session, pids } => render_confirm(f, size, session, pids),
        Mode::Help => render_help(f, size),
        Mode::NicknameInput { session_id, buf } => render_nickname_input(f, size, session_id, buf),
        Mode::OpenIn {
            session,
            targets,
            sel,
        } => render_openin(f, size, session, targets, *sel),
        Mode::List | Mode::Filter => {}
    }
}

/// Always-visible query bar above the session list. Focused (via `/`) it
/// takes keystrokes and shows a cursor; unfocused it keeps showing the
/// active query so it's obvious why the list is filtered. Keywords are
/// space-separated; every one must match.
fn render_search_bar(f: &mut Frame, area: Rect, filter: &str, focused: bool, matches: usize) {
    let bar_style = if focused {
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let mut spans: Vec<Span> = vec![Span::styled(" / ", bar_style)];
    if focused {
        spans.push(Span::styled(
            format!("{filter}_"),
            Style::default().fg(Color::Yellow),
        ));
        spans.push(Span::styled(
            "   (Enter apply · Esc clear)",
            Style::default().fg(Color::DarkGray),
        ));
    } else if filter.is_empty() {
        spans.push(Span::styled(
            "search prompts, projects, tools, content — keywords are ANDed",
            Style::default().fg(Color::DarkGray),
        ));
    } else {
        spans.push(Span::styled(
            filter.to_string(),
            Style::default().fg(Color::White),
        ));
        spans.push(Span::styled(
            format!(
                "   {matches} match{} ",
                if matches == 1 { "" } else { "es" }
            ),
            Style::default().fg(Color::Cyan),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_list(
    f: &mut Frame,
    area: Rect,
    sessions: &[&Session],
    state: &mut ListState,
    bookmarked: &HashSet<String>,
    nicknames: &HashMap<String, String>,
) {
    // Only the rows on screen are built: that is most of the cost of a frame.
    let height = area.height.saturating_sub(2) as usize;
    let selected = state.selected().unwrap_or(0);
    let mut first = state.offset().min(selected);
    let rows = |s: &&Session| 2 + usize::from(nicknames.contains_key(&s.id));
    let mut used: usize = sessions
        .iter()
        .take(selected + 1)
        .skip(first)
        .map(rows)
        .sum();
    while used > height && first < selected {
        used -= rows(&sessions[first]);
        first += 1;
    }
    *state.offset_mut() = first;

    let items: Vec<ListItem> = sessions
        .iter()
        .skip(first)
        .take(height / 2 + 1)
        .map(|s| {
            let project = project_basename(&s.cwd);
            let rel = relative_time(s.last_activity);
            let mut spans = vec![Span::styled(
                if bookmarked.contains(&s.id) {
                    "★ "
                } else {
                    "  "
                },
                Style::default().fg(Color::Yellow),
            )];
            spans.extend([
                Span::styled(
                    format!("[{}] ", s.backend),
                    Style::default().fg(Color::Magenta),
                ),
                Span::styled(
                    format!(
                        "{:<w$}",
                        truncate(&project, PROJECT_COL_WIDTH),
                        w = PROJECT_COL_WIDTH
                    ),
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("  {rel}"), Style::default().fg(Color::DarkGray)),
            ]);
            if s.possibly_live {
                spans.push(Span::styled(
                    "  ● live",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            // Nicknamed rows are 3 lines: tags, yellow nickname, then the
            // auto-derived last-message title (dim) for context.
            // Unnicknamed rows are 2 lines: tags + title (white).
            let mut lines = vec![Line::from(spans)];
            if let Some(nick) = nicknames.get(&s.id) {
                lines.push(Line::from(Span::styled(
                    format!("  {nick}"),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::from(Span::styled(
                    format!("  {}", s.title),
                    Style::default().fg(Color::DarkGray),
                )));
            } else {
                lines.push(Line::from(Span::styled(
                    format!("  {}", s.title),
                    Style::default().fg(Color::White),
                )));
            }
            ListItem::new(lines)
        })
        .collect();

    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(" Sessions "))
        .highlight_style(
            Style::default()
                .bg(Color::Blue)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");
    let mut on_screen = ListState::default().with_selected(state.selected().map(|i| i - first));
    f.render_stateful_widget(list, area, &mut on_screen);
}

fn render_preview(
    f: &mut Frame,
    area: Rect,
    sessions: &[&Session],
    state: &ListState,
    nicknames: &HashMap<String, String>,
) {
    let block = Block::default().borders(Borders::ALL).title(" Preview ");
    let inner = block.inner(area);
    f.render_widget(block, area);

    let Some(sel) = state.selected() else { return };
    let Some(s) = sessions.get(sel) else { return };

    let mut lines: Vec<Line> = Vec::new();

    if let Some(nick) = nicknames.get(&s.id) {
        lines.push(Line::from(vec![
            dim("nick:   "),
            Span::styled(
                nick.clone(),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    lines.extend([
        Line::from(vec![
            dim("tool:   "),
            Span::styled(s.backend, Style::default().fg(Color::Magenta)),
        ]),
        Line::from(vec![
            dim("cwd:    "),
            Span::styled(
                s.cwd.display().to_string(),
                Style::default().fg(Color::Green),
            ),
        ]),
        Line::from(vec![
            dim("last:   "),
            Span::raw(format!(
                "{}  ({})",
                s.last_activity.format("%Y-%m-%d %H:%M"),
                relative_time(s.last_activity)
            )),
        ]),
        Line::from(vec![
            dim("msgs:   "),
            Span::raw(s.message_count.to_string()),
        ]),
        Line::from(vec![dim("id:     "), Span::raw(s.id.clone())]),
    ]);

    if s.possibly_live {
        lines.push(Line::from(Span::styled(
            "status: ● recently active — may be running",
            Style::default().fg(Color::Yellow),
        )));
    }
    let (width, height) = (inner.width as usize, inner.height as usize);
    let turn = |t: Role, text: &str, max: usize| match t {
        Role::User => message::render("❯ ", Color::Cyan, text, width, max),
        Role::Assistant => message::render("◆ ", Color::Magenta, text, width, max),
    };

    if !s.first_prompt.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(dim("── initial prompt ──")));
        let max = (height.saturating_sub(lines.len()) / 3).clamp(2, 12);
        lines.extend(turn(Role::User, &s.first_prompt, max));
    }

    // A short conversation still has its first prompt among the recent turns.
    let mut turns = s.preview.as_slice();
    if let Some((first, rest)) = turns.split_first()
        && first.role == Role::User
        && first.text == s.first_prompt
    {
        turns = rest;
    }
    // Newest first, until the pane is full, so the latest is always visible.
    let mut room = height.saturating_sub(lines.len() + 2);
    let mut blocks = Vec::new();
    for t in turns.iter().rev() {
        if room == 0 {
            break;
        }
        let max = match (blocks.is_empty(), turns.len()) {
            (true, 1) => room,
            (true, _) => (room * 2 / 3).max(1),
            _ => PREVIEW_LINES_PER_TURN.min(room),
        };
        let block = turn(t.role, &t.text, max);
        room = room.saturating_sub(block.len() + 1);
        blocks.push(block);
    }
    if !blocks.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(dim("── recent turns ──")));
    }
    for (i, block) in blocks.into_iter().rev().enumerate() {
        if i > 0 {
            lines.push(Line::from(""));
        }
        lines.extend(block);
    }

    f.render_widget(Paragraph::new(lines), inner);
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(2));
    let h = h.min(area.height.saturating_sub(2));
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

fn render_confirm(f: &mut Frame, area: Rect, session: &Session, pids: &[String]) {
    let area = centered(area, 80, (pids.len() as u16 + 11).min(20));
    f.render_widget(Clear, area);

    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(
            "⚠  Session may already be running",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![dim("tool:    "), Span::raw(session.backend)]),
        Line::from(vec![dim("session: "), Span::raw(&session.id)]),
        Line::from(vec![
            dim("cwd:     "),
            Span::raw(session.cwd.display().to_string()),
        ]),
        Line::from(""),
        Line::from(dim("matching processes:")),
    ];
    for p in pids {
        lines.push(Line::from(Span::raw(truncate(p, 76))));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Resuming may interleave writes and corrupt the session.",
        Style::default().fg(Color::Red),
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(
            "[y]",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" resume anyway    "),
        Span::styled(
            "[n]",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" cancel"),
    ]));

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Confirm resume ")
        .border_style(Style::default().fg(Color::Yellow));
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

/// "Open in …" picker: hand the selected conversation to a different tool.
/// The target starts a NEW session seeded with the transcript as its first
/// prompt — no reattach, so no live-check is needed.
fn render_openin(
    f: &mut Frame,
    area: Rect,
    session: &Session,
    targets: &[&'static str],
    sel: usize,
) {
    let area = centered(area, 64, (targets.len() as u16 + 8).min(20));
    f.render_widget(Clear, area);

    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(
            "Open this conversation in…",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            dim("  from: "),
            Span::raw(format!(
                "[{}] {}",
                session.backend,
                truncate(&session.title, 40)
            )),
        ]),
        Line::from(""),
    ];

    for (i, t) in targets.iter().enumerate() {
        let marker = if i == sel { "▶ " } else { "  " };
        let style = if i == sel {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };
        lines.push(Line::from(Span::styled(format!("{marker}{t}"), style)));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(dim(
        "starts a NEW session there, seeded with the transcript",
    )));

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Open in… ")
        .border_style(Style::default().fg(Color::Cyan));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_nickname_input(f: &mut Frame, area: Rect, session_id: &str, buf: &str) {
    let area = centered(area, 62, 8);
    f.render_widget(Clear, area);
    let lines = vec![
        Line::from(Span::styled(
            "Set session nickname:",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![
            dim("  id:    "),
            Span::styled(
                truncate(session_id, 44),
                Style::default().fg(Color::DarkGray),
            ),
        ]),
        Line::from(vec![
            dim("  name:  "),
            Span::styled(
                format!("{buf}_"),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Enter save · Esc cancel · (empty = remove nickname)",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Nickname ")
        .border_style(Style::default().fg(Color::Yellow));
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_help(f: &mut Frame, area: Rect) {
    let area = centered(area, 70, 27);
    f.render_widget(Clear, area);

    let k = |key: &'static str, desc: &'static str| -> Line<'static> {
        Line::from(vec![
            Span::styled(
                format!("  {key:<12}"),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(desc),
        ])
    };
    let section = |name: &'static str| -> Line<'static> {
        Line::from(Span::styled(
            name,
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ))
    };

    let lines = vec![
        section("Navigation"),
        k("↑ / k", "up"),
        k("↓ / j", "down"),
        k("g / Home", "jump to top"),
        k("G / End", "jump to bottom"),
        k("PgUp / PgDn", "page up / down (10 rows)"),
        Line::from(""),
        section("Actions"),
        k("Enter", "resume selected session (with live-check)"),
        k(
            "o / →",
            "open in… — continue this conversation in another tool",
        ),
        k("y", "yank last user prompt to the system clipboard"),
        k("v", "view session turns in agx (requires `agx` on PATH)"),
        k(
            "b",
            "toggle bookmark (★ marker, persists in ~/.ccr/bookmarks.json)",
        ),
        k(
            "n",
            "set nickname — shown in yellow instead of last message",
        ),
        k(
            "/",
            "search — space-separated keywords, all must match; any field",
        ),
        k("? / F1", "this help"),
        k("q / Esc", "quit"),
        Line::from(""),
        section("Indicators"),
        k("[tool]", "which CLI assistant owns the session"),
        k("● live", "modified < 5 min ago — may be running"),
        Line::from(""),
        Line::from(Span::styled(
            "Text is plain terminal output: select and copy",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "with your terminal's native selection. `open in…`",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "starts a fresh session seeded with the transcript.",
            Style::default().fg(Color::DarkGray),
        )),
    ];

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Help — ccr ")
        .border_style(Style::default().fg(Color::Cyan));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn sess(id: &str) -> Session {
        Session::new("claude", id.into(), "/proj".into(), "<test>".into())
    }

    fn turn(role: Role, text: &str) -> crate::session::Turn {
        let text = text.into();
        crate::session::Turn { role, text }
    }

    /// The whole screen, one string per row.
    fn screen(sessions: &[Session], state: &mut ListState, w: u16, h: u16) -> Vec<String> {
        let visible: Vec<&Session> = sessions.iter().collect();
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let none = (HashSet::new(), HashMap::new());
        term.draw(|f| ui(f, &visible, state, "", &Mode::List, &none.0, &none.1, None))
            .unwrap();
        let cells = term.backend().buffer().content();
        cells
            .chunks(w as usize)
            .map(|row| row.iter().map(|c| c.symbol()).collect())
            .collect()
    }

    #[test]
    fn preview_shows_the_initial_prompt_and_always_the_newest_turn() {
        let mut s = sess("a");
        s.push(turn(Role::User, "the very first request"), true);
        for i in 0..30 {
            let text = format!("reply {i}. {}", "words and more words ".repeat(30));
            s.push(turn(Role::Assistant, &text), true);
        }
        for h in [24, 40, 60] {
            let mut state = ListState::default().with_selected(Some(0));
            let rows = screen(std::slice::from_ref(&s), &mut state, 140, h);
            let at = |needle: &str| rows.iter().position(|r| r.contains(needle));
            let first = at("❯ the very first request").expect("initial prompt");
            assert!(at("── initial prompt ──").unwrap() < first);
            assert!(first < at("── recent turns ──").unwrap());
            assert!(at("── recent turns ──") < at("◆ reply 29."));
            // Borders intact, key hints on their own row below them.
            assert!(rows[2].contains(" Sessions ") && rows[2].contains(" Preview "));
            assert!(rows.last().unwrap().contains("Enter resume"));
        }
    }

    #[test]
    fn list_scrolls_to_keep_the_selection_visible() {
        let mut sessions: Vec<Session> = (0..100).map(|i| sess(&i.to_string())).collect();
        for (i, s) in sessions.iter_mut().enumerate() {
            s.title = format!("title-{i}-");
        }
        let mut state = ListState::default();
        for sel in [0, 5, 50, 99, 98, 60, 0] {
            state.select(Some(sel));
            let rows = screen(&sessions, &mut state, 100, 24);
            let row = rows.iter().position(|r| r.contains("▶")).unwrap();
            assert!(rows[row + 1].contains(&format!("title-{sel}-")));
        }
    }

    #[test]
    fn openin_targets_excludes_owning_backend() {
        let backends = crate::backends::all();
        let names: Vec<&str> = backends.iter().map(|b| b.name()).collect();
        assert!(names.len() >= 2, "test assumes several registered backends");
        for own in &names {
            let targets = openin_targets(&backends, own);
            assert!(!targets.is_empty());
            assert!(!targets.contains(own));
            for other in &names {
                if other != own {
                    assert!(targets.contains(other), "{other} missing for own={own}");
                }
            }
        }
    }

    #[test]
    fn move_sel_clamps_to_bounds() {
        let mut state = ListState::default();
        let s = sess("x");
        let refs: Vec<&Session> = vec![&s, &s, &s];
        move_sel(&mut state, &refs, 2);
        assert_eq!(state.selected(), Some(2));
        move_sel(&mut state, &refs, 5);
        assert_eq!(state.selected(), Some(2));
        move_sel(&mut state, &refs, -10);
        assert_eq!(state.selected(), Some(0));
    }

    #[test]
    fn move_sel_is_noop_on_empty_list() {
        let mut state = ListState::default();
        let empty: Vec<&Session> = Vec::new();
        move_sel(&mut state, &empty, 1);
        assert_eq!(state.selected(), None);
    }
}
