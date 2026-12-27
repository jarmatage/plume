use crate::bind::{Found, find_name, scan_options};
use crate::binding::{BindErrorKind, Binding, Role};
use crate::model::{ArgType, Form, LiteralKind, OptionSpec, ScriptContext};
use crate::values::is_integer;

use super::{Call, script, write_var};

pub(super) fn if_(mut c: Call, every_arm_runs: bool) -> Binding {
    let len = c.words.len();
    let mut i = c.first;
    if i >= len {
        return c.wrong(None);
    }
    // What the condition of the arm being read says, and whether an arm
    // before it surely ran.
    let mut condition = literal_bool(c.lit(i));
    let mut done = false;
    c.arg(i, ArgType::Expr);
    i += 1;
    loop {
        if c.lit(i) == Some("then") {
            c.keyword(i);
            i += 1;
        }
        if i >= len {
            return c.wrong(None);
        }
        c.arm(i, !every_arm_runs && (done || condition == Some(false)));
        done |= condition == Some(true);
        i += 1;
        if i >= len {
            return c.done();
        }
        match c.lit(i) {
            None => return c.dynamic(),
            Some("elseif") => {
                c.keyword(i);
                i += 1;
                if i >= len {
                    return c.wrong(None);
                }
                condition = literal_bool(c.lit(i));
                let dead = !every_arm_runs && done && c.words[i].braced;
                c.arg(
                    i,
                    if dead {
                        ArgType::DeadExpr
                    } else {
                        ArgType::Expr
                    },
                );
                i += 1;
            }
            Some(word) => {
                // `else` or an implicit else; either way the body is last,
                // and words after it are extra: the error is reported at the
                // clause (`elsif` is the usual typo), not at the extras.
                let clause = i;
                if word == "else" {
                    c.keyword(i);
                    i += 1;
                    if i >= len {
                        return c.wrong(None);
                    }
                }
                c.arm(i, !every_arm_runs && done);
                i += 1;
                return if i < len {
                    c.wrong(Some(clause))
                } else {
                    c.done()
                };
            }
        }
    }
}

impl Call<'_> {
    /// Word `i` is an arm of `if`, `dead` when a literal condition rules it
    /// out. A dead word that isn't braced is still substituted before `if`
    /// runs, but what it gives is never run.
    fn arm(&mut self, i: usize, dead: bool) {
        self.arg(i, if dead { ArgType::DeadScript } else { script() });
    }
}

/// The truth of a condition that is one literal number or boolean word, as
/// Tcl reads it: `None` for anything it computes or rejects.
#[must_use]
pub fn literal_bool(condition: Option<&str>) -> Option<bool> {
    let word = condition?.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    // A unique prefix of one of these; `o` could be `on` or `off`.
    let lower = word.to_ascii_lowercase();
    let prefix_of = |full: &str| !lower.is_empty() && full.starts_with(&lower);
    if lower != "o" {
        if ["false", "no", "off"].into_iter().any(prefix_of) {
            return Some(false);
        }
        if ["true", "yes", "on"].into_iter().any(prefix_of) {
            return Some(true);
        }
    }
    // A sign changes no number's truth.
    number_is_nonzero(lower.strip_prefix(['+', '-']).unwrap_or(&lower))
}

/// Whether the unsigned number `text` (lower case) is not zero: `None` when
/// Tcl doesn't read it as a number (`08` is a bad octal).
fn number_is_nonzero(text: &str) -> Option<bool> {
    let radix = |digits: &str, radix: u32| {
        let valid = !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix));
        valid.then(|| digits.chars().any(|c| c != '0'))
    };
    if let Some(digits) = text.strip_prefix("0x") {
        return radix(digits, 16);
    }
    if let Some(digits) = text.strip_prefix("0b") {
        return radix(digits, 2);
    }
    if let Some(digits) = text.strip_prefix("0o") {
        return radix(digits, 8);
    }
    if !text.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        // A leading zero makes an octal number.
        return radix(text, if text.starts_with('0') { 8 } else { 10 });
    }
    text.parse::<f64>().ok().map(|value| value != 0.0)
}

/// The options of `switch`, and whether each takes a variable name.
pub(crate) const SWITCH_OPTIONS: [(&str, bool); 6] = [
    ("-exact", false),
    ("-glob", false),
    ("-regexp", false),
    ("-nocase", false),
    ("-matchvar", true),
    ("-indexvar", true),
];

pub(crate) fn switch_options() -> Vec<OptionSpec> {
    SWITCH_OPTIONS
        .iter()
        .map(|&(name, takes_var)| OptionSpec {
            name: name.to_string(),
            value: takes_var.then(|| ArgType::Var(write_var())),
            required: false,
            repeatable: true,
            exact: false,
        })
        .collect()
}

pub(super) fn switch(mut c: Call) -> Binding {
    let form = Form {
        options: switch_options(),
        end_of_options: true,
        ..Form::default()
    };
    // The string and the arms (at least) are never taken as options.
    let scan = match scan_options(&form, c.words, c.first, 2, &mut c.roles) {
        Ok(scan) => scan,
        Err((kind, word)) => return c.fail(kind, word),
    };
    let mut i = scan.next;
    let len = c.words.len();
    if i >= len {
        return c.wrong(None);
    }
    c.arg(i, ArgType::Value);
    i += 1;
    match len - i {
        1 => c.arg(i, ArgType::SwitchArms),
        left if left >= 2 && left & 1 == 0 => {
            for pair in (i..len).step_by(2) {
                c.arg(pair, ArgType::Value);
                // A `-` body means "same as the next arm".
                let body = if c.lit(pair + 1) == Some("-") {
                    ArgType::Value
                } else {
                    script()
                };
                c.arg(pair + 1, body);
            }
        }
        _ => return c.wrong(None),
    }
    c.done()
}

pub(super) fn try_(mut c: Call) -> Binding {
    let len = c.words.len();
    let mut i = c.first;
    if i >= len {
        return c.wrong(None);
    }
    c.arg(i, script());
    i += 1;
    while i < len {
        let Some(word) = c.lit(i) else {
            return c.dynamic();
        };
        match word {
            "on" | "trap" => {
                if len - i < 4 {
                    return c.wrong(None);
                }
                let code = if word == "on" {
                    ArgType::Literal(LiteralKind::CompletionCode)
                } else {
                    ArgType::Value
                };
                c.keyword(i);
                c.arg(i + 1, code);
                c.arg(i + 2, ArgType::VarList(write_var()));
                let body = if c.lit(i + 3) == Some("-") {
                    ArgType::Value
                } else {
                    script()
                };
                c.arg(i + 3, body);
                i += 4;
            }
            "finally" => {
                if len - i < 2 {
                    return c.wrong(None);
                }
                c.keyword(i);
                c.arg(i + 1, script());
                i += 2;
                return if i < len { c.wrong(Some(i)) } else { c.done() };
            }
            _ => return c.wrong(Some(i)),
        }
    }
    c.done()
}

/// `foreach` and `lmap`: `varList list ?varList list ...? body`.
pub(super) fn foreach(mut c: Call) -> Binding {
    let n = c.n();
    if n < 3 || n & 1 == 0 {
        return c.wrong(None);
    }
    for i in (c.first..c.words.len() - 1).step_by(2) {
        c.arg(i, ArgType::VarList(write_var()));
        c.arg(i + 1, ArgType::Value);
    }
    c.arg(c.words.len() - 1, script());
    c.done()
}

/// The subcommands of `after`.
pub(crate) const AFTER_SUBCOMMANDS: [&str; 3] = ["cancel", "idle", "info"];

pub(super) fn after(mut c: Call) -> Binding {
    let first = c.first;
    let n = c.n();
    if n == 0 {
        return c.wrong(None);
    }
    let Some(word) = c.lit(first) else {
        return c.dynamic();
    };
    let global = || ArgType::Script(ScriptContext::Global);
    // `after ""` is neither a delay nor a subcommand.
    if word.is_empty() {
        return c.fail(BindErrorKind::UnknownSubcommand, Some(first));
    }
    // `after ms ?script ...?`
    if is_integer(word) {
        c.arg(first, ArgType::Value);
        match n {
            1 => {}
            2 => c.arg(first + 1, global()),
            _ => (first + 1..c.words.len()).for_each(|i| c.arg(i, ArgType::Value)),
        }
        return c.done();
    }
    let sub = match find_name(AFTER_SUBCOMMANDS.into_iter().map(|s| (s, false)), word) {
        Found::One(i) => AFTER_SUBCOMMANDS[i],
        Found::Ambiguous => return c.fail(BindErrorKind::AmbiguousSubcommand, Some(first)),
        Found::None => return c.fail(BindErrorKind::UnknownSubcommand, Some(first)),
    };
    c.set(first, Role::Subcommand);
    let rest = first + 1..c.words.len();
    match sub {
        "cancel" | "idle" if rest.is_empty() => return c.wrong(None),
        "idle" if rest.len() == 1 => c.arg(first + 1, global()),
        "info" if rest.len() > 1 => return c.wrong(Some(first + 2)),
        _ => rest.for_each(|i| c.arg(i, ArgType::Value)),
    }
    c.done()
}
