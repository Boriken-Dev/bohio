//! What the parser does not keep: the bytes before the document, each line's ending, and whether
//! the last line has one.

use std::collections::HashMap;

/// `text` split into what the parser is not given (a byte-order mark and a `#!` line naming the
/// format, which must stay first) and the rest.
pub(super) fn split_head(text: &str) -> (&str, &str) {
    let mark = if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let end = if text[mark..].starts_with("#!") {
        text[mark..]
            .find('\n')
            .map_or(text.len(), |at| mark + at + 1)
    } else {
        mark
    };
    text.split_at(end)
}

/// A line without its ending, and the ending.
fn lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.split_inclusive('\n').map(|line| {
        let content = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
            .unwrap_or(line);
        (content, &line[content.len()..])
    })
}

/// `edited` with the endings its lines have in `original`, and for a line that is new the one most
/// lines there have.
pub(super) fn restore(original: &str, edited: &str) -> String {
    let old: Vec<(&str, &str)> = lines(original).collect();
    let new: Vec<(&str, &str)> = lines(edited).collect();
    let carriage = old.iter().filter(|(_, ending)| *ending == "\r\n").count();
    let usual = if carriage * 2 > old.len() {
        "\r\n"
    } else {
        "\n"
    };
    let common = |(one, two): &(&(&str, &str), &(&str, &str))| one.0 == two.0;
    let first = old.iter().zip(&new).take_while(common).count();
    let last = old[first..]
        .iter()
        .rev()
        .zip(new[first..].iter().rev())
        .take_while(common)
        .count();
    // Between the first and the last change, a line is the next one that reads the same.
    let mut places: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, (content, _)) in old.iter().enumerate().take(old.len() - last).skip(first) {
        places.entry(content).or_default().push(index);
    }
    let mut next = first;
    let mut out = String::with_capacity(edited.len() + old.len());
    for (index, (content, ending)) in new.iter().enumerate() {
        let same = if index < first {
            Some(index)
        } else if index >= new.len() - last {
            Some(old.len() - (new.len() - index))
        } else {
            let found = places
                .get(content)
                .and_then(|at| at.get(at.partition_point(|place| *place < next)).copied());
            if let Some(place) = found {
                next = place + 1;
            }
            // With no line more or fewer, a changed one is in the place of the one it was.
            found.or((new.len() == old.len()).then_some(index))
        };
        out.push_str(content);
        out.push_str(match same.map(|place| old[place].1) {
            _ if ending.is_empty() => "",
            Some("") | None => usual,
            Some(kept) => kept,
        });
    }
    // A file whose last line has no ending keeps it so.
    if old.last().is_some_and(|(_, ending)| ending.is_empty()) {
        let end = lines(&out).last().map_or(0, |(_, ending)| ending.len());
        out.truncate(out.len() - end);
    }
    out
}
