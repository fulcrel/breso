//! Bounded terminal tail extraction for Mission Control / live wall previews.
//!
//! Reads only the bottom rows of an `alacritty_terminal` grid instead of walking the full
//! scrollback history, and keeps ANSI styling as lightweight spans so UI layers can render
//! colored previews without locking the terminal on the UI thread.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::Term;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

/// Hard upper bound for tail extraction (matches the previous `tail_plain_text` clamp).
pub const MAX_PREVIEW_LINES: usize = 500;

/// Maximum number of bottom-up rows scanned while trimming trailing blank rows.
/// Keeps worst-case work bounded even on an all-blank 10k-row scrollback.
const MAX_BLANK_SCAN_ROWS: usize = 1024;

/// One styled run of text inside a terminal row. Colors are raw `alacritty_terminal` colors,
/// resolved by the UI layer against the active palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TailSpan {
    pub text: String,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub inverse: bool,
}

/// Styled tail lines, top-to-bottom, with trailing blank rows removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalPreview {
    pub lines: Vec<Vec<TailSpan>>,
}

impl TerminalPreview {
    pub fn plain_lines(&self) -> Vec<String> {
        self.lines
            .iter()
            .map(|spans| {
                let mut line = String::new();
                for span in spans {
                    line.push_str(&span.text);
                }
                line
            })
            .collect()
    }

    pub fn plain_text(&self) -> String {
        self.plain_lines().join("\n")
    }

    #[allow(dead_code)] // public helper used by callers/tests
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// Extract at most `max_lines` trailing non-empty lines from the terminal grid, scanning
/// upward from the bottom row. `max_cols` caps the columns inspected per row (`None` = full width);
/// when a row is trimmed to fit, leading indentation is skipped and an ellipsis marks overflow.
pub fn capture_tail<T: EventListener>(
    term: &Term<T>,
    max_lines: usize,
    max_cols: Option<usize>,
) -> TerminalPreview {
    let max_lines = max_lines.clamp(1, MAX_PREVIEW_LINES);
    let grid = term.grid();
    let bottom = grid.bottommost_line().0;
    let top = grid.topmost_line().0;
    let grid_cols = grid.columns();
    let width = max_cols
        .map(|cols| cols.min(grid_cols))
        .unwrap_or(grid_cols);
    let trim_leading = max_cols.is_some();

    let scan_budget = MAX_BLANK_SCAN_ROWS + max_lines;
    let mut collected: Vec<Vec<TailSpan>> = Vec::with_capacity(max_lines);
    let mut saw_content = false;
    let mut scanned = 0usize;
    let mut line_i = bottom;

    while line_i >= top && scanned < scan_budget {
        scanned += 1;
        let row = &grid[Line(line_i)];
        if row_has_content(row, 0, grid_cols) {
            saw_content = true;
            collected.push(row_spans(row, 0, grid_cols, width, trim_leading));
        } else if saw_content {
            collected.push(Vec::new());
        }
        if collected.len() >= max_lines {
            break;
        }
        line_i -= 1;
    }

    // Rows were gathered bottom-up; present top-to-bottom.
    collected.reverse();
    if collected.len() > max_lines {
        collected.drain(0..collected.len() - max_lines);
    }
    TerminalPreview { lines: collected }
}

fn cell_is_blank(cell: &alacritty_terminal::term::cell::Cell) -> bool {
    cell.flags
        .intersects(Flags::WIDE_CHAR_SPACER | Flags::HIDDEN)
        || cell.c == ' '
}

fn row_has_content(
    row: &alacritty_terminal::grid::Row<alacritty_terminal::term::cell::Cell>,
    from: usize,
    to: usize,
) -> bool {
    (from..to).any(|col| !cell_is_blank(&row[Column(col)]))
}

fn row_spans(
    row: &alacritty_terminal::grid::Row<alacritty_terminal::term::cell::Cell>,
    _from: usize,
    grid_cols: usize,
    width: usize,
    trim_leading: bool,
) -> Vec<TailSpan> {
    let mut start = 0;
    if trim_leading {
        while start < grid_cols && cell_is_blank(&row[Column(start)]) {
            start += 1;
        }
    }
    let end = (start + width).min(grid_cols);
    let mut spans: Vec<TailSpan> = Vec::new();
    for col in start..end {
        let cell = &row[Column(col)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) || cell.flags.contains(Flags::HIDDEN) {
            continue;
        }
        let bold = cell.flags.contains(Flags::BOLD);
        let dim = cell.flags.contains(Flags::DIM);
        let inverse = cell.flags.contains(Flags::INVERSE);
        let same_style = spans.last().is_some_and(|last| {
            last.fg == cell.fg
                && last.bg == cell.bg
                && last.bold == bold
                && last.dim == dim
                && last.inverse == inverse
        });
        if same_style {
            if let Some(last) = spans.last_mut() {
                last.text.push(cell.c);
            }
        } else {
            spans.push(TailSpan {
                text: cell.c.to_string(),
                fg: cell.fg,
                bg: cell.bg,
                bold,
                dim,
                inverse,
            });
        }
    }

    if end < grid_cols && row_has_content(row, end, grid_cols) {
        if let Some(last) = spans.last_mut() {
            last.text.push('…');
        } else {
            spans.push(TailSpan {
                text: "…".to_string(),
                fg: Color::Named(NamedColor::Foreground),
                bg: Color::Named(NamedColor::Background),
                bold: false,
                dim: true,
                inverse: false,
            });
        }
    }

    // Trim trailing whitespace so blank tails never inflate preview rows.
    while let Some(last) = spans.last_mut() {
        let trimmed_len = last.text.trim_end().len();
        if trimmed_len == 0 {
            spans.pop();
        } else {
            if trimmed_len < last.text.len() {
                last.text.truncate(trimmed_len);
            }
            break;
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::Event;
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::term::Config as TermConfig;
    use alacritty_terminal::vte::ansi::{NamedColor, Processor};

    struct DummyListener;

    impl EventListener for DummyListener {
        fn send_event(&self, _event: Event) {}
    }

    #[derive(Clone, Copy)]
    struct TestSize {
        cols: usize,
        rows: usize,
    }

    impl Dimensions for TestSize {
        fn total_lines(&self) -> usize {
            self.rows
        }
        fn screen_lines(&self) -> usize {
            self.rows
        }
        fn columns(&self) -> usize {
            self.cols
        }
    }

    fn make_term(cols: usize, rows: usize, history: usize, input: &[u8]) -> Term<DummyListener> {
        let mut term = Term::new(
            TermConfig {
                scrolling_history: history,
                ..TermConfig::default()
            },
            &TestSize { cols, rows },
            DummyListener,
        );
        let mut processor: Processor = Processor::new();
        processor.advance(&mut term, input);
        term
    }

    #[test]
    fn capture_tail_reads_last_lines_from_large_scrollback() {
        let mut input = Vec::new();
        for i in 0..60 {
            input.extend_from_slice(format!("line-{i}\r\n").as_bytes());
        }
        let term = make_term(20, 5, 1000, &input);
        let preview = capture_tail(&term, 3, None);
        assert_eq!(preview.plain_lines(), vec!["line-57", "line-58", "line-59"]);
    }

    #[test]
    fn capture_tail_trims_trailing_blank_rows_and_caps_columns() {
        let term = make_term(40, 5, 100, b"hello world\r\n");
        let preview = capture_tail(&term, 4, Some(5));
        assert_eq!(preview.plain_lines(), vec!["hello…"]);

        let empty = make_term(10, 4, 100, b"");
        assert!(capture_tail(&empty, 4, None).is_empty());
    }

    #[test]
    fn capture_tail_trims_deep_indentation_when_column_capped() {
        let input = format!("{}deep value\r\n", " ".repeat(30));
        let term = make_term(60, 4, 20, input.as_bytes());
        let preview = capture_tail(&term, 2, Some(10));
        assert_eq!(preview.plain_lines(), vec!["deep value"]);
    }

    #[test]
    fn capture_tail_scans_beyond_512_blank_rows() {
        let mut input = Vec::from("older output\r\n".as_bytes());
        for _ in 0..700 {
            input.extend_from_slice(b"\r\n");
        }
        let term = make_term(20, 5, 1500, &input);
        let preview = capture_tail(&term, 2, None);
        let lines = preview.plain_lines();
        assert!(
            lines.contains(&"older output".to_string()),
            "lines: {lines:?}"
        );
    }

    #[test]
    fn capture_tail_skips_hidden_cells() {
        let term = make_term(30, 4, 20, b"vis \x1b[8msecret\x1b[0m end\r\n");
        let lines = capture_tail(&term, 2, None).plain_lines();
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].contains("secret"), "lines: {lines:?}");
        assert!(lines[0].contains("vis"));
        assert!(lines[0].contains("end"));
    }

    #[test]
    fn capture_tail_keeps_styles_and_wide_chars() {
        let term = make_term(20, 4, 100, "\x1b[1;32mBreso\x1b[0m 中文".as_bytes());
        let preview = capture_tail(&term, 4, None);
        let lines = preview.plain_lines();
        assert_eq!(lines, vec!["Breso 中文"]);
        let first = &preview.lines[0][0];
        assert_eq!(first.text, "Breso");
        assert!(first.bold);
        assert_eq!(first.fg, Color::Named(NamedColor::Green));
    }
}
