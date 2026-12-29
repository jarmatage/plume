//! Whether a command runs when the file is loaded, in this interpreter, and
//! what may be loaded before it.

use plume_analysis::{Command, CommandId};
use plume_syntax::{TextRange, TextSize};

use super::{Ctx, Doubt};

impl Ctx<'_> {
    pub(super) fn before_require(&self, id: CommandId) -> Result<(), Doubt> {
        self.unconditional(id)?;
        if self.context.required_before.anything {
            return Err(Doubt::AnythingLoaded(None));
        }
        let end = self.model.commands[id].node.text_range().end();
        let mut before: Vec<TextRange> = self.computed_loads().collect();
        before.retain(|range| range.start() < end);
        let first = before.into_iter().min_by_key(|range| range.start());
        first.map_or(Ok(()), |range| Err(Doubt::AnythingLoaded(Some(range))))
    }

    /// The commands of the file that may load any package: a `package require`
    /// of a computed name, code plume can't read, and a `source` or `package
    /// require` of a file that has such code.
    fn computed_loads(&self) -> impl Iterator<Item = TextRange> {
        let context = self.context;
        let requires = context.requires.iter().filter(|r| r.name.is_none());
        let edges = context.required_by_edges.iter();
        requires
            .map(|r| r.range)
            .chain(context.dynamic_loads.iter().copied())
            .chain(edges.filter(|(_, l)| l.anything).map(|(range, _)| *range))
    }

    /// Whether `package` is required before command `id`: in a chain that
    /// reaches the file, by the file itself in any form (a probe, a proc body
    /// that may have run), or in a file that it loads.
    /// A command in the call's own words runs before it, and one that contains
    /// the call starts before it.
    pub(crate) fn requires_before(&self, id: CommandId, package: &str) -> bool {
        let context = self.context;
        let end = self.model.commands[id].node.text_range().end();
        let before = |r: TextRange| r.start() < end;
        context.required_before.packages.contains(package)
            || context
                .requires
                .iter()
                .any(|r| before(r.range) && r.name.as_deref() == Some(package))
            || context
                .required_by_edges
                .iter()
                .any(|(r, loads)| before(*r) && loads.packages.contains(package))
    }

    /// Where the file first requires `package` while it is sourced, after
    /// command `id`.
    pub(crate) fn required_after(&self, id: CommandId, package: &str) -> Option<TextSize> {
        let end = self.model.commands[id].node.text_range().end();
        self.context
            .requires
            .iter()
            .filter(|r| r.load_time && !r.probe && r.name.as_deref() == Some(package))
            .map(|r| r.range.start())
            .filter(|&start| start >= end)
            .min()
    }

    /// Whether a file of the chains that reach this one requires `package`.
    pub(crate) fn required_in_chains(&self, package: &str) -> bool {
        self.context.required_in_chains.contains(package)
    }

    /// Whether command `id` runs whenever the code around it is loaded.
    pub(super) fn unconditional(&self, id: CommandId) -> Result<(), Doubt> {
        if self.model.commands[id].conditional {
            return Err(Doubt::Conditional(id));
        }
        Ok(())
    }

    /// What decides whether the conditional command `id` runs.
    pub(super) fn why_conditional(&self, id: CommandId) -> String {
        let node = &self.model.commands[id].node;
        let outer = node.ancestors().skip(1);
        let outer = outer.filter_map(|node| self.model.command_at(&node));
        let mut deciding = outer.filter(|&c| self.model.commands[c].path != ["namespace", "eval"]);
        match deciding.next() {
            Some(outer) => format!(
                "it is in {} on line {}, and may not run",
                self.called(outer),
                self.line_of(outer)
            ),
            None => "it may not run".to_owned(),
        }
    }

    /// Whether command `id` runs in this interpreter.
    pub(super) fn here(&self, id: CommandId) -> Result<(), Doubt> {
        if self.model.commands[id].placement.foreign {
            return Err(Doubt::OtherInterpreter(id));
        }
        Ok(())
    }

    /// Where the command that runs command `id` in another interpreter is.
    pub(super) fn why_foreign(&self, id: CommandId) -> String {
        let node = &self.model.commands[id].node;
        let mut outer = node.ancestors().skip(1);
        let eval = outer.find_map(|node| {
            let c = self.model.command_at(&node)?;
            (self.model.commands[c].path == ["interp", "eval"]).then_some(c)
        });
        match eval {
            Some(eval) => format!("line {} runs it in another interpreter", self.line_of(eval)),
            None => "it runs in another interpreter".to_owned(),
        }
    }

    /// Whether the file is loaded as far as the definition of the proc that
    /// command `id` makes.
    pub(super) fn loaded_as_far_as(&self, id: CommandId) -> Result<(), Doubt> {
        self.unconditional(id)?;
        let end = self.early_return.get_or_init(|| {
            let mut ids = 0..self.model.commands.len();
            ids.find(|&id| self.returns_early(id))
        });
        match *end {
            Some(end) if end < id => Err(Doubt::AfterReturn(end)),
            _ => Ok(()),
        }
    }

    /// Whether the script of the file may end at command `id`: a `return`
    /// outside a proc that only some runs reach. A bare `if ... return` has no
    /// command of its own.
    fn returns_early(&self, id: CommandId) -> bool {
        let model = self.model;
        let c = &model.commands[id];
        if c.placement.in_proc
            || c.placement.deferred
            || c.placement.foreign
            || model.never_runs(c.node.text_range())
        {
            return false;
        }
        // `catch` keeps a `return` from ending the file.
        if c.run_chain
            .iter()
            .any(|&id| is(model.commands[id].name.as_deref(), "catch"))
        {
            return false;
        }
        if is(c.name.as_deref(), "return") {
            return c.conditional && !fails(c);
        }
        is(c.name.as_deref(), "if")
            && c.binding.as_ref().is_some_and(|binding| {
                c.shapes
                    .iter()
                    .zip(&binding.roles)
                    .skip(2)
                    .any(|(s, role)| s.literal.as_deref() == Some("return") && !role.never_runs())
            })
    }
}

/// Whether a `return` is `return -code error`, which fails the file as
/// `error` does: no guard against defining something twice.
fn fails(c: &Command) -> bool {
    c.shapes.windows(2).any(|w| {
        w[0].literal.as_deref() == Some("-code")
            && matches!(w[1].literal.as_deref(), Some("error" | "1"))
    })
}

fn is(word: Option<&str>, name: &str) -> bool {
    word.is_some_and(|w| w.trim_start_matches("::") == name)
}
