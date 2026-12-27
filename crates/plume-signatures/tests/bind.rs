//! Binding calls to data signatures: positional arguments, forms,
//! subcommands and options.

mod common;

use common::{b, registry, shapes};
use plume_signatures::Registry;
use plume_syntax::Dialect;
use proptest::prelude::*;

fn fixture() -> Registry {
    registry(include_str!("data/bind.toml"))
}

#[test]
fn bind_table() {
    let reg = fixture();
    let table: &[(&str, &str)] = &[
        (r"t-pos a {b}", "cmd value script"),
        (r"t-pos a b {c}", "cmd value value script"),
        (r"t-pos a", "cmd ? | wrong-args@-"),
        (r"t-pos a b c d", "cmd ? ? ? ? | wrong-args@4"),
        (r"t-var x {e}", "cmd var:r expr"),
        (r"t-var x 1 2 {e}", "cmd var:r value value expr"),
        (r"t-forms x", "cmd var:r"),
        (r"t-forms x 1", "cmd var:w+ value"),
        (r"t-forms", "cmd | wrong-args@-"),
        (r"t-forms a b c", "cmd ? ? ? | wrong-args@2"),
        (r"t-ens length s", "cmd sub value"),
        (r"t-ens len s", "cmd sub value"),
        (r"t-ens la s", "cmd sub value"),
        (r"t-ens l s", "cmd ? ? | ambiguous-subcommand@1"),
        (r"t-ens x", "cmd ? | unknown-subcommand@1"),
        (r"t-ens $s x", "cmd ? ? | dynamic"),
        (r"t-ens", "cmd | wrong-args@-"),
        (r"t-ens length", "cmd sub | wrong-args@-"),
        (r"t-ens nested deep {b}", "cmd sub sub script:global"),
        (r"t-opts -nocase a b", "cmd opt value value"),
        (r"t-opts -start 3 a", "cmd opt optval:value value"),
        (r"t-opts -var v a", "cmd opt optval:var:w+ value"),
        (r"t-opts -no a", "cmd opt value"),
        (r"t-opts -al a", "cmd ? ? | ambiguous-option@1"),
        (r"t-opts -x a b", "cmd ? ? ? | unknown-option@1"),
        (r"t-opts -start", "cmd value"),
        (r"t-opts -start a", "cmd ? ? | wrong-args@-"),
        (r"t-opts -var", "cmd value"),
        (r"t-opts -nocase -start", "cmd opt value"),
        (r"t-opts -nocase -nocase -start", "cmd opt opt value"),
        (r"t-opts -- -x", "cmd -- value"),
        (r"t-opts -nocase -- -x y", "cmd opt -- value value"),
        (r"t-opts -1 a", "cmd value value"),
        (r"t-opts $o a b", "cmd ? ? ? | dynamic"),
        (r"t-opts $o a", "cmd value value"),
        (r"t-opts {*}$x", "cmd ? | dynamic"),
        (
            r"t-after n d -body {x} -must",
            "cmd value value opt optval:script opt",
        ),
        (
            r"t-after n d -must -result r",
            "cmd value value opt opt optval:value",
        ),
        (r"t-after n d", "cmd ? ? | missing-option@-"),
        (
            r"t-after n d -must -bogus",
            "cmd ? ? ? ? | unknown-option@4",
        ),
        (r"t-after n d -must x", "cmd ? ? ? ? | wrong-args@4"),
        (r"t-after n", "cmd ? | wrong-args@-"),
        (r"t-exact -nocomp x", "cmd ? ? | unknown-option@1"),
        (r"t-exact -nocomplain x", "cmd opt value"),
        (r"t-exact -a x", "cmd opt value"),
        (r"t-hist", "cmd"),
        (r"t-hist in 3", "cmd sub value"),
        (r"t-hist ad x", "cmd ? ? | unknown-subcommand@1"),
        (r"t-hist add x", "cmd sub value"),
        (r"t-none", "cmd"),
        (r"t-none x", "cmd ? | wrong-args@1"),
        (r"::t-none", "cmd"),
        (r"nope a", "unknown"),
        (r"$cmd a", "unknown"),
    ];
    for (src, expected) in table {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

const TCL_SOURCE: &str =
    r#"(?:[ a-z0-9A-FUxé😀$\\\[\]{}"\;#\n\r\t\x0b\x0c()*:-]|\{\*\}|\$\{){0,300}"#;

const NAMES: &[&str] = &[
    "t-pos", "t-var", "t-forms", "t-ens", "t-opts", "t-after", "t-none", "t-exact", "t-hist",
];

proptest! {
    #[test]
    fn bind_never_panics(src in TCL_SOURCE) {
        let reg = fixture();
        for name in NAMES {
            let words = shapes(&format!("{name} {src}"));
            if let Some(binding) = reg.bind(Dialect::Tcl, &words) {
                prop_assert_eq!(binding.roles.len(), words.len());
            }
        }
    }
}
