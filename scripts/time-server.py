#!/usr/bin/env python3
"""Times `plume server` from an edit to its diagnostics, by hand.

    python3 scripts/time-server.py PLUME FOLDER FILE [EDITS]

Opens FILE (relative to the workspace folder FOLDER) with the binary PLUME,
and times EDITS (default 5) edits of two kinds: a line added to the body of
the first proc, and a `source` of a file beside FILE added at the end and
taken out again. Both rounds run twice, with a pause after each in which the
server may read every file again. A last round sends each edit 2.05 s after
the one before it was answered, when the server has begun to look for changes
on disk.

Every publish's diagnostics go to stdout, so that two binaries are compared
with `diff`; the times and the server's peak memory go to stderr. Each time
includes the server's 100 ms debounce. Python 3's standard library only; the
peak memory is Linux's.
"""

import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time

PAUSE = 5.0


class Server:
    def __init__(self, plume, folder, config_home):
        env = dict(os.environ, XDG_CONFIG_HOME=config_home)
        self.child = subprocess.Popen(
            [plume, "server"],
            cwd=folder,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )

    def send(self, message):
        body = json.dumps(dict(message, jsonrpc="2.0")).encode()
        self.child.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.child.stdin.flush()

    def receive(self):
        length = None
        while True:
            line = self.child.stdout.readline()
            if not line:
                sys.exit("the server went away")
            if line == b"\r\n":
                break
            name, _, value = line.partition(b":")
            if name.lower() == b"content-length":
                length = int(value)
        return json.loads(self.child.stdout.read(length))

    def published(self, uri, version):
        """Waits for the diagnostics of `version`, printing what comes."""
        while True:
            message = self.receive()
            method = message.get("method")
            params = message.get("params", {})
            if method == "window/showMessage":
                print("message:", params["message"])
            if method != "textDocument/publishDiagnostics" or params["uri"] != uri:
                continue
            print(f"version {params['version']}:")
            for found in params["diagnostics"]:
                start = found["range"]["start"]
                print(
                    f"  {start['line'] + 1}:{start['character'] + 1}"
                    f" {found['code']} {found['message']}"
                )
            if params["version"] == version:
                return

    def peak_memory(self):
        status = pathlib.Path(f"/proc/{self.child.pid}/status")
        if not status.exists():
            return "unknown"
        return re.search(r"VmHWM:\s*(.*)", status.read_text()).group(1)


def main():
    if len(sys.argv) not in (4, 5):
        sys.exit(__doc__)
    plume = os.path.abspath(sys.argv[1])
    folder = pathlib.Path(sys.argv[2]).resolve()
    file = folder / sys.argv[3]
    edits = int(sys.argv[4]) if len(sys.argv) == 5 else 5
    text = file.read_text(errors="replace")

    body = re.search(r"^[ \t]*proc\b.*\{[ \t]*\n", text, re.MULTILINE)
    if body is None:
        sys.exit(f"{file} has no proc whose body starts a line")
    beside = sorted(p.name for p in file.parent.glob("*.tcl") if p != file)
    sibling = beside[0] if beside else "no_such_file.tcl"
    source = f"source [file join [file dirname [info script]] {sibling}]\n"

    uri = file.as_uri()
    version = 1
    with tempfile.TemporaryDirectory() as config_home:
        server = Server(plume, folder, config_home)

        def timed(what, new):
            nonlocal version
            version += 1
            start = time.monotonic()
            server.send(
                {
                    "method": "textDocument/didChange",
                    "params": {
                        "textDocument": {"uri": uri, "version": version},
                        "contentChanges": [{"text": new}],
                    },
                }
            )
            server.published(uri, version)
            times.setdefault(what, []).append(time.monotonic() - start)

        server.send(
            {
                "id": 1,
                "method": "initialize",
                "params": {
                    "processId": None,
                    "rootUri": None,
                    "capabilities": {},
                    "workspaceFolders": [{"uri": folder.as_uri(), "name": "w"}],
                },
            }
        )
        server.send({"method": "initialized", "params": {}})
        start = time.monotonic()
        server.send(
            {
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": uri,
                        "languageId": "tcl",
                        "version": version,
                        "text": text,
                    }
                },
            }
        )
        server.published(uri, version)
        print(f"first publish: {time.monotonic() - start:.2f} s", file=sys.stderr)

        times = {}
        for round_ in range(2):
            for n in range(edits):
                line = f"    puts plume_timing_{round_}_{n}\n"
                timed("proc body", text[: body.end()] + line + text[body.end() :])
            for n in range(edits):
                timed("source added", text + "\n" + source)
                timed("source removed", text)
            time.sleep(PAUSE)
        line = "    puts plume_timing_quiet_{}\n"
        for n in range(edits + 1):
            # The first only sets the clock.
            what = "after a quiet time" if n else "quiet round, not counted"
            timed(what, text[: body.end()] + line.format(n) + text[body.end() :])
            time.sleep(2.05)
        for what, taken in times.items():
            shown = " ".join(f"{t * 1000:.0f}" for t in taken)
            median = sorted(taken)[len(taken) // 2]
            print(
                f"{what}: median {median * 1000:.0f} ms ({shown})",
                file=sys.stderr,
            )
        print(f"peak memory: {server.peak_memory()}", file=sys.stderr)
        server.send({"id": 2, "method": "shutdown"})
        server.send({"method": "exit"})
        server.child.stdin.close()
        server.child.wait()


if __name__ == "__main__":
    main()
