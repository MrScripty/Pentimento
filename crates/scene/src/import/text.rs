//! Words and numbers of text formats.

/// Words of a line, separated by blanks.
pub(super) fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty())
}

pub(super) fn number(word: &[u8]) -> Option<f32> {
    std::str::from_utf8(word).ok()?.parse().ok()
}

/// Cut text into pieces of about this size that end with a line.
pub(super) fn pieces(text: &[u8], size: usize) -> Vec<&[u8]> {
    let mut pieces = Vec::with_capacity(text.len() / size + 1);
    let mut rest = text;
    while rest.len() > size {
        let Some(end) = rest[size..].iter().position(|c| *c == b'\n') else {
            break;
        };
        let (piece, after) = rest.split_at(size + end + 1);
        pieces.push(piece);
        rest = after;
    }
    pieces.push(rest);
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_join_to_the_text_and_never_cut_a_line() {
        let text = b"one\ntwo three\n\nfour five six\nseven";
        for size in 1..40 {
            let pieces = pieces(text, size);
            assert_eq!(pieces.concat(), text);
            let (_, all_but_last) = pieces.split_last().unwrap();
            assert!(all_but_last.iter().all(|p| p.ends_with(b"\n")));
        }
        let line: Vec<_> = words(b" v\t1.5  -2e1 \r").collect();
        assert_eq!(line, [&b"v"[..], b"1.5", b"-2e1"]);
        assert_eq!(number(line[2]), Some(-20.0));
        assert_eq!(number(b"\xff"), None);
    }
}
