//! The reads whose name is a slip of the keyboard away from a variable that
//! the same scope sets (`unknown-variable`'s warnings).
//!
//! A script that a tool runs, or that has a computed `source`, may read any
//! variable that something plume can't see sets, and so may a proc that runs
//! `eval $s` or calls one that sets variables of its caller: none of their
//! reads is certain to fail. A finding needs a name that nobody can have meant: one
//! that is nowhere else, next to a name that the file sets.

use std::collections::{HashMap, HashSet};

use plume_analysis::{VarEvent, VarEventKind, VarShape};
use plume_syntax::TextSize;

use super::near_miss::{Slip, ends_alike, slip};
use super::var_names::ScopeNames;
use crate::context::Ctx;

/// The shortest part of a name that is compared.
const MIN_PART: usize = 4;
/// The shortest part in which a letter may be replaced: too many short words
/// and abbreviations are one letter apart (`spec` and `spef`).
const MIN_REPLACED: usize = 5;
/// The longest name that is compared.
const MAX_NAME: usize = 100;

/// The words that are one slip away from another word a script may use: a
/// name with one of them is a name of its own.
const WORDS: &[&str] = &[
    "alter", "back", "bank", "base", "beak", "black", "block", "boards", "bond", "bound", "brand",
    "break", "buffer", "bump", "care", "cased", "cast", "cbest", "ccbest", "ccworst", "cell",
    "chain", "chip", "chop", "clam", "clean", "clear", "click", "clip", "clock", "clocked",
    "clone", "close", "coast", "code", "cons", "core", "cost", "costs", "count", "course", "cover",
    "cross", "crown", "cworst", "dated", "delay", "derate", "drive", "driver", "east", "edge",
    "even", "event", "exist", "exit", "fall", "fast", "file", "fill", "fine", "fire", "first",
    "fist", "flash", "flat", "float", "floor", "flop", "flow", "form", "forms", "frame", "from",
    "full", "gate", "global", "grid", "groups", "hard", "head", "heat", "hold", "host", "init",
    "into", "issue", "item", "large", "last", "late", "layer", "layers", "lead", "leaf", "leak",
    "least", "left", "less", "level", "lift", "light", "limit", "line", "link", "list", "load",
    "loads", "local", "locale", "logic", "long", "loop", "loops", "loss", "lost", "lower", "macro",
    "main", "mark", "mask", "master", "match", "mesh", "metal", "micro", "mode", "model", "more",
    "most", "move", "muster", "name", "near", "nest", "nests", "nets", "next", "node", "none",
    "nose", "note", "open", "pack", "pads", "pair", "park", "part", "parts", "pass", "past",
    "patch", "path", "paths", "pest", "phase", "pins", "pitch", "place", "plain", "plan", "plane",
    "planes", "plate", "plates", "point", "ports", "port", "post", "posts", "power", "prefix",
    "present", "preset", "print", "pulse", "purse", "quiet", "quite", "ramp", "range", "reach",
    "read", "real", "region", "report", "reset", "resort", "rest", "ring", "rise", "road", "role",
    "root", "route", "rule", "runs", "sale", "scale", "scan", "scope", "score", "seal", "seed",
    "select", "send", "sense", "serial", "series", "shape", "share", "sheet", "shift", "shore",
    "short", "shot", "side", "signal", "single", "sink", "site", "size", "skew", "slack", "slave",
    "slew", "slice", "slot", "slow", "smart", "snap", "sort", "span", "spare", "spec", "speed",
    "spef", "spice", "split", "spot", "stack", "stage", "stages", "stale", "start", "starts",
    "stat", "state", "states", "stats", "step", "stop", "store", "strap", "straps", "stream",
    "strip", "strips", "swap", "table", "task", "tech", "temp", "tend", "term", "test", "text",
    "then", "tile", "time", "title", "total", "trace", "traces", "track", "tracks", "trade",
    "trail", "tree", "trial", "trim", "trip", "type", "unit", "unite", "units", "united", "unto",
    "value", "valve", "vault", "vias", "view", "volt", "wafer", "water", "well", "width", "wire",
    "word", "work", "worst", "write", "zone",
];

/// The variable that is set in the scope of `names` before `read`,
/// and that `read` misspells. `text` is asked for only about a scope that
/// has a candidate, `near` holds what it sets.
pub(super) fn meant<'n>(
    cx: &Ctx,
    names: &ScopeNames<'n>,
    near: &mut Option<Near<'n>>,
    text: &mut Option<Names>,
    read: &VarEvent,
) -> Option<&'n str> {
    let name = read.name.as_str();
    if read.guessed
        // Each event is a mention.
        || names.events(name).len() > 1
        || name.len() > MAX_NAME
        || !name.chars().all(is_name_char)
        || if cx.model.is_proc_like(names.scope) {
            cx.context.may_be_set_in_callers(name)
        } else {
            // The file's variables are those of a proc body.
            cx.context.sourced_in_proc
        }
        || cx.context.global_named_elsewhere(name)
    {
        return None;
    }
    let near = near.get_or_insert_with(|| Near::new(cx, names));
    let (meant, part) = near
        .candidates(name)
        .filter(|set| set.above(read))
        .find_map(|set| Some((set.name, misspelled_part(name, set.name)?)))?;
    let text = text.get_or_insert_with(|| Names::new(cx.text));
    text.only_mention(name, part).then_some(meant)
}

/// Whether `event` gives its variable a value under a name written out, in
/// this interpreter. In a body a parameter and any link do too: the body
/// means the variable, whether or not it is set by then.
fn sets(cx: &Ctx, event: &VarEvent) -> bool {
    let Some(command) = cx.model.commands.get(event.command) else {
        return false;
    };
    let written = !event.guessed && !event.range.is_empty() && !command.placement.foreign;
    // `variable name value`, whose event is a link.
    let declares = || {
        let word = command
            .words
            .iter()
            .position(|w| w.text_range() == event.range);
        command.path == ["variable"] && word.is_some_and(|i| i + 1 < command.words.len())
    };
    written
        && match event.kind {
            VarEventKind::Write { .. } | VarEventKind::Param => true,
            VarEventKind::Link => cx.model.is_proc_like(event.scope) || declares(),
            _ => false,
        }
}

/// Whether an event of this shape has to do with an array.
fn array(shape: VarShape) -> bool {
    matches!(shape, VarShape::Element | VarShape::Array)
}

/// A variable that a scope sets.
#[derive(Debug, Clone, Copy)]
struct Set<'n> {
    name: &'n str,
    /// Where it is first set as a scalar, or in a way that fits both.
    scalar: Option<TextSize>,
    /// Where it is first set as an array, or in a way that fits both.
    array: Option<TextSize>,
}

impl<'n> Set<'n> {
    /// The variable `name` with these events, if one of them sets it.
    fn of(cx: &Ctx, name: &'n str, events: &[&VarEvent]) -> Option<Set<'n>> {
        // The events are in source order.
        let first = |other: VarShape| {
            events
                .iter()
                .find(|e| {
                    sets(cx, e) && (e.shape == VarShape::Neutral || array(e.shape) == array(other))
                })
                .map(|e| e.range.start())
        };
        let set = Set {
            name,
            scalar: first(VarShape::Scalar),
            array: first(VarShape::Array),
        };
        (set.scalar.is_some() || set.array.is_some()).then_some(set)
    }

    /// Whether it is set above `read`, with the shape that `read` reads.
    fn above(&self, read: &VarEvent) -> bool {
        let set = if array(read.shape) {
            self.array
        } else {
            self.scalar
        };
        set.is_some_and(|at| at < read.range.start())
    }
}

/// What a scope sets, by what is left of each name without one of its
/// characters: two names that one slip tells apart share such a rest, or
/// one is the other's.
pub(super) struct Near<'n> {
    by_rest: HashMap<String, Vec<Set<'n>>>,
}

impl<'n> Near<'n> {
    fn new(cx: &Ctx, names: &ScopeNames<'n>) -> Near<'n> {
        let mut by_rest: HashMap<String, Vec<_>> = HashMap::new();
        for (&name, events) in &names.names {
            if name.len() > MAX_NAME {
                continue;
            }
            if let Some(set) = Set::of(cx, name, events) {
                for rest in rests(name) {
                    by_rest.entry(rest).or_default().push(set);
                }
            }
        }
        Near { by_rest }
    }

    fn candidates(&self, name: &str) -> impl Iterator<Item = &Set<'n>> {
        rests(name)
            .into_iter()
            .filter_map(|rest| self.by_rest.get(&rest))
            .flatten()
    }
}

/// `name`, and `name` without each of its characters.
fn rests(name: &str) -> Vec<String> {
    let mut rests = vec![name.to_owned()];
    for (at, c) in name.char_indices() {
        let rest = format!("{}{}", &name[..at], &name[at + c.len_utf8()..]);
        // One of a run of the same letters gives the same rest.
        if rests.last() != Some(&rest) {
            rests.push(rest);
        }
    }
    rests
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The words of a name: what is between its underscores, cut before a
/// capital that follows a small letter (`coreLlx` has `core` and `Llx`).
fn parts(name: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    for word in name.split('_') {
        let mut start = 0;
        let mut small = false;
        for (at, c) in word.char_indices() {
            if small && c.is_uppercase() {
                parts.push(&word[start..at]);
                start = at;
            }
            small = c.is_lowercase();
        }
        parts.push(&word[start..]);
    }
    parts
}

/// The part of `written` that misspells a part of `meant`, when all others
/// are the same and it can't well be a word of its own.
fn misspelled_part<'w>(written: &'w str, meant: &str) -> Option<&'w str> {
    let (w, m) = (parts(written), parts(meant));
    if w.len() != m.len() {
        return None;
    }
    let mut differ = w.into_iter().zip(m).filter(|(a, b)| a != b);
    let (Some((a, b)), None) = (differ.next(), differ.next()) else {
        return None;
    };
    let slip = slip(a, b).filter(|s| s.of_letters())?;
    let length = a.chars().count().min(b.chars().count());
    let plausible = match slip {
        Slip::Swapped(..) => length >= MIN_PART,
        Slip::Added(_) | Slip::Dropped(_) => length >= MIN_PART && ends_alike(a, b),
        Slip::Replaced(..) => length >= MIN_REPLACED && ends_alike(a, b),
    };
    let word = a.to_lowercase();
    (plausible && word != b.to_lowercase() && !WORDS.contains(&word.as_str())).then_some(a)
}

/// Every name in the text of the file, in code, data and comments alike.
pub(super) struct Names {
    /// How often each is there.
    count: HashMap<String, usize>,
    /// How many different names have each part, in small letters.
    parts: HashMap<String, usize>,
    /// The starts of names that go on with a substitution (`clock_$x`).
    starts: HashSet<String>,
    /// The ends of names that follow one (`${x}_period`).
    ends: HashSet<String>,
    /// The file may set a variable of any name (`set $name $value`, `dict
    /// with`).
    any: bool,
}

impl Names {
    fn new(text: &str) -> Names {
        let mut names = Names {
            count: HashMap::new(),
            parts: HashMap::new(),
            starts: HashSet::new(),
            ends: HashSet::new(),
            any: false,
        };
        let mut rest = text;
        let mut before = None;
        while let Some(start) = rest.find(is_name_char) {
            before = rest[..start].chars().next_back().or(before);
            let word = &rest[start..];
            let end = word.find(|c| !is_name_char(c)).unwrap_or(word.len());
            let (name, after) = word.split_at(end);
            names.see(name, before, after);
            before = name.chars().next_back();
            rest = after;
        }
        names
    }

    /// Adds `name`, with the character before it and the text after it.
    fn see(&mut self, name: &str, before: Option<char>, after: &str) {
        let count = self.count.entry(name.to_owned()).or_default();
        *count += 1;
        if *count == 1 {
            let parts: HashSet<String> = parts(name).iter().map(|p| p.to_lowercase()).collect();
            for part in parts {
                *self.parts.entry(part).or_default() += 1;
            }
        }
        let telling = name.len() >= 3 || name.contains('_');
        if telling && before != Some('$') && after.starts_with(['$', '[']) {
            self.starts.insert(name.to_owned());
        }
        if telling && matches!(before, Some('}' | ']' | ')')) {
            self.ends.insert(name.to_owned());
        }
        self.any |= match name {
            "set" | "append" | "lappend" | "variable" => sets_computed(after),
            "global" => after.trim_start_matches([' ', '\t']).starts_with('$'),
            "dict" => after
                .trim_start_matches([' ', '\t'])
                .strip_prefix("with")
                .is_some_and(|rest| rest.starts_with([' ', '\t', '\\'])),
            _ => false,
        };
    }

    /// Whether `name` is in the text once, nothing in it can spell the name
    /// from pieces, and no other name there has its `part`.
    fn only_mention(&self, name: &str, part: &str) -> bool {
        let cuts = || name.char_indices().map(|(at, _)| at).skip(1);
        !self.any
            && self.count.get(name) == Some(&1)
            && self.parts.get(&part.to_lowercase()) == Some(&1)
            && !cuts().any(|at| self.starts.contains(&name[..at]))
            && !cuts().any(|at| self.ends.contains(&name[at..]))
    }
}

/// Whether the words after a `set` are a name that starts with a
/// substitution and a value: `$name $value`, `::$name 1`, `${x}_$y {}`. A
/// name that starts or ends with text is [`Names::starts`]' and
/// [`Names::ends`]'.
fn sets_computed(after: &str) -> bool {
    let word = after.trim_start_matches([' ', '\t']);
    if word.len() == after.len() {
        return false;
    }
    let word = word.trim_start_matches(['"', ':']);
    if !word.starts_with(['$', '[']) {
        return false;
    }
    // The end of the word: a blank outside brackets and braces.
    let mut depth = 0_usize;
    let end = word.find(|c: char| {
        match c {
            '[' | '{' | '(' => depth += 1,
            ']' | '}' | ')' if depth == 0 => return true,
            ']' | '}' | ')' => depth -= 1,
            _ => return c == '\n' || (depth == 0 && matches!(c, ' ' | '\t' | ';')),
        }
        false
    });
    let Some(end) = end else {
        return false;
    };
    let (name, value) = word.split_at(end);
    // `${x}_period` can't spell any name.
    let ends_with_text = name
        .rfind(['}', ']'])
        .is_some_and(|at| at + 1 < name.len() && name[at + 1..].chars().all(is_name_char));
    !ends_with_text
        && !value
            .trim_start_matches([' ', '\t'])
            .starts_with([';', '\n', ']', '}', ')'])
        && !value.trim_start_matches([' ', '\t']).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_names() {
        assert_eq!(parts("clock_period"), ["clock", "period"]);
        assert_eq!(parts("coreLlx"), ["core", "Llx"]);
        assert_eq!(parts("CLOCK_PERIOD"), ["CLOCK", "PERIOD"]);
        assert_eq!(parts("_a__b"), ["", "a", "", "b"]);
    }

    #[test]
    fn computed_sets() {
        for (after, expected) in [
            (" $k $v", true),
            (" ::$k $v\n", true),
            (" [string tolower $k] 1", true),
            (" ${a}_${b} 1", true),
            (" $k", false),
            (" $k]", false),
            (" $k\nputs", false),
            (" $k ;# x", false),
            (" ${k}_dir 1", false),
            (" k $v", false),
            ("$k $v", false),
        ] {
            assert_eq!(sets_computed(after), expected, "{after:?}");
        }
    }

    #[test]
    fn misspelled_parts() {
        for (written, meant, expected) in [
            ("clock_perod", "clock_period", Some("perod")),
            ("clock_peroid", "clock_period", Some("peroid")),
            ("clock_perido", "clock_period", Some("perido")),
            ("clockPerod", "clockPeriod", Some("Perod")),
            ("CLCOK_PERIOD", "CLOCK_PERIOD", Some("CLCOK")),
            ("dsign", "design", Some("dsign")),
            // Another letter needs five of them.
            ("run_dasign", "run_design", Some("dasign")),
            ("spif_file", "spef_file", None),
            // An end of its own.
            ("corner", "corners", None),
            ("corners", "corner", None),
            ("bus_classes", "bus_class", None),
            ("route_dir", "router_dir", None),
            ("vdda", "vddd", None),
            // A digit, letter case, or an underscore.
            ("run_1_dir", "run_2_dir", None),
            ("layer12x", "layer21x", None),
            ("clock_Period", "clock_period", None),
            ("clock__period", "clock_period", None),
            ("clockperiod", "clock_period", None),
            // Words of their own.
            ("cell_size", "cell_site", None),
            ("max_stack", "max_slack", None),
            ("trail_dir", "trial_dir", None),
            ("ccworst_spef", "cworst_spef", None),
            // Short parts, two parts, another first letter.
            ("coreUlx", "coreLlx", None),
            ("max_ns", "min_ns", None),
            ("clok_perod", "clock_period", None),
            ("eclock", "clock", None),
        ] {
            assert_eq!(misspelled_part(written, meant), expected, "{written}");
        }
    }
}
