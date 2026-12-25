// SPDX-License-Identifier: GPL-3.0-or-later
//! Breaking text into lines as TextMeshPro does.

/// Letters `start..end`, and the width they take without the spaces at the end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub start: usize,
    pub end: usize,
    pub width: f32,
}

/// Letters that may not end a line, and that may not start one.
const OPENING: &str = "([｛〔〈《「『【〘〖〝‘“｟«$—…‥〳〴〵\\［（{£¥\"々〇＄｠￥￦#";
const CLOSING: &str = ")]｝〕〉》」』】〙〗〟’”｠»ヽヾーァィゥェォッャュョヮヵヶぁぃぅぇぉっゃゅょゎゕゖㇰㇱㇲㇳㇴㇵㇶㇷㇸㇹㇺㇻㇼㇽㇾㇿ々〻‐゠–〜?!‼⁇⁈⁉・、%,.:;。！？］）：；＝}¢°\"†‡℃〆％，．";

/// The letters of a text without its tags, and the colour of each that has its own.
/// Moving letters (`<bounce>`) stand still. What is no known tag stays as it is.
pub fn letters(s: &str) -> (Vec<char>, Vec<Option<[f32; 3]>>) {
    let (mut out, mut colors) = (Vec::new(), Vec::new());
    let mut stack: Vec<[f32; 3]> = Vec::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if let Some((tag, after)) = rest.strip_prefix('<').and_then(|r| r.split_once('>')) {
            let color = tag.strip_prefix("color=#").filter(|h| h.len() >= 6).and_then(|h| u32::from_str_radix(h.get(..6)?, 16).ok());
            let known = match (tag, color) {
                (_, Some(v)) => {
                    stack.push([v >> 16, v >> 8 & 255, v & 255].map(|b| b as f32 / 255.0));
                    true
                }
                ("/color", _) => {
                    stack.pop();
                    true
                }
                _ => tag == "/bounce" || tag == "bounce" || tag.starts_with("bounce "),
            };
            if known {
                rest = after;
                continue;
            }
        }
        out.push(c);
        colors.push(stack.last().copied());
        rest = &rest[c.len_utf8()..];
    }
    (out, colors)
}

fn east_asian(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x11FF | 0x2E80..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF)
}

/// `advance` gives a letter's width; `width` is how much fits, or None to break only at newlines.
pub fn lines(text: &[char], mut advance: impl FnMut(char) -> f32, width: Option<f32>) -> Vec<Line> {
    let mut out = Vec::new();
    let mut start = 0;
    loop {
        // The line up to the letter before `i`, and the last place it may break at.
        let (mut w, mut shown) = (0.0f32, 0.0f32);
        let mut rest: Option<(usize, f32)> = None;
        let mut first_word = true;
        let mut i = start;
        let (end, next, line) = loop {
            let Some(&c) = text.get(i) else { break (i, None, shown) };
            if c == '\n' {
                break (i, Some(i + 1), shown);
            }
            let a = advance(c);
            let space = c.is_whitespace() || c == '\u{200b}';
            if !space && i > start && width.is_some_and(|m| w + a > m + 0.01) {
                let (at, line) = rest.unwrap_or((i, shown));
                break (at, Some(at), line);
            }
            w += a;
            if !space {
                shown = w;
            }
            i += 1;
            let closes = text.get(i).is_some_and(|n| CLOSING.contains(*n));
            let place = if space || c == '-' || c == '\u{ad}' {
                first_word = false;
                true
            } else if east_asian(c) && !OPENING.contains(c) && !closes {
                first_word = false;
                true
            } else {
                // A word longer than the line breaks anywhere.
                first_word
            };
            if place {
                rest = Some((i, shown));
            }
        };
        out.push(Line { start, end, width: line });
        match next {
            Some(n) => start = n,
            None => return out,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(s: &str, width: f32) -> Vec<String> {
        let t: Vec<char> = s.chars().collect();
        lines(&t, |c| if c.is_ascii() { 1.0 } else { 2.0 }, Some(width)).iter().map(|l| t[l.start..l.end].iter().collect()).collect()
    }

    #[test]
    fn tags_are_not_letters() {
        let (l, c) = letters("a<color=#ff0000>b</color><bounce a=0.1>.</bounce> 1<2 <name>");
        assert_eq!(l.iter().collect::<String>(), "ab. 1<2 <name>");
        assert_eq!(&c[..3], [None, Some([1.0, 0.0, 0.0]), None]);
    }

    #[test]
    fn words_stay_whole() {
        assert_eq!(cut("the wind comes down", 9.0), ["the wind ", "comes ", "down"]);
        assert_eq!(cut("unbelievable", 5.0), ["unbel", "ievab", "le"]);
        assert_eq!(cut("a\n\nb", 5.0), ["a", "", "b"]);
    }

    #[test]
    fn signs_do_not_start_a_line() {
        assert_eq!(cut("麥浪跑過來。", 10.0), ["麥浪跑過", "來。"]);
        assert_eq!(cut("他說「好」", 8.0), ["他說", "「好」"]);
    }

    #[test]
    fn the_space_at_the_end_has_no_width() {
        let t: Vec<char> = "ab cd".chars().collect();
        let l = lines(&t, |_| 1.0, Some(3.0));
        assert_eq!((l[0].width, l[1].width), (2.0, 2.0));
    }
}
