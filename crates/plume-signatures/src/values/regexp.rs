//! What Tcl 8.6 says of a regular expression that it can't compile.
//!
//! Only mistakes that hold whatever the rest of the expression says are
//! found, and none in an expression with a construct that isn't followed
//! here: a director (`***=`), an embedded option (`(?x)`), a collating
//! element, or an escape that takes characters after it.

const PARENS: &str = "parentheses () not balanced";
const BRACKETS: &str = "brackets [] not balanced";
const OPERAND: &str = "quantifier operand invalid";
const COUNT: &str = "invalid repetition count(s)";

/// The largest count of a bound, `DUPMAX` in Tcl's sources.
const MOST: u32 = 255;

/// Why the regular expression `text` can't be compiled; `None` when it can
/// be, or when that isn't certain.
pub(super) fn regexp_error(text: &str) -> Option<String> {
    if text.starts_with("***") {
        return None;
    }
    let what = Reader {
        rest: text,
        depth: 0,
    }
    .run()
    .ok()??;
    Some(format!(
        "couldn't compile regular expression pattern: {what}"
    ))
}

/// A construct that isn't followed.
struct Unfollowed;

struct Reader<'a> {
    rest: &'a str,
    /// How many parentheses are open.
    depth: usize,
}

impl Reader<'_> {
    /// The first mistake, if there is one.
    fn run(mut self) -> Result<Option<&'static str>, Unfollowed> {
        // Whether a quantifier may follow.
        let mut atom = false;
        while let Some(c) = self.next() {
            atom = match c {
                '\\' => self.escape()?,
                '[' => {
                    if !self.brackets()? {
                        return Ok(Some(BRACKETS));
                    }
                    true
                }
                '(' => {
                    if let Some(rest) = self.rest.strip_prefix('?') {
                        // Not a lookahead, nor an embedded option.
                        self.rest = rest.strip_prefix(':').ok_or(Unfollowed)?;
                    }
                    self.depth += 1;
                    false
                }
                ')' => {
                    if self.depth == 0 {
                        return Ok(Some(PARENS));
                    }
                    self.depth -= 1;
                    true
                }
                '|' | '^' | '$' => false,
                '*' | '+' | '?' => {
                    if !atom {
                        return Ok(Some(OPERAND));
                    }
                    self.eat('?');
                    false
                }
                '{' if self.rest.starts_with(|c: char| c.is_ascii_digit()) => {
                    if !atom {
                        return Ok(Some(OPERAND));
                    }
                    if !self.bound()? {
                        return Ok(Some(COUNT));
                    }
                    self.eat('?');
                    false
                }
                _ => true,
            };
        }
        Ok((self.depth > 0).then_some(PARENS))
    }

    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        let rest = self.rest.strip_prefix(c);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    /// Reads what follows a `\`; whether it is an atom, not a constraint.
    fn escape(&mut self) -> Result<bool, Unfollowed> {
        match self.next() {
            Some('d' | 'w' | 's' | 'D' | 'W' | 'S' | 'a' | 'e' | 'f' | 'n' | 'r' | 't' | 'v') => {
                Ok(true)
            }
            Some('A' | 'm' | 'M' | 'y' | 'Y' | 'Z') => Ok(false),
            Some(c) if !c.is_alphanumeric() => Ok(true),
            _ => Err(Unfollowed),
        }
    }

    /// Reads a bracket expression after its `[`; whether it ends.
    fn brackets(&mut self) -> Result<bool, Unfollowed> {
        // `[[:<:]]` and `[[:>:]]` are constraints.
        if self.rest.starts_with("[:<:]]") || self.rest.starts_with("[:>:]]") {
            return Err(Unfollowed);
        }
        self.eat('^');
        // A `]` that comes first is one of the characters.
        self.eat(']');
        while let Some(c) = self.next() {
            match c {
                ']' => return Ok(true),
                '\\' => {
                    self.escape()?;
                }
                '[' if self.rest.starts_with(['.', '=']) => return Err(Unfollowed),
                '[' if self.eat(':') => {
                    let end = self.rest.find(":]").ok_or(Unfollowed)?;
                    if !self.rest[..end].chars().all(|c| c.is_ascii_lowercase()) {
                        return Err(Unfollowed);
                    }
                    self.rest = &self.rest[end + 2..];
                }
                _ => {}
            }
        }
        Ok(false)
    }

    /// Reads a bound after its `{`; whether its counts are valid.
    fn bound(&mut self) -> Result<bool, Unfollowed> {
        let (counts, rest) = self.rest.split_once('}').ok_or(Unfollowed)?;
        let (least, most) = match counts.split_once(',') {
            Some((least, "")) => (least, None),
            Some((least, most)) => (least, Some(most)),
            None => (counts, None),
        };
        let read = |count: &str| -> Result<u32, Unfollowed> {
            if !count.bytes().all(|b| b.is_ascii_digit()) || count.len() > 6 {
                return Err(Unfollowed);
            }
            count.parse().map_err(|_| Unfollowed)
        };
        let least = read(least)?;
        let most = most.map(read).transpose()?;
        self.rest = rest;
        Ok(least <= MOST && most.is_none_or(|most| most <= MOST && least <= most))
    }
}
