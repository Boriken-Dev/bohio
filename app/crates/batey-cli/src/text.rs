//! Words of others, made safe to print: a machine, an app or a record may hold what moves a terminal.

/// `text` on one line, with nothing in it that a terminal acts on or that turns the reading direction.
pub(crate) fn clean(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' | '\t' => Some(' '),
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => None,
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// [`clean`], keeping the line breaks.
pub(crate) fn lines(text: &str) -> String {
    let lines: Vec<String> = text.lines().map(clean).collect();
    lines.join("\n")
}

/// `rows` in columns wide enough for each, two spaces apart.
pub(crate) fn table(rows: &[Vec<String>]) -> String {
    let mut widths = Vec::new();
    for row in rows {
        widths.resize(widths.len().max(row.len()), 0);
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut out = String::new();
    for row in rows {
        let mut line = String::new();
        for (cell, width) in row.iter().zip(&widths) {
            let padding = width - cell.chars().count() + 2;
            line.push_str(cell);
            line.extend(std::iter::repeat_n(' ', padding));
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_terminal_acts_on_is_taken_out() {
        assert_eq!(clean("a\u{1b}[2Jb\r\nc\u{202e}"), "a[2Jb c");
        assert_eq!(lines("a\u{7}\nb"), "a\nb");
    }

    #[test]
    fn a_table_has_columns() {
        let row = |cells: &[&str]| cells.iter().map(ToString::to_string).collect();
        let rows = [row(&["a", "b"]), row(&["long", ""])];
        assert_eq!(table(&rows), "a     b\nlong\n");
    }
}
