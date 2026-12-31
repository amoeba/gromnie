//! Which names characters can have.
//!
//! The retail client applies these rules itself (`ACCharGenData::FormatName`)
//! and drops whatever breaks them. Other clients don't have to, so the server
//! checks them again.

pub(crate) const MAX_LENGTH: usize = 32;

/// `name` the way that the retail client would write it, or `None` if it would
/// change more than the case and the spaces around it.
pub(crate) fn format_character_name(name: &str) -> Option<String> {
    let name = name.trim_matches(' ').as_bytes();
    if name.is_empty() || name.len() > MAX_LENGTH || !separators_are_valid(name) {
        return None;
    }
    let mut name = name.to_vec();
    fix_case(&mut name);
    String::from_utf8(name).ok()
}

/// Whether `name` could be one for something else than a character: it follows
/// the same rules, except for the case.
pub(crate) fn has_valid_characters(name: &str, max_length: usize) -> bool {
    let name = name.as_bytes();
    !name.is_empty() && name.len() <= max_length && separators_are_valid(name)
}

/// Whether `name` is letters, and separators that are where they can be.
fn separators_are_valid(name: &[u8]) -> bool {
    let is_letter = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_alphabetic);
    (0..name.len()).all(|i| {
        let previous = i.checked_sub(1).and_then(|i| name.get(i));
        let next = name.get(i + 1);
        match name[i] {
            b' ' => previous != Some(&b' '),
            b'-' => is_letter(previous) && is_letter(next),
            b'\'' => {
                is_letter(previous) || (previous.is_some_and(|b| *b != b'\'') && is_letter(next))
            }
            byte => byte.is_ascii_alphabetic(),
        }
    })
}

/// Capitalize the first letter and make the others lowercase, except where
/// players get to choose: at the start of later words and after some prefixes.
fn fix_case(name: &mut [u8]) {
    const PREFIXES: [&[u8]; 10] = [
        b"Mac", b"Mc", b"Fitz", b"Von", b"Van", b"De", b"Di", b"Du", b"Le", b"La",
    ];
    let mut start = 0;
    for word in name.split_mut(|byte| !byte.is_ascii_alphabetic()) {
        let first = start == 0;
        start += word.len() + 1;
        let is_numeral = word.iter().all(|byte| b"IVX".contains(byte));
        if is_numeral {
            continue;
        }
        let prefix = PREFIXES.iter().find(|prefix| {
            word.get(..prefix.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        });
        let chosen = prefix.map(|prefix| prefix.len());
        for (i, byte) in word.iter_mut().enumerate() {
            if i == 0 {
                if first {
                    byte.make_ascii_uppercase();
                }
            } else if Some(i) != chosen {
                byte.make_ascii_lowercase();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_break_the_rules_are_refused() {
        let too_long = "a".repeat(MAX_LENGTH + 1);
        for name in [
            "",
            " ",
            "Bob2",
            "+Bob",
            "Bob_",
            "Zoë",
            "Bob\n",
            "Bob\0",
            "日本", // Characters
            "Bob  Bold",
            "Bob--Bold",
            "O''Neil", // Repeated separators
            "-Bob",
            "Bob-",
            "Bob -Bold",
            "Bob- Bold", // Hyphens join letters
            "'Bob",
            "Bob ' Bold", // Apostrophes go with a letter
            &too_long,
        ] {
            assert_eq!(format_character_name(name), None, "{name:?}");
        }
    }

    #[test]
    fn names_are_written_like_the_retail_client_does() {
        let longest = format!("A{}", "a".repeat(MAX_LENGTH - 1));
        for (name, expected) in [
            ("Bob", "Bob"),
            (" bob ", "Bob"),
            ("BOB", "Bob"),
            ("X", "X"),
            (&longest, &longest),
            // Later words keep the case of their first letter.
            ("bob the BOLD", "Bob the Bold"),
            ("mary-ANN", "Mary-Ann"),
            ("o'NEIL", "O'Neil"),
            ("Chris' Friend", "Chris' Friend"),
            ("Dar 'Tok", "Dar 'Tok"),
            // So does the letter after some prefixes.
            ("macARTHUR", "MacArthur"),
            ("mcCOY", "McCoy"),
            ("fitzGERALD", "FitzGerald"),
            ("Eva vanHALEN", "Eva vanHalen"),
            ("Mac", "Mac"),
            // Roman numerals stay.
            ("Bob VIII", "Bob VIII"),
            ("Bob viii", "Bob viii"),
        ] {
            assert_eq!(
                format_character_name(name).as_deref(),
                Some(expected),
                "{name:?}"
            );
        }
    }
}
