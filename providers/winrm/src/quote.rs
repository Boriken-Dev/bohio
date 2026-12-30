// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A program's arguments as the one string Windows starts it with, read back by `CommandLineToArgvW` and the C runtime
//! as the same arguments.

/// `argument` as one argument of a command line.
fn quote(argument: &str, line: &mut String) {
    if !argument.is_empty() && !argument.contains([' ', '\t', '\n', '\u{b}', '"']) {
        line.push_str(argument);
        return;
    }
    line.push('"');
    let mut slashes = 0;
    for character in argument.chars() {
        match character {
            '\\' => slashes += 1,
            // Backslashes before a quote are read in pairs, and one more makes the quote a character.
            '"' => {
                line.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        line.push(character);
    }
    // The closing quote must stay one.
    line.extend(std::iter::repeat_n('\\', slashes));
    line.push('"');
}

/// The arguments after the program's name.
pub(crate) fn line(arguments: &[String]) -> String {
    let mut line = String::new();
    for (at, argument) in arguments.iter().enumerate() {
        if at > 0 {
            line.push(' ');
        }
        quote(argument, &mut line);
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(argument: &str) -> String {
        line(&[argument.to_owned()])
    }

    #[test]
    fn what_needs_no_quotes_is_left_as_it_is() {
        for plain in ["abc", "a\\b", "c:\\x\\", "$HOME;&|<>^%", "é"] {
            assert_eq!(one(plain), plain);
        }
    }

    #[test]
    fn quotes_and_backslashes_are_read_back() {
        assert_eq!(one(""), "\"\"");
        assert_eq!(one("a b"), "\"a b\"");
        assert_eq!(one("a\"b"), "\"a\\\"b\"");
        assert_eq!(one("a\\\"b"), "\"a\\\\\\\"b\"");
        assert_eq!(one("a b\\"), "\"a b\\\\\"");
        assert_eq!(one("a\\\\b c"), "\"a\\\\b c\"");
    }

    #[test]
    fn arguments_are_separated_by_one_space() {
        let arguments = ["/d".to_owned(), String::new(), "x y".to_owned()];
        assert_eq!(line(&arguments), "/d \"\" \"x y\"");
    }
}
