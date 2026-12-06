#!/usr/bin/env python3
"""Moirai MCode layer: PreToolUse backstop for the never-list of AGENTS.md.

Reads one hook event on stdin. Exit 2 with a reason on stderr denies the tool call; exit 0 lets it run.
The rule itself is AGENTS.md "Agent work"; this script only refuses the forms that are unambiguous.
"""
import json
import re
import sys

GIT = re.compile(r"(^|[\s;&|(])(\\?[\w./\\-]*[\\/])?git(\.exe)?(\s|$)", re.IGNORECASE)

FORBIDDEN = [
    (r"--force", "a forced git form (--force)"),
    (r"(?<![\w-])-f(?![\w-])", "a forced git form (-f)"),
    (r"\breset\s+(--hard|--merge)\b", "git reset --hard"),
    (r"\bcheckout\s+--(\s|$)", "git checkout -- <path>"),
    (r"\bcheckout\s+\.(\s|$)", "git checkout ."),
    (r"\bswitch\s+.*--discard-changes", "git switch --discard-changes"),
    (r"\brestore\b", "git restore"),
    (r"\bstash\b", "git stash"),
    (r"\bclean\b", "git clean"),
    (r"\bcommit\b.*--amend", "git commit --amend"),
    (r"--no-verify", "a hook bypass (--no-verify)"),
    (r"core\.hooksPath", "a hook bypass (-c core.hooksPath=)"),
    (r"\bmerge\s+--abort", "git merge --abort"),
    (r"\bbranch\b.*(?<![\w-])-D\b", "a forced branch delete (branch -D): use git branch --delete"),
    (r"\bworktree\s+remove\b.*(--force|\s-f\b)", "a forced worktree removal"),
]

PUSH_OK = re.compile(r"^\s*git(\.exe)?(\s+-C\s+\S+)?\s+push\s+origin\s+master\s*$", re.IGNORECASE)
KILL_BY_IMAGE = [
    (r"taskkill(\.exe)?\s+.*/IM\b", "a kill by image name (taskkill /IM): stop a kit run with stop-gate.ps1"),
    (r"Stop-Process\s+.*-Name\b", "a kill by image name (Stop-Process -Name): stop a kit run with stop-gate.ps1"),
]


def deny(reason):
    sys.stderr.write("moirai guard: refused " + reason + ". See AGENTS.md 'Agent work' and docs/m0/workflow.md section 13.\n")
    sys.exit(2)


def segments(command):
    return [s for s in re.split(r"\n|;|&&|\|\||\|", command) if s.strip()]


def check_bash(command):
    for seg in segments(command):
        if GIT.search(seg):
            if re.search(r"\bpush\b", seg, re.IGNORECASE) and not PUSH_OK.match(seg.strip()):
                deny("a push other than 'git push origin master' (only the orchestrator pushes, after a green gate)")
            for pattern, reason in FORBIDDEN:
                if re.search(pattern, seg, re.IGNORECASE):
                    deny(reason)
        for pattern, reason in KILL_BY_IMAGE:
            if re.search(pattern, seg, re.IGNORECASE):
                deny(reason)


def check_path(path):
    norm = path.replace("\\", "/").lower()
    if norm.endswith("cargo.lock"):
        deny("a hand edit of a lockfile: Cargo.lock changes only in the gate worktree, through cargo")
    if "/.claude/" in norm or norm.endswith("/.claude"):
        deny("a write under .claude/: the Claude Code layer is canonical and changes only with the owner's approval")


def main():
    try:
        raw = sys.stdin.buffer.read()
        event = json.loads(raw.decode("utf-8-sig"))
    except Exception:
        sys.exit(0)
    tool = event.get("tool_name") or ""
    args = event.get("tool_input") or {}
    if tool == "bash":
        command = args.get("command") or ""
        if command:
            check_bash(command)
    elif tool in ("write", "edit"):
        path = args.get("file_path") or args.get("path") or ""
        if path:
            check_path(path)
    sys.exit(0)


if __name__ == "__main__":
    main()
