//! Turns one chat message into terminal lines: light Markdown, wrapped at
//! words, continuation lines aligned under the text.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

type Cell = (char, Style);

/// `text` behind a coloured `marker`, at most `max` lines of `width` columns.
/// Ends in `…` when something was left out.
pub fn render(
    marker: &'static str,
    color: Color,
    text: &str,
    width: usize,
    max: usize,
) -> Vec<Line<'static>> {
    let gutter = Span::raw(marker).width();
    let mut rows = Vec::new();
    let mut code = false;
    for raw in text.lines() {
        // One row too many tells us that something has to be cut.
        if rows.len() > max {
            break;
        }
        // A pasted log can be one line of megabytes; only its start is shown.
        let raw: String = raw.chars().take((max + 1) * width * 2).collect();
        let line = raw.replace('\t', "  ");
        let line = line.trim_end();
        let body = line.trim_start();
        if body.starts_with("```") {
            code = !code;
            continue;
        }
        // Blank lines and table rules cost space and say nothing.
        if body.is_empty() || body.chars().all(|c| "|-: ".contains(c)) && body.contains("--") {
            continue;
        }
        let (cells, hang) = if code {
            let style = Style::default().fg(Color::Cyan);
            (cells(line, style), 0)
        } else {
            markdown(line)
        };
        wrap(cells, width.saturating_sub(gutter), hang, &mut rows);
    }
    if rows.len() > max {
        rows.truncate(max);
        if let Some(last) = rows.last_mut() {
            while cells_width(last) + gutter + 1 > width && last.pop().is_some() {}
            last.push(('…', Style::default().fg(Color::DarkGray)));
        }
    }
    let marker_style = Style::default().fg(color).add_modifier(Modifier::BOLD);
    rows.into_iter()
        .enumerate()
        .map(|(i, row)| {
            let mut spans = vec![if i == 0 {
                Span::styled(marker, marker_style)
            } else {
                Span::raw(" ".repeat(gutter))
            }];
            for run in row.chunk_by(|a, b| a.1 == b.1) {
                let text: String = run.iter().map(|c| c.0).collect();
                spans.push(Span::styled(text, run[0].1));
            }
            Line::from(spans)
        })
        .collect()
}

/// Control characters would garble the terminal.
fn cells(text: &str, style: Style) -> Vec<Cell> {
    let shown = text.chars().filter(|c| !c.is_control());
    shown.map(|c| (c, style)).collect()
}

fn cells_width(cells: &[Cell]) -> usize {
    cells.iter().map(|c| c.0.width().unwrap_or(0)).sum()
}

/// Style one line; also returns how far its continuation lines are indented.
fn markdown(line: &str) -> (Vec<Cell>, usize) {
    let body = line.trim_start();
    let mut indent = line.len() - body.len();
    if body.starts_with('#') && body.trim_start_matches('#').starts_with(' ') {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        return (inline(body.trim_start_matches('#').trim_start(), bold), 0);
    }
    let mut out = cells(&" ".repeat(indent), Style::default());
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let body = if let Some(item) = body.strip_prefix("- ").or(body.strip_prefix("* ")) {
        out.extend(cells("• ", Style::default().fg(Color::DarkGray)));
        indent += 2;
        item
    } else {
        if digits > 0 && body[digits..].starts_with(". ") {
            indent += digits + 2;
        }
        body
    };
    out.extend(inline(body, Style::default()));
    (out, indent)
}

/// `code` and **bold**, without their markers.
fn inline(mut text: &str, base: Style) -> Vec<Cell> {
    let mut out = Vec::new();
    while let Some(at) = text.find(['`', '*']) {
        out.extend(cells(&text[..at], base));
        text = &text[at..];
        let (mark, style) = if text.starts_with('`') {
            ("`", base.fg(Color::Cyan))
        } else if text.starts_with("**") {
            ("**", base.add_modifier(Modifier::BOLD))
        } else {
            out.extend(cells("*", base));
            text = &text[1..];
            continue;
        };
        let rest = &text[mark.len()..];
        match rest.find(mark).filter(|end| *end > 0) {
            Some(end) if mark == "**" => {
                out.extend(inline(&rest[..end], style));
                text = &rest[end + mark.len()..];
            }
            Some(end) => {
                out.extend(cells(&rest[..end], style));
                text = &rest[end + mark.len()..];
            }
            None => {
                out.extend(cells(mark, base));
                text = rest;
            }
        }
    }
    out.extend(cells(text, base));
    out
}

fn wrap(mut cells: Vec<Cell>, width: usize, hang: usize, out: &mut Vec<Vec<Cell>>) {
    // Too narrow for an indent: use every column for text.
    let hang = if hang * 2 > width { 0 } else { hang };
    loop {
        let (mut used, mut space, mut cut) = (0, None, cells.len());
        for (i, (c, _)) in cells.iter().enumerate() {
            used += c.width().unwrap_or(0);
            if *c == ' ' {
                // Leading indentation is not a place to break.
                space = cells[..i].iter().any(|c| c.0 != ' ').then_some(i).or(space);
            }
            if used > width {
                cut = space.filter(|s| *s > hang).unwrap_or(i).max(1);
                break;
            }
        }
        if cut == cells.len() {
            out.push(cells);
            return;
        }
        let rest = cells.split_off(cut);
        out.push(cells);
        let rest = rest.into_iter().skip_while(|c| c.0 == ' ');
        cells = vec![(' ', Style::default()); hang];
        cells.extend(rest);
        if cells.len() == hang {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str, width: usize, max: usize) -> Vec<String> {
        let lines = render("◆ ", Color::Magenta, text, width, max);
        assert!(lines.iter().all(|l| l.width() <= width), "{lines:?}");
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn wraps_at_words_and_aligns_continuation_lines() {
        assert_eq!(
            plain("the quick brown fox", 12, 9),
            ["◆ the quick", "  brown fox"]
        );
        assert_eq!(
            plain("- first item here\n12. twelve is long", 14, 9),
            [
                "◆ • first item",
                "    here",
                "  12. twelve",
                "      is long"
            ]
        );
    }

    #[test]
    fn markdown_markers_become_styles() {
        let l = render("❯ ", Color::Cyan, "## Fix `a_b` **now**, 2 * 3 `", 60, 9);
        assert_eq!(l[0].to_string(), "❯ Fix a_b now, 2 * 3 `");
        let code = l[0].spans.iter().find(|s| s.content == "a_b").unwrap();
        assert_eq!(code.style.fg, Some(Color::Cyan));
        assert_eq!(
            plain("a\n\n```sh\n  **x**\n```\n|--|:-:|\nb", 20, 9),
            ["◆ a", "    **x**", "  b"]
        );
    }

    #[test]
    fn long_messages_end_in_an_ellipsis() {
        assert_eq!(plain("one two three", 7, 2), ["◆ one", "  two…"]);
        assert_eq!(plain("one two", 7, 2), ["◆ one", "  two"]);
        assert_eq!(plain("abcdefghij", 7, 1), ["◆ abcd…"]);
    }

    #[test]
    fn odd_input_never_overflows_or_hangs() {
        for text in [
            "世界世界世界",
            "\u{1b}[31mred",
            "        deep",
            "",
            "**",
            "a\tb",
            "- ",
        ] {
            for width in 4..12 {
                plain(text, width, 5);
            }
        }
        // Narrower than anything fits: only has to return.
        for width in 0..4 {
            render("◆ ", Color::Magenta, "世界 - 12. abc", width, 3);
        }
    }
}
