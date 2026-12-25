"""Records the replies the tests answer with, from the installed Herdr.

It starts a Herdr server of its own, with its own home folder and socket, builds
a session that covers the odd cases (unlabeled things, duplicate labels, labels
shaped like ids, a worktree group), and stops it. It never talks to a Herdr that
is already running. Only the standard library is needed.
"""

import json
import os
import re
import shutil
import socket
import subprocess
import tempfile
import time
from pathlib import Path

FIXTURES = Path(__file__).resolve().parent
# Socket paths are limited to about 100 bytes, which the usual temporary folder
# of macOS nearly fills.
ROOT = Path(tempfile.mkdtemp(prefix="hp-", dir="/tmp")).resolve()
SOCKET = ROOT / "h.sock"
HERDR = shutil.which("herdr") or "herdr"
# Nothing is inherited: a variable of the user's own session could lead there.
ENV = {
    "HOME": str(ROOT),
    "PATH": "/usr/bin:/bin",
    "SHELL": "/bin/sh",
    "TERM": "xterm-256color",
    "LANG": "en_US.UTF-8",
    "HERDR_SOCKET_PATH": str(SOCKET),
}


def call(method, **params):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(15)
        s.connect(str(SOCKET))
        line = json.dumps({"id": "1", "method": method, "params": params})
        s.sendall(line.encode() + b"\n")
        reply = json.loads(s.makefile("rb").readline())
    if "error" in reply:
        raise SystemExit(f"{method}: {reply['error']}")
    return reply["result"]


def git(folder, *args):
    who = ["-c", "user.name=x", "-c", "user.email=x@example.com"]
    command = ["git", "-C", str(folder), *who, *args]
    subprocess.run(command, check=True, env=ENV, capture_output=True)


def folder(name):
    path = ROOT / "repos" / name
    path.mkdir(parents=True, exist_ok=True)
    return str(path)


def workspace(name, label):
    made = call("workspace.create", cwd=folder(name), label=label, focus=False)
    return made["workspace"]["workspace_id"], made["tab"]["tab_id"], made["root_pane"]["pane_id"]


def tab(workspace_id, label=None):
    named = {"label": label} if label else {}
    made = call("tab.create", workspace_id=workspace_id, focus=False, **named)
    return made["tab"]["tab_id"], made["root_pane"]["pane_id"]


def split(pane, label=None):
    made = call("pane.split", target_pane_id=pane, direction="right", focus=False)
    pane = made["pane"]["pane_id"]
    if label:
        call("pane.rename", pane_id=pane, label=label)
    return pane


def agent(pane, state, name=None):
    call("pane.report_agent", pane_id=pane, source="fixture", agent="claude", state=state)
    if name:
        call("agent.rename", target=pane, name=name)


def build_session():
    repo = folder("pergamini")
    git(repo, "init", "-b", "main")
    git(repo, "commit", "--allow-empty", "-m", "x")
    for branch in ("fix", "docs"):
        git(repo, "worktree", "add", "-b", branch, f"{repo}-{branch}")
    initial = [w["workspace_id"] for w in call("session.snapshot")["snapshot"]["workspaces"]]

    pergamini, editor, api = workspace("pergamini", "pergamini")
    call("tab.rename", tab_id=editor, label="editor")
    call("pane.rename", pane_id=api, label="api")
    waiting = split(api)
    backend = split(waiting, "runner")
    closed, _ = tab(pergamini)
    _, logs = tab(pergamini)
    # The tab after it keeps number 3 and is now labelled 2.
    call("tab.close", tab_id=closed)
    _, runner = tab(pergamini, "tests")
    split(runner, "tests")
    call("pane.rename", pane_id=logs, label="logs")
    # The last label has the shape of another pane's id.
    split(split(logs, "logs"), api)

    # A second main checkout of the repository, and two linked ones.
    docs, _, _ = workspace("pergamini", "Pergamini Docs")
    for parent, branch in ((pergamini, "fix"), (docs, "docs")):
        path, label = f"{repo}-{branch}", f"pergamini-{branch}"
        call("worktree.open", workspace_id=parent, path=path, label=label, focus=False)

    notes, my_notes, _ = workspace("notes", "notes")
    workspace("notes", "notes")
    # Labelled with the id of another workspace.
    workspace("scratch", pergamini)
    call("tab.rename", tab_id=my_notes, label="My Notes")
    tab(notes, "twin")
    tab(notes, "twin")

    agent(backend, "working", "backend")
    agent(runner, "idle", "runner")
    agent(waiting, "blocked")
    snapshot = call("session.snapshot")["snapshot"]
    fix = next(w["workspace_id"] for w in snapshot["workspaces"] if w["label"] == "pergamini-fix")
    agent(next(p["pane_id"] for p in snapshot["panes"] if p["workspace_id"] == fix), "idle", "fixer")
    for unwanted in initial:
        call("workspace.close", workspace_id=unwanted)
    time.sleep(1)
    return pergamini, api


def record():
    pergamini, api = build_session()
    replies = {"snapshot": call("session.snapshot")}
    # Made after the snapshot, so their ids are new to it.
    blog = folder("blog")
    made = call("workspace.create", cwd=blog, label="blog", focus=False)
    replies["workspace_create"] = made
    cwd = folder("pergamini")
    replies["tab_create"] = call(
        "tab.create", workspace_id=pergamini, cwd=cwd, label="checks", focus=False
    )
    replies["pane_split"] = call(
        "pane.split", target_pane_id=api, direction="right", ratio=0.7, cwd=cwd, focus=False
    )
    pane = made["root_pane"]["pane_id"]
    time.sleep(1)
    replies["process_idle"] = call("pane.process_info", pane_id=pane)
    call("pane.send_text", pane_id=pane, text="sleep 100\n")
    time.sleep(1)
    replies["process_running"] = call("pane.process_info", pane_id=pane)
    return replies


def steady(text):
    """Replaces what differs from one recording to the next."""
    text = text.replace(str(ROOT), "/Users/polly")
    seen = {}
    text = re.sub(
        r"term_[0-9a-f]+", lambda m: seen.setdefault(m[0], f"term_{len(seen) + 1}"), text
    )
    pids = {}
    return re.sub(
        r'("(?:pid|shell_pid|foreground_process_group_id)": )(\d+)',
        lambda m: m[1] + str(pids.setdefault(m[2], 1001 + len(pids))),
        text,
    )


def stop(server):
    """Stops the server started here, by force if it takes too long.

    Always through its own handle: the user's Herdr runs under the same name.
    """
    server.terminate()
    try:
        server.wait(10)
    except subprocess.TimeoutExpired:
        server.kill()
        server.wait()


def main():
    server = subprocess.Popen(
        [HERDR, "server"],
        env=ENV,
        cwd=ROOT,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        for _ in range(100):
            if SOCKET.exists():
                break
            time.sleep(0.1)
        time.sleep(1)
        replies = record()
    finally:
        stop(server)
        shutil.rmtree(ROOT, ignore_errors=True)
    # Written only once everything was recorded, so a failure leaves no mix.
    for name, reply in replies.items():
        text = steady(json.dumps(reply, indent=1, ensure_ascii=False))
        (FIXTURES / f"{name}.json").write_text(text + "\n")
        print(f"recorded {name}.json")


main()
