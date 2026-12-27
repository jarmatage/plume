# Security

Report a vulnerability privately, with
[GitHub's form](https://github.com/jarmatage/plume/security/advisories/new).
Please don't open a public issue. Fixes go into the latest release only.

plume never runs the Tcl code it checks. It starts one process: a Tcl
interpreter, which it asks for its package path (see
[`tclsh`](docs/configuration.md#project-tclsh)). A way to make plume run anything
else, or write outside the files it is told to fix or format, is a vulnerability.
A crash or a hang on an odd input is an ordinary bug, so an issue is fine for it.
