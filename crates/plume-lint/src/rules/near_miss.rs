//! Names that one slip of the keyboard tells apart, for the findings that
//! say "did you mean". `plume_config::suggest` allows more differences: it
//! is only asked about a name that is certainly wrong.

use std::collections::{HashMap, HashSet};

/// The shortest part of a name that is compared.
const MIN_PART: usize = 4;
/// The shortest part in which a letter may be replaced: too many short words
/// and abbreviations are one letter apart (`spec` and `spef`).
const MIN_REPLACED: usize = 5;
/// The longest name that is compared.
pub(super) const MAX_NAME: usize = 100;

/// The words that are one slip away from another word a script may use: a
/// name with one of them is a name of its own.
const WORDS: &[&str] = &[
    "alter", "back", "bank", "base", "beak", "black", "block", "boards", "bond", "bound", "brand",
    "break", "buffer", "bump", "care", "cased", "cast", "cbest", "ccbest", "ccworst", "cell",
    "chain", "chip", "chop", "clam", "clean", "clear", "click", "clip", "clock", "clocked",
    "clone", "close", "coast", "code", "cons", "core", "cost", "costs", "count", "course", "cover",
    "cross", "crown", "cworst", "dated", "delay", "derate", "drive", "driver", "east", "edge",
    "even", "event", "exist", "exit", "fall", "fast", "file", "fill", "filler", "filter", "fine",
    "fire", "first", "fist", "flash", "flat", "float", "floor", "flop", "flow", "form", "forms",
    "frame", "from", "full", "gate", "global", "grid", "groups", "hard", "head", "heat", "hold",
    "host", "init", "into", "issue", "item", "large", "last", "late", "layer", "layers", "lead",
    "leaf", "leak", "least", "left", "less", "level", "lift", "light", "limit", "line", "link",
    "list", "load", "loads", "local", "locale", "logic", "long", "loop", "loops", "loss", "lost",
    "lower", "macro", "main", "mark", "mask", "master", "match", "mesh", "metal", "micro", "mode",
    "model", "more", "most", "move", "muster", "name", "near", "nest", "nests", "nets", "next",
    "node", "none", "nose", "note", "open", "pack", "pads", "pair", "park", "part", "parts",
    "pass", "past", "patch", "path", "paths", "pest", "phase", "pins", "pitch", "place", "plain",
    "plan", "plane", "planes", "plate", "plates", "point", "ports", "port", "post", "posts",
    "power", "prefix", "present", "preset", "print", "pulse", "purse", "quiet", "quite", "ramp",
    "range", "reach", "read", "real", "region", "report", "reset", "resort", "rest", "ring",
    "rise", "road", "role", "root", "route", "rule", "runs", "sale", "scale", "scan", "scope",
    "score", "seal", "seed", "select", "send", "sense", "serial", "series", "shape", "share",
    "sheet", "shift", "shore", "short", "shot", "side", "signal", "single", "sink", "site", "size",
    "skew", "slack", "slave", "slew", "slice", "slot", "slow", "smart", "snap", "sort", "span",
    "spare", "spec", "speed", "spef", "spice", "split", "spot", "stack", "stage", "stages",
    "stale", "start", "starts", "stat", "state", "states", "stats", "step", "stop", "store",
    "strap", "straps", "stream", "strip", "strips", "swap", "table", "task", "tech", "temp",
    "tend", "term", "test", "text", "then", "tile", "time", "title", "total", "trace", "traces",
    "track", "tracks", "trade", "trail", "tree", "trial", "trim", "trip", "type", "unit", "unite",
    "units", "united", "unto", "value", "valve", "vault", "vias", "view", "volt", "wafer", "water",
    "well", "width", "wire", "word", "work", "worst", "write", "zone",
];

/// The words of up to three letters that names are made of: abbreviations of
/// chip design and programming, and plain English. A name with one of them
/// where another has a neighbour of it (`tech_def` and `tech_lef`, `setup_tns`
/// and `setup_wns`) is a name of its own.
const SHORT_WORDS: &[&str] = &[
    "abs", "add", "adj", "age", "all", "and", "any", "app", "arc", "arg", "arr", "ask", "avg",
    "bar", "bat", "bbox", "bin", "bit", "bot", "box", "buf", "bus", "cap", "car", "cat", "cdl",
    "cfg", "ck", "clk", "clr", "cmd", "cnt", "col", "cpu", "ctl", "cts", "cur", "cut", "cx", "cy",
    "dat", "day", "db", "dbu", "def", "del", "den", "dff", "die", "dir", "div", "doc", "drc",
    "drv", "dst", "dx", "dy", "eco", "em", "en", "end", "env", "eof", "err", "ext", "fab", "ff",
    "fix", "fmt", "fn", "fp", "fs", "gap", "gds", "get", "gnd", "gp", "gr", "hi", "hor", "hot",
    "hvt", "id", "idx", "if", "in", "inc", "inf", "inp", "ins", "int", "inv", "io", "ip", "ir",
    "it", "job", "key", "lab", "lat", "leaf", "lef", "len", "let", "lib", "lin", "ll", "llx",
    "lly", "ln", "lo", "loc", "log", "lot", "low", "lr", "lrx", "lry", "lt", "lvs", "lvt", "lx",
    "ly", "mac", "map", "max", "med", "mem", "mid", "min", "mm", "mod", "msg", "mux", "ndr", "net",
    "new", "nm", "no", "nom", "not", "now", "ns", "num", "nw", "obj", "obs", "off", "old", "on",
    "op", "opt", "or", "ord", "org", "out", "pad", "par", "pdk", "per", "pf", "pg", "pin", "pll",
    "pos", "pre", "ps", "pt", "ptr", "pwr", "qor", "ram", "rc", "rdl", "rec", "red", "ref", "reg",
    "rel", "rem", "rep", "req", "res", "ret", "rom", "rot", "row", "rpt", "rst", "rtl", "run",
    "rx", "saw", "sdc", "sdf", "se", "seg", "sel", "sep", "seq", "set", "sf", "sig", "sky", "sp",
    "spi", "src", "ss", "std", "str", "sub", "sum", "sup", "sv", "svt", "sw", "sys", "tab", "tag",
    "tap", "tcl", "tf", "tgt", "tie", "tl", "tmp", "tns", "to", "tok", "top", "tot", "tr", "try",
    "tt", "tx", "txt", "typ", "ul", "ulx", "uly", "um", "up", "upf", "ur", "url", "urx", "ury",
    "use", "ux", "uy", "val", "var", "vcc", "vdd", "vec", "ver", "vgs", "via", "vss", "vt", "vx",
    "vy", "way", "wire", "wns", "xor", "yes",
];

/// Letters that number things, each group in its own way: `vdda` and `vddd`,
/// `llx` and `lly`, `clkp` and `clkn`.
const INDEX_LETTERS: &[&str] = &[
    "abcd", "ijk", "uvw", "xyz", "hv", "hw", "io", "lr", "np", "tb",
];

/// The one slip that makes the written name of the meant one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slip {
    /// Another character in its place: the written one, then the meant one.
    Replaced(char, char),
    /// A character too many.
    Added(char),
    /// A character left out.
    Dropped(char),
    /// Two neighbours in the wrong order.
    Swapped(char, char),
}

impl Slip {
    /// Whether only letters are involved: names that differ by a digit or an
    /// underscore are often two names.
    pub(super) fn of_letters(self) -> bool {
        match self {
            Slip::Added(c) | Slip::Dropped(c) => c.is_alphabetic(),
            Slip::Replaced(a, b) | Slip::Swapped(a, b) => a.is_alphabetic() && b.is_alphabetic(),
        }
    }
}

/// The one insertion, deletion, substitution or swap of neighbours (an
/// optimal string alignment distance of 1) between `written` and `meant`,
/// which start with the same character.
pub(super) fn slip(written: &str, meant: &str) -> Option<Slip> {
    let mut w = written.chars();
    let mut m = meant.chars();
    let mut same = 0;
    // The first characters that differ.
    let (a, b) = loop {
        match (w.next(), m.next()) {
            (Some(a), Some(b)) if a == b => same += 1,
            (None, None) => return None,
            differ => break differ,
        }
    };
    if same == 0 {
        return None;
    }
    let (after_w, after_m) = (w.as_str(), m.as_str());
    match (a, b) {
        (Some(a), None) => after_w.is_empty().then_some(Slip::Added(a)),
        (None, Some(b)) => after_m.is_empty().then_some(Slip::Dropped(b)),
        (Some(a), Some(b)) => {
            if after_w == after_m {
                Some(Slip::Replaced(a, b))
            } else if after_w.strip_prefix(b) == Some(after_m) {
                Some(Slip::Added(a))
            } else if after_m.strip_prefix(a) == Some(after_w) {
                Some(Slip::Dropped(b))
            } else {
                let swapped = after_w.strip_prefix(b).zip(after_m.strip_prefix(a));
                swapped
                    .is_some_and(|(w, m)| w == m)
                    .then_some(Slip::Swapped(a, b))
            }
        }
        (None, None) => None,
    }
}

/// Whether both names end with the same character. A name with another end
/// is often a name of its own: `rows` and `row`, `clka` and `clkb`, `putsx`.
pub(super) fn ends_alike(a: &str, b: &str) -> bool {
    a.chars().next_back() == b.chars().next_back()
}

pub(super) fn is_name_char(c: char) -> bool {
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
pub(super) fn misspelled_part<'w>(written: &'w str, meant: &str) -> Option<&'w str> {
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
    let (word, other) = (a.to_lowercase(), b.to_lowercase());
    (plausible && word != other && !is_word(&word) && !spelled_two_ways(&word, &other)).then_some(a)
}

/// Where `written` misspells `meant`, when it is one slip away and the two
/// can't well be two names: the part of `written` that differs, or all of it
/// when the slip is at the border of two parts. Unlike [`misspelled_part`] it
/// takes short parts: it is for a variable that nothing sets, read below one
/// that is set.
pub(super) fn misspelled_name<'w>(written: &'w str, meant: &str) -> Option<&'w str> {
    let slip = slip(written, meant)?;
    match slip {
        // `max_layer` and `maxlayer`: two ways to join words. An underscore
        // twice is a slip.
        Slip::Added('_') if written.contains("__") => return Some(written),
        Slip::Added('_') | Slip::Dropped('_') => return None,
        Slip::Swapped('_', c)
        | Slip::Swapped(c, '_')
        | Slip::Replaced('_', c)
        | Slip::Replaced(c, '_')
            if c.is_alphabetic() =>
        {
            return Some(written);
        }
        Slip::Replaced(a, b) if a.to_lowercase().eq(b.to_lowercase()) => return None,
        _ if !slip.of_letters() => return None,
        _ => {}
    }
    let (w, m) = (parts(written), parts(meant));
    let mut differ = w.iter().zip(&m).filter(|(a, b)| a != b);
    let (Some((&a, b)), None, true) = (differ.next(), differ.next(), w.len() == m.len()) else {
        // A capital came or went.
        return Some(written);
    };
    let (word, other) = (a.to_lowercase(), b.to_lowercase());
    let own = word.chars().count() == 1
        || is_word(&word)
        || is_short_word(&word)
        || spelled_two_ways(&word, &other)
        || another_end(&word, &other);
    (!own).then_some(a)
}

/// Whether two words that are one slip apart differ by an ending that makes
/// another name: `corner` and `corners`, `place` and `placed`, `clk` and
/// `clkp`, `vdda` and `vddd`.
fn another_end(a: &str, b: &str) -> bool {
    let (long, short) = if a.len() < b.len() { (b, a) } else { (a, b) };
    let Some(end) = long.chars().next_back() else {
        return false;
    };
    let but_last = |word: &str| {
        let mut chars = word.chars();
        chars.next_back();
        chars.as_str().to_owned()
    };
    if but_last(long) == short {
        // The last letter twice is a slip.
        return !short.ends_with(end)
            && (end == 's'
                || (short.ends_with('e') && matches!(end, 'd' | 'n' | 'r'))
                || (short.chars().count() <= 4
                    && INDEX_LETTERS.iter().any(|group| group.contains(end))));
    }
    but_last(long) == but_last(short)
        && INDEX_LETTERS
            .iter()
            .any(|group| group.contains(end) && short.ends_with(|c| group.contains(c)))
}

/// Whether `word` is one of [`SHORT_WORDS`], or the plural of one.
fn is_short_word(word: &str) -> bool {
    let known = |word: &str| SHORT_WORDS.contains(&word);
    known(word) || word.strip_suffix('s').is_some_and(known)
}

/// Whether `word` is one of [`WORDS`], or the plural of one.
fn is_word(word: &str) -> bool {
    WORDS.contains(&word)
        || word
            .strip_suffix('s')
            .is_some_and(|w| !w.ends_with('s') && WORDS.contains(&w))
}

/// Whether two words that are one slip apart are the British and the American
/// spelling of one: `analyse` and `analyze`, `colour` and `color`, `centre` and
/// `center`, `labelled` and `labeled`. A tool has one, and its wrapper the other.
fn spelled_two_ways(a: &str, b: &str) -> bool {
    let (long, short) = if a.len() < b.len() { (b, a) } else { (a, b) };
    let becomes = |from: &str, to: &str| {
        long.match_indices(from)
            .any(|(at, _)| format!("{}{to}{}", &long[..at], &long[at + from.len()..]) == short)
    };
    let pairs = [
        ("s", "z"),
        ("z", "s"),
        ("our", "or"),
        ("centre", "center"),
        ("center", "centre"),
        ("metre", "meter"),
        ("meter", "metre"),
        ("fibre", "fiber"),
        ("fiber", "fibre"),
        ("lled", "led"),
        ("lling", "ling"),
    ];
    pairs.iter().any(|(from, to)| becomes(from, to))
}

/// The names that `written` may misspell, as [`misspelled_part`] would have it,
/// in ASCII letters, among those that `known` tells: names that no index is
/// kept of. `known` is asked first, of thousands of names, few of which there
/// are: it should cost no more than a look into a table.
pub(super) fn near_names(written: &str, known: impl Fn(&str) -> bool) -> Vec<String> {
    let mut names = Vec::new();
    let mut name = String::with_capacity(written.len() + 1);
    let mut end = 0;
    for part in parts(written) {
        let start = end + written[end..].find(part).unwrap_or(0);
        end = start + part.len();
        if part.len() < MIN_PART || !part.is_ascii() {
            continue;
        }
        let (before, after) = (&written[..start], &written[end..]);
        let mut add = |pieces: [&str; 4]| {
            name.clear();
            name.push_str(before);
            name.extend(pieces);
            name.push_str(after);
            if known(&name) && misspelled_part(written, &name).is_some() {
                names.push(name.clone());
            }
        };
        let letters: Vec<String> = ('a'..='z')
            .chain('A'..='Z')
            .filter(|c| part.contains(|p: char| p.is_ascii_uppercase() == c.is_ascii_uppercase()))
            .map(String::from)
            .collect();
        for at in 1..part.len() {
            let (head, tail) = part.split_at(at);
            let (first, rest) = tail.split_at(1);
            add([head, rest, "", ""]);
            if !rest.is_empty() {
                let (next, rest) = rest.split_at(1);
                add([head, next, first, rest]);
            }
            for letter in &letters {
                add([head, letter, tail, ""]);
                add([head, letter, rest, ""]);
            }
        }
    }
    names.sort_unstable();
    names.dedup();
    names
}

/// Every name in the text of the file, in code, data and comments alike.
pub(crate) struct Names {
    /// How often each is there.
    count: HashMap<String, usize>,
    /// How many different names have each part, in small letters.
    parts: HashMap<String, usize>,
    /// The starts of names that go on with a substitution (`clock_$x`).
    starts: HashSet<String>,
    /// The ends of names that follow one (`${x}_period`).
    ends: HashSet<String>,
}

impl Names {
    pub(crate) fn new(text: &str) -> Names {
        let mut names = Names {
            count: HashMap::new(),
            parts: HashMap::new(),
            starts: HashSet::new(),
            ends: HashSet::new(),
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
    }

    /// Whether `name` is in the text once.
    pub(super) fn once(&self, name: &str) -> bool {
        self.count.get(name) == Some(&1)
    }

    /// Whether `name` is in the text once, nothing in it can spell the name
    /// from pieces, and no other name there has its `part` (which may be all
    /// of a name of several parts).
    pub(super) fn only_mention(&self, name: &str, part: &str) -> bool {
        let cuts = || name.char_indices().map(|(at, _)| at).skip(1);
        self.once(name)
            && self.parts.get(&part.to_lowercase()).is_none_or(|&n| n == 1)
            && !cuts().any(|at| self.starts.contains(&name[..at]))
            && !cuts().any(|at| self.ends.contains(&name[at..]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_slip() {
        for (written, meant, expected) in [
            ("braek", "break", Some(Slip::Swapped('a', 'e'))),
            ("brek", "break", Some(Slip::Dropped('a'))),
            ("breeak", "break", Some(Slip::Added('e'))),
            ("bresk", "break", Some(Slip::Replaced('s', 'a'))),
            ("brea", "break", Some(Slip::Dropped('k'))),
            ("breakk", "break", Some(Slip::Added('k'))),
            ("breka", "break", Some(Slip::Swapped('k', 'a'))),
            ("pt", "put", Some(Slip::Dropped('u'))),
            ("sét", "set", Some(Slip::Replaced('é', 'e'))),
            // The same name, two slips, or another first character.
            ("break", "break", None),
            ("berak", "bresk", None),
            ("bk", "break", None),
            ("breaker", "break", None),
            ("rbeak", "break", None),
            ("reak", "break", None),
            ("abreak", "break", None),
            ("map", "lmap", None),
            ("", "", None),
            ("", "a", None),
        ] {
            assert_eq!(slip(written, meant), expected, "{written} {meant}");
        }
    }

    #[test]
    fn parts_of_names() {
        assert_eq!(parts("clock_period"), ["clock", "period"]);
        assert_eq!(parts("coreLlx"), ["core", "Llx"]);
        assert_eq!(parts("CLOCK_PERIOD"), ["CLOCK", "PERIOD"]);
        assert_eq!(parts("_a__b"), ["", "a", "", "b"]);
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
            ("get_sites", "get_sizes", None),
            ("get_tiles", "get_times", None),
            ("remove_fillers", "remove_filters", None),
            ("trace_cells", "trace_calls", None),
            ("cap_pinss", "cap_pins", Some("pinss")),
            ("mastre", "master", Some("mastre")),
            // One word, spelled in two ways.
            ("analyze_grid", "analyse_grid", None),
            ("optimize", "optimise", None),
            ("line_colour", "line_color", None),
            ("line_color", "line_colour", None),
            ("behaviours", "behaviors", None),
            ("die_center", "die_centre", None),
            ("labelled", "labeled", None),
            ("cancelling", "canceling", None),
            // Short parts, two parts, another first letter.
            ("coreUlx", "coreLlx", None),
            ("max_ns", "min_ns", None),
            ("clok_perod", "clock_period", None),
            ("eclock", "clock", None),
        ] {
            assert_eq!(misspelled_part(written, meant), expected, "{written}");
        }
    }

    #[test]
    fn misspelled_names() {
        for (written, meant, expected) in [
            // All that `misspelled_part` takes.
            ("clock_perod", "clock_period", Some("perod")),
            ("CLCOK_PERIOD", "CLOCK_PERIOD", Some("CLCOK")),
            // Short parts, the last letter, and the first one of a part.
            ("abc_rww", "abc_rw", Some("rww")),
            ("dbbu", "dbu", Some("dbbu")),
            ("argg_list", "arg_list", Some("argg")),
            ("sdc_fil", "sdc_file", Some("fil")),
            ("use_footprin", "use_footprint", Some("footprin")),
            ("outfilee", "outfile", Some("outfilee")),
            ("final_ilepath", "final_filepath", Some("ilepath")),
            ("run_apth", "run_path", Some("apth")),
            // The border of two parts.
            (
                "synthf_ull_args",
                "synth_full_args",
                Some("synthf_ull_args"),
            ),
            ("maxglayer", "max_layer", Some("maxglayer")),
            ("clock__period", "clock_period", Some("clock__period")),
            // The last letter twice, or the last two swapped.
            ("read_argss", "read_args", Some("argss")),
            ("clkk", "clk", Some("clkk")),
            ("deda", "dead", Some("deda")),
            // Two ways to join words, letter case, a digit.
            ("maxlayer", "max_layer", None),
            ("clock_period", "clock__period", None),
            ("clock_Period", "clock_period", None),
            ("layer2", "layer1", None),
            ("layer1", "layer", None),
            // Another end.
            ("corners", "corner", None),
            ("corner", "corners", None),
            ("placed", "place", None),
            ("router_dir", "route_dir", None),
            ("vddd", "vdda", None),
            ("clkp", "clk", None),
            ("clkb_net", "clka_net", None),
            ("bankn", "bankp", None),
            // One letter, or a word of its own.
            ("clk_n", "clk_p", None),
            ("row_w", "row_h", None),
            ("tech_def", "tech_lef", None),
            ("setup_tns", "setup_wns", None),
            ("core_ulx", "core_llx", None),
            ("coreUlx", "coreLlx", None),
            ("max_stack", "max_slack", None),
            ("libs_dir", "lib_dir", None),
            ("line_color", "line_colour", None),
            // Two slips, or another first letter.
            ("max_ns", "min_ns", None),
            ("clokc_perod", "clock_period", None),
            ("lock", "clock", None),
        ] {
            assert_eq!(misspelled_name(written, meant), expected, "{written}");
        }
    }

    #[test]
    fn names_that_are_near() {
        for (written, meant) in [
            ("run_plcaement", "run_placement"),
            ("run_placemnt", "run_placement"),
            ("run_placcement", "run_placement"),
            ("run_plasement", "run_placement"),
            ("run_placemetn", "run_placement"),
            ("runPlcement_x", "runPlacement_x"),
            ("RUN_PLCEMENT", "RUN_PLACEMENT"),
            ("part_prat_part", "part_part_part"),
        ] {
            assert!(
                near_names(written, |_| true).iter().any(|n| n == meant),
                "{written}: {meant}"
            );
            assert_eq!(near_names(written, |n| n == meant), [meant]);
            assert_eq!(near_names(written, |_| false), Vec::<String>::new());
        }
        for written in ["", "_", "a__b", "get_x", "run_all", "corner_é"] {
            for name in near_names(written, |_| true) {
                assert!(misspelled_part(written, &name).is_some(), "{written}");
            }
        }
        assert_eq!(near_names("run_all", |_| true), Vec::<String>::new());
    }
}
