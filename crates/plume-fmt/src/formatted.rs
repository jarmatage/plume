//! A formatting that isn't given out before it is verified.

use std::fmt;

use plume_signatures::Registry;

use crate::verify::{Violation, content, meaning};

/// What [`format()`](crate::format()) and
/// [`format_lines`](crate::format_lines) return: the text they made of an
/// input, which only [`verified`](Formatted::verified) gives out, so that a
/// bug in the formatter can't change what a file says.
#[must_use = "a formatting is only a claim until it is `verified`"]
pub struct Formatted<'a> {
    input: &'a str,
    registry: &'a Registry,
    output: String,
    check: Check,
}

/// What `output` has to keep of `input`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Check {
    /// Its [`meaning`]: the output is a formatting of the whole input.
    Meaning,
    /// Its [`content`]: some lines of the input are as they were, line
    /// endings included.
    Content,
}

impl<'a> Formatted<'a> {
    /// `output` as a formatting of `input`, to be held to `check`.
    pub(crate) fn new(
        input: &'a str,
        registry: &'a Registry,
        output: String,
        check: Check,
    ) -> Formatted<'a> {
        Formatted {
            input,
            registry,
            output,
            check,
        }
    }

    /// The formatted text, once [`meaning`], or [`content`] for some lines,
    /// has found it to say what the input says. An input that was formatted
    /// already isn't looked at again.
    ///
    /// # Errors
    ///
    /// The first [`Violation`] found, which is a bug in the formatter.
    pub fn verified(self) -> Result<String, Violation> {
        if self.output != self.input {
            match self.check {
                Check::Meaning => meaning(self.input, &self.output, self.registry)?,
                Check::Content => content(self.input, &self.output, self.registry)?,
            }
        }
        Ok(self.output)
    }

    /// The formatted text as it is, for the tests and the fuzz target of this
    /// crate, which ask more of it than [`verified`](Formatted::verified)
    /// does. `plume` may not call it: its `template_gate` test looks.
    #[must_use]
    pub fn unverified_for_tests(self) -> String {
        self.output
    }
}

/// Leaves the text out.
impl fmt::Debug for Formatted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Formatted")
            .field("check", &self.check)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A formatter with a bug can't be had from outside, so what it would
    /// return is made here.
    #[test]
    fn a_broken_formatting_is_not_given_out() {
        let registry = Registry::bundled();
        let verified = |input, output: &str, check| {
            Formatted::new(input, &registry, output.to_owned(), check).verified()
        };
        for check in [Check::Meaning, Check::Content] {
            let good = verified("set  x 1\n", "set x 1\n", check);
            assert_eq!(good.as_deref(), Ok("set x 1\n"));
            assert!(matches!(
                verified("set  x 1\n", "set x 2\n", check),
                Err(Violation::Skeleton { .. })
            ));
        }
        // Only a whole text has to have line endings of one style.
        let (input, output) = ("set  x 1\r\nset y 2\r\n", "set x 1\nset y 2\r\n");
        assert_eq!(
            verified(input, output, Check::Meaning),
            Err(Violation::LineEndings)
        );
        assert_eq!(
            verified(input, output, Check::Content).as_deref(),
            Ok(output)
        );
    }

    /// What is formatted already is not verified: here the input has two
    /// styles of line endings, which no output may have.
    #[test]
    fn a_formatted_text_costs_no_check() {
        let registry = Registry::bundled();
        let text = "set x 1\r\nset y 2\n";
        assert!(meaning(text, text, &registry).is_err());
        let same = Formatted::new(text, &registry, text.to_owned(), Check::Meaning);
        assert_eq!(same.verified().as_deref(), Ok(text));
    }
}
