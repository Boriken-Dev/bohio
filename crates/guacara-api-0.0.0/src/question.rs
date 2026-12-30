//! Text of an item, of a provider or of another program, made fit for a question a person answers: a title that breaks
//! the line or turns the direction of the text could make the question read as another one, and a long one could push
//! the rest of it out of sight.

use alloc::string::String;
use alloc::vec::Vec;

/// The most characters of an item's title or of a host in a question.
pub const MAX_TEXT: usize = 200;
/// The most entries of a list (hosts, fields) in a question; the rest is counted.
pub const MAX_LISTED: usize = 5;

/// `text` on one line: without control, format, blank, line and paragraph separator characters, trimmed, and at most `most`
/// characters (one or more), the last of them `…` when something was cut.
#[must_use]
pub fn plain(text: &str, most: usize) -> String {
    let mut kept: String = text
        .chars()
        .filter(|c| !c.is_control() && !is_hidden(*c))
        .skip_while(|c| c.is_whitespace())
        .take(most.saturating_add(1))
        .collect();
    if let Some((cut, _)) = kept.char_indices().nth(most.saturating_sub(1))
        && kept.chars().count() > most
    {
        kept.truncate(cut);
        kept.push('…');
    }
    kept.truncate(kept.trim_end().len());
    kept
}

/// The first `most` of `all`, each as [`plain`] makes it with `length`, and how many more there are. One with nothing
/// to read in it is only counted.
#[must_use]
pub fn first_few<T: AsRef<str>>(all: &[T], most: usize, length: usize) -> (Vec<String>, u32) {
    let shown: Vec<String> = all
        .iter()
        .map(|text| plain(text.as_ref(), length))
        .filter(|text| !text.is_empty())
        .take(most)
        .collect();
    let more = u32::try_from(all.len() - shown.len()).unwrap_or(u32::MAX);
    (shown, more)
}

/// The site a login is saved for, as a question names it: `text` without what a browser does not match it by (a user name
/// before an `@`, a path, a query), so that none of it can stand where the host is looked for. A scheme stays, since
/// `http://` lets a page that is not encrypted be filled in. A long one keeps its end, which says whose it is.
#[must_use]
pub fn site(text: &str, most: usize) -> String {
    let text = plain(text, usize::MAX);
    let is_scheme = |name: &str| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    };
    let (scheme, rest) = match text.split_once("://") {
        Some((scheme, rest)) if is_scheme(scheme) => (Some(scheme), rest),
        _ => (None, text.as_str()),
    };
    let ends = ['/', '\\', '?', '#'];
    let rest = rest.trim_start_matches(['/', '\\']);
    let rest = rest.split(ends).next().unwrap_or_default();
    let host = rest.rsplit('@').next().unwrap_or_default().trim();
    if host.is_empty() {
        return plain(&text, most);
    }
    let long = host.chars().count();
    let host: String = if long > most {
        let end = host.chars().skip(long - most.saturating_sub(1));
        core::iter::once('…').chain(end).collect()
    } else {
        host.into()
    };
    match scheme {
        Some(scheme) => alloc::format!("{}://{host}", plain(scheme, 20)),
        None => host,
    }
}

/// Whether `c` is of the category format (Cf), a line or paragraph separator, a letter or mark that draws nothing, or in
/// a block Unicode keeps for characters nobody sees.
const fn is_hidden(c: char) -> bool {
    matches!(c,
        '\u{ad}'
        | '\u{34f}'
        | '\u{600}'..='\u{605}'
        | '\u{61c}'
        | '\u{6dd}'
        | '\u{70f}'
        | '\u{890}'..='\u{891}'
        | '\u{8e2}'
        | '\u{115f}'..='\u{1160}'
        | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{2800}'
        | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}'
        | '\u{ffa0}'
        | '\u{fff0}'..='\u{fffb}'
        | '\u{110bd}'
        | '\u{110cd}'
        | '\u{13430}'..='\u{1343f}'
        | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d159}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    #[test]
    fn text_stays_on_one_line_and_in_one_direction() {
        for hidden in [
            '\n',
            '\r',
            '\t',
            '\0',
            '\u{1b}',
            '\u{85}',
            '\u{ad}',
            '\u{61c}',
            '\u{180e}',
            '\u{200b}',
            '\u{200e}',
            '\u{200f}',
            '\u{2028}',
            '\u{2029}',
            '\u{202a}',
            '\u{202e}',
            '\u{2060}',
            '\u{2066}',
            '\u{2069}',
            '\u{206f}',
            '\u{feff}',
            '\u{fff9}',
            '\u{34f}',
            '\u{115f}',
            '\u{17b4}',
            '\u{180b}',
            '\u{2800}',
            '\u{3164}',
            '\u{fe0f}',
            '\u{ffa0}',
            '\u{1d159}',
            '\u{e0100}',
            '\u{e0041}',
        ] {
            let text: String = ['a', hidden, 'b'].into_iter().collect();
            assert_eq!(plain(&text, 10), "ab", "{hidden:?}");
        }
        assert_eq!(
            plain("  Correo de José 日本 العربية ", 99),
            "Correo de José 日本 العربية"
        );
        assert_eq!(plain("\u{200b}\u{2028} ", 5), "");
        assert_eq!(
            plain("\u{3164}\u{2800}", 5),
            "",
            "a name of blank letters is none"
        );
    }

    #[test]
    fn text_that_is_cut_says_so() {
        assert_eq!(plain("abcde", 5), "abcde");
        assert_eq!(plain("abcdef", 5), "abcd…");
        assert_eq!(plain("ñññ", 2), "ñ…");
        assert_eq!(plain("  \u{200b} abc", 3), "abc");
    }

    #[test]
    fn a_site_is_named_by_its_host_whatever_stands_around_it() {
        let long = alloc::format!("https://evil.example/{}bank.example", "a/".repeat(300));
        for (saved, named) in [
            ("mail.example", "mail.example"),
            (" mail.example:8443/login ", "mail.example:8443"),
            ("http://nas/", "http://nas"),
            (long.as_str(), "https://evil.example"),
            ("https://bank.example@evil.example/", "https://evil.example"),
            (
                "https://evil.example\\@bank.example",
                "https://evil.example",
            ),
            ("https:///evil.example/bank.example", "https://evil.example"),
            ("evil.example/?to=https://bank.example", "evil.example"),
            ("evil.example#bank.example", "evil.example"),
            ("[2001:db8::7]:8443", "[2001:db8::7]:8443"),
            ("ev\u{200b}il.example", "evil.example"),
            ("///", "///"),
            ("\u{200b}", ""),
        ] {
            assert_eq!(site(saved, 40), named, "{saved:?}");
        }
        let padded = alloc::format!("{}.evil.example", "bank.example.".repeat(20));
        let named = site(&padded, 20);
        assert!(named.starts_with('…') && named.ends_with(".evil.example"));
        assert_eq!(named.chars().count(), 20);
    }

    #[test]
    fn a_list_gives_its_first_few_and_counts_the_rest() {
        assert_eq!(
            first_few(&["a", "b"], 5, 9),
            (vec!["a".into(), "b".into()], 0)
        );
        let (shown, more) = first_few(&["a\u{2028}", "\u{200b}", "bcd", "c", "d"], 2, 2);
        assert_eq!((shown, more), (vec!["a".into(), "b…".into()], 3));
        assert_eq!(first_few::<&str>(&[], 5, 9), (vec![], 0));
    }
}
