//! The format strings of `format` and `scan`, read as Tcl 8.6 reads them.

const MIXED: &str = "cannot mix \"%\" and \"%n$\" conversion specifiers";
const OUT_OF_RANGE: &str = "\"%n$\" argument index out of range";

/// The rest of a format string.
struct Rest<'a>(&'a str);

impl Rest<'_> {
    fn peek(&self) -> Option<char> {
        self.0.chars().next()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.0 = &self.0[c.len_utf8()..];
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.next();
        }
        found
    }

    /// Skips what is before the next conversion and its `%`; `false` at the
    /// end of the string. A `%%` is no conversion.
    fn conversion(&mut self) -> bool {
        while let Some(at) = self.0.find('%') {
            self.0 = &self.0[at + 1..];
            if !self.eat('%') {
                return true;
            }
        }
        false
    }

    /// The length of the digits here.
    fn digits(&self) -> usize {
        self.0
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(self.0.len())
    }

    /// Reads a number, if one is here.
    fn number(&mut self) -> bool {
        let len = self.digits();
        self.0 = &self.0[len..];
        len > 0
    }

    /// Reads the `n$` of an XPG3 conversion, if one is here. A number too
    /// big to be one is as far out of range as any.
    fn position(&mut self) -> Option<usize> {
        let len = self.digits();
        let (number, rest) = self.0.split_at(len);
        let rest = rest.strip_prefix('$').filter(|_| len > 0)?;
        self.0 = rest;
        Some(number.parse().unwrap_or(usize::MAX))
    }
}

/// What is wrong with the string of a `format` with `count` values.
pub(super) fn format_error(text: &str, count: usize) -> Option<String> {
    let mut rest = Rest(text);
    // The values taken so far, and whether by number.
    let mut taken = 0;
    let mut numbered = None;
    while rest.conversion() {
        let position = rest.position();
        if *numbered.get_or_insert(position.is_some()) != position.is_some() {
            return Some(MIXED.to_owned());
        }
        let short = if position.is_some() {
            OUT_OF_RANGE
        } else {
            "not enough arguments for all format specifiers"
        };
        if let Some(n) = position {
            let Some(at) = n.checked_sub(1) else {
                return Some(short.to_owned());
            };
            taken = at;
        }
        if taken >= count {
            return Some(short.to_owned());
        }
        while matches!(rest.peek(), Some('-' | '#' | '0' | ' ' | '+')) {
            rest.next();
        }
        // The width, then the precision, which Tcl reads without its `.`
        // too (`%5*s`); `*` takes a value and leaves one for the conversion
        // itself.
        let mut star = |rest: &mut Rest| {
            if rest.number() || !rest.eat('*') {
                return true;
            }
            taken += 1;
            taken < count
        };
        let width = star(&mut rest);
        rest.eat('.');
        if !width || !star(&mut rest) {
            return Some(short.to_owned());
        }
        let mut big = false;
        if !rest.eat('h') && rest.eat('l') {
            big = rest.eat('l');
        }
        match rest.next() {
            None => return Some("format string ended in middle of field specifier".to_owned()),
            Some('u') if big => return Some("unsigned bignum format is invalid".to_owned()),
            Some(
                's' | 'c' | 'd' | 'i' | 'u' | 'o' | 'x' | 'X' | 'b' | 'e' | 'E' | 'f' | 'g' | 'G',
            ) => {}
            Some(c) => return Some(format!("bad field specifier \"{c}\"")),
        }
        taken += 1;
    }
    None
}

/// What is wrong with the format of a `scan` into `count` variables; without
/// any it returns what it read.
pub(super) fn scan_error(text: &str, count: usize) -> Option<String> {
    let mut rest = Rest(text);
    let mut next = 0;
    let mut numbered = None;
    // How many conversions set each variable.
    let mut set = vec![0_usize; count];
    while rest.conversion() {
        let suppress = rest.eat('*');
        if !suppress {
            let position = rest.position();
            if *numbered.get_or_insert(position.is_some()) != position.is_some() {
                return Some(MIXED.to_owned());
            }
            if let Some(n) = position {
                let at = n.checked_sub(1).filter(|&at| count == 0 || at < count);
                let Some(at) = at else {
                    return Some(OUT_OF_RANGE.to_owned());
                };
                next = at;
            }
        }
        let width = rest.number();
        let mut sized = false;
        let mut big = false;
        if rest.eat('l') {
            sized = true;
            big = rest.eat('l');
        } else if rest.eat('L') {
            sized = true;
        } else {
            rest.eat('h');
        }
        if !suppress && count > 0 && next >= count {
            return Some("different numbers of variable names and field specifiers".to_owned());
        }
        if let Some(message) = scan_conversion(&mut rest, width, sized, big) {
            return Some(message);
        }
        if !suppress {
            if let Some(n) = set.get_mut(next) {
                *n += 1;
            }
            next = next.saturating_add(1);
        }
    }
    if set.iter().any(|&n| n > 1) {
        return Some("variable is assigned by multiple \"%n$\" conversion specifiers".to_owned());
    }
    set.contains(&0)
        .then(|| "variable is not assigned by any conversion specifiers".to_owned())
}

/// Reads the conversion character of a `scan` conversion, and the set of a
/// `[`; what is wrong with it.
fn scan_conversion(rest: &mut Rest, width: bool, sized: bool, big: bool) -> Option<String> {
    let c = rest.next();
    match c {
        Some('u') => big.then(|| "unsigned bignum scans are invalid".to_owned()),
        Some('c') if width => Some("field width may not be specified in %c conversion".to_owned()),
        Some(c @ ('c' | 's' | '[')) if sized => Some(format!(
            "field size modifier may not be specified in %{c} conversion"
        )),
        Some('n' | 'd' | 'i' | 'o' | 'x' | 'X' | 'b' | 'f' | 'e' | 'E' | 'g' | 'G' | 'c' | 's') => {
            None
        }
        Some('[') => {
            rest.eat('^');
            // A `]` right here is part of the set.
            rest.eat(']');
            match rest.0.find(']') {
                Some(end) => {
                    rest.0 = &rest.0[end + 1..];
                    None
                }
                None => Some("unmatched [ in format string".to_owned()),
            }
        }
        _ => Some(format!(
            "bad scan conversion character \"{}\"",
            c.map(String::from).unwrap_or_default()
        )),
    }
}
