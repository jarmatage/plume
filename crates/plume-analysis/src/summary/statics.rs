//! The values a file's text shows without running it, as sources and `auto_path` take them.

use super::globals::write_start;
use super::unread::hides_script;
use super::{Anchor, FileSummary, IfNeeded, SourceTarget, source_target};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use plume_signatures::Registry;
use plume_syntax::{
    Dialect, SyntaxElement, SyntaxKind, SyntaxNode, TextSize, WordShape, command_words, parse,
    word_shape,
};

use crate::model::{CommandId, FileModel, VarEventKind, value_at};
use crate::names::var_name_parts;
use crate::paths::{StaticEnv, normalize_path, static_value};
use crate::shadow::{Shadow, is_shadowed};

/// A variable that one top-level `set` gives a static value.
struct StaticVar {
    value: String,
    /// Where the `set` ends.
    end: TextSize,
    /// The value came from `info script`.
    info: bool,
}

/// What plume knows of the values path words read.
pub(super) struct Statics<'a> {
    /// The file's path: `info script` at load time.
    script: String,
    /// Path words may be static at all: no proc of the file shadows `file`,
    /// `list` or `info`.
    enabled: bool,
    /// The file is a `pkgIndex.tcl`, sourced with `dir` set: its directory,
    /// and where it stops being known: the start of the
    /// first top-level command that may write `dir`.
    dir: Option<(String, TextSize)>,
    /// The static variables, by name.
    vars: HashMap<String, StaticVar>,
    /// The environment variables whose values the project promises.
    env: &'a BTreeMap<String, String>,
}

impl<'a> Statics<'a> {
    pub(super) fn new(
        path: &Path,
        shadow: &Shadow,
        model: &FileModel,
        linked: &BTreeSet<String>,
        env: &'a BTreeMap<String, String>,
    ) -> Statics<'a> {
        let enabled = !["file", "list", "info"]
            .iter()
            .any(|n| is_shadowed(shadow, Dialect::Tcl, n));
        let mut writes: HashMap<&str, usize> = HashMap::new();
        // Commands that start after this may see another `dir`.
        let mut dir_until = TextSize::from(u32::MAX);
        for e in model.scope_events(0) {
            if matches!(
                e.kind,
                VarEventKind::Write { .. }
                    | VarEventKind::Link
                    | VarEventKind::PossibleWrite
                    | VarEventKind::Unset
            ) {
                *writes.entry(e.name.as_str()).or_default() += 1;
                if e.name == "dir" {
                    dir_until = dir_until.min(write_start(model, e.command));
                }
            }
        }
        let dir = path
            .file_name()
            .is_some_and(|n| n == "pkgIndex.tcl")
            .then(|| match path.parent().map(|p| p.to_string_lossy()) {
                Some(p) if !p.is_empty() => (p.into_owned(), dir_until),
                _ => (".".to_owned(), dir_until),
            });
        let mut statics = Statics {
            script: path.to_string_lossy().into_owned(),
            enabled,
            dir,
            vars: HashMap::new(),
            env,
        };
        if !enabled
            || model
                .scopes
                .first()
                .is_none_or(|s| s.dynamic_writes.is_some())
        {
            return statics;
        }
        for (id, c) in model.commands.iter().enumerate() {
            if c.scope != 0 || !model.runs_at_load(id) || c.conditional || c.path != ["set"] {
                continue;
            }
            let (Some(name), Some(word), 3) =
                (value_at(&c.shapes, 1), c.words.get(2), c.words.len())
            else {
                continue;
            };
            let plain =
                var_name_parts(name).is_some_and(|(base, element)| !element && base == name);
            if !plain || writes.get(name) != Some(&1) || linked.contains(&format!("::{name}")) {
                continue;
            }
            if let Some((value, anchor)) = statics.value(model, id, word, false) {
                let end = c.node.text_range().end();
                let info = anchor == Anchor::InfoScript;
                let var = StaticVar { value, end, info };
                statics.vars.insert(name.to_owned(), var);
            }
        }
        statics
    }

    /// The variables that `word`, a path word of command `id`, reads and may
    /// know: only at the top level, at load time, and only those set before
    /// the command. Only those it reads: a copy of every variable
    /// for every `set` took 35 s for 8,000 of them.
    fn vars_at(
        &self,
        model: &FileModel,
        id: CommandId,
        word: &SyntaxNode,
    ) -> BTreeMap<String, String> {
        let mut vars = BTreeMap::new();
        let c = &model.commands[id];
        if c.scope != 0 || !model.runs_at_load(id) {
            return vars;
        }
        let start = c.node.text_range().start();
        for name in word.descendants().filter_map(|node| read_name(&node)) {
            if let Some(var) = self.vars.get(&name).filter(|var| var.end <= start) {
                vars.insert(name, var.value.clone());
            } else if let Some((dir, until)) = &self.dir
                && name == "dir"
                && start <= *until
            {
                vars.insert(name, dir.clone());
            }
        }
        vars
    }

    /// The static value of `word`, a word of command `id`, and what it was
    /// built from. `info script` is this file while it is being sourced;
    /// with `guess`, also in a proc, method or lambda body, as a best guess
    /// (the file being sourced when the body runs is usually this one), but
    /// never in a callback or another interpreter.
    pub(super) fn value(
        &self,
        model: &FileModel,
        id: CommandId,
        word: &SyntaxNode,
        guess: bool,
    ) -> Option<(String, Anchor)> {
        if !self.enabled {
            return None;
        }
        let c = &model.commands[id];
        let vars = self.vars_at(model, id, word);
        let known = model.runs_at_load(id)
            || (guess && c.placement.in_proc && !c.placement.deferred && !c.placement.foreign);
        let script = known.then_some(self.script.as_str());
        let value = static_value(
            word,
            &StaticEnv {
                script,
                vars: &vars,
                env: self.env,
                global: c.scope == 0,
            },
        )?;
        Some((value, self.anchor(word)))
    }

    /// What a word with a static value was built from.
    fn anchor(&self, word: &SyntaxNode) -> Anchor {
        let mut reads_dir = false;
        for node in word.descendants() {
            match node.kind() {
                SyntaxKind::COMMAND => {
                    let words = command_words(&node);
                    let literal = |i: usize| words.get(i).and_then(|w| word_shape(w).literal);
                    if literal(0).as_deref() == Some("info")
                        && literal(1).as_deref() == Some("script")
                    {
                        return Anchor::InfoScript;
                    }
                }
                SyntaxKind::VAR_SUBST => {
                    let Some(name) = read_name(&node) else {
                        continue;
                    };
                    if self.vars.get(&name).is_some_and(|var| var.info) {
                        return Anchor::InfoScript;
                    }
                    reads_dir |= name == "dir"
                        && self
                            .dir
                            .as_ref()
                            .is_some_and(|(_, until)| node.text_range().start() <= *until);
                }
                _ => {}
            }
        }
        if reads_dir {
            Anchor::Dir
        } else {
            Anchor::Absolute
        }
    }

    /// Add the directories of an `auto_path` or module path addition `id`
    /// (words 2 on) to `s`: absolute static ones, else `dynamic_auto_path`
    /// (a relative one depends on the working directory).
    pub(super) fn auto_path(&self, model: &FileModel, id: CommandId, s: &mut FileSummary) {
        let c = &model.commands[id];
        for word in c.words.iter().skip(2) {
            match self.value(model, id, word, false) {
                Some((value, _)) if value.starts_with('/') => s.auto_path.push(
                    normalize_path(Path::new(&value))
                        .to_string_lossy()
                        .into_owned(),
                ),
                _ => s.dynamic_auto_path = true,
            }
        }
    }

    /// The fact of `package ifneeded NAME VERSION SCRIPT` command `id`.
    pub(super) fn ifneeded(
        &self,
        model: &FileModel,
        registry: &Registry,
        id: CommandId,
    ) -> Option<IfNeeded> {
        let c = &model.commands[id];
        if c.words.len() != 5 {
            return None;
        }
        let (name, version) = (value_at(&c.shapes, 2)?, value_at(&c.shapes, 3)?);
        let mut entry = IfNeeded {
            name: name.to_owned(),
            version: version.to_owned(),
            sources: Vec::new(),
            opaque: true,
            optional: false,
            range: c.words[4].text_range(),
        };
        let Some((script, anchor)) = self.value(model, id, &c.words[4], false) else {
            return Some(entry);
        };
        entry.opaque = false;
        // The script runs at the global level when the package is required:
        // `dir` is unset there and `info script` is the requiring file.
        let none = BTreeMap::new();
        let env = StaticEnv {
            script: None,
            vars: &none,
            env: self.env,
            global: true,
        };
        let root = parse(&script, registry).syntax_node();
        for command in root
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::COMMAND)
        {
            let top = command.parent().as_ref() == Some(&root);
            let words = command_words(&command);
            let shapes: Vec<_> = words.iter().map(word_shape).collect();
            let Some(name) = shapes.first().and_then(WordShape::value) else {
                entry.opaque = true;
                continue;
            };
            match name.strip_prefix("::").unwrap_or(name) {
                "source" if top => {
                    let target = match words.last() {
                        Some(word) if words.len() >= 2 => {
                            source_target(static_value(word, &env).map(|v| (v, anchor)))
                        }
                        _ => SourceTarget::Dynamic,
                    };
                    entry.opaque |= target == SourceTarget::Dynamic;
                    entry.sources.push(target);
                }
                "source" | "load" | "eval" | "uplevel" | "apply" | "interp" | "subst"
                | "tailcall" => entry.opaque = true,
                other if !registry.is_bundled(other) => entry.opaque = true,
                _ => entry.opaque |= hides_script(registry, &words, &shapes),
            }
        }
        Some(entry)
    }
}

/// The name the variable substitution `node` reads.
fn read_name(node: &SyntaxNode) -> Option<String> {
    if node.kind() != SyntaxKind::VAR_SUBST {
        return None;
    }
    let token = node
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::VAR_NAME)?;
    Some(token.text().to_owned())
}
