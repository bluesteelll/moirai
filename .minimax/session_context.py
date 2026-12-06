#!/usr/bin/env python3
"""Moirai MCode layer: SessionStart pointer. Plain stdout with exit 0 becomes context for the agent."""
import sys

sys.stdout.write(
    "moirai MCode layer: read docs/m0/workflow-mcode.md before agent work; the unit workflow is the moirai-unit skill.\n"
    "<ORCH> = C:/orch/moirai (RESUME.md, RULINGS.md, kit/); role worktrees C:/moirai-wt/<role>; lanes C:/moirai-target/laneA|laneB.\n"
    "Git: commits on m0/<role> with the owner's identity; only the orchestrator merges into master and runs 'git push origin master'; "
    "never force, --no-verify, amend, stash, clean, restore, reset --hard, checkout --.\n"
    "Tools: rust-analyzer LSP (lsp__lsp_*) is available and an LSP query is a read bound by the unit's reading limit; "
    "rg is not installed, search with the grep tool.\n"
)
sys.exit(0)
