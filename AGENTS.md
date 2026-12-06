# AGENTS.md

Instructions for coding agents are in `CLAUDE.md` (layout, commands, conventions) and `docs/HANDOFF.md`
(current state, owner's rules, what's next). Read both before changing anything.

## Standing execution instructions for v1

- Continue autonomously through all remaining Phase 6 and Phase 7 requirements until SSHX v1 is complete, tested, and ready to release. Use `SPEC.md` and `docs/plan.md` as the source of truth.
- Treat completed features, PRs, green CI, merges, and phase completions as milestones. Submit focused PRs and proceed immediately to the next unfinished requirement. Share progress while work continues.
- Investigate and resolve test failures independently. Preserve the existing architecture, security standards, test coverage, and documentation. Ask the owner before changing the stack or dropping a requirement. Avoid unrelated scope.
- Complete application polish, installer packaging, regression testing, and release preparation. At each phase closeout, verify tests, update the changelog, commit, and report what works, what remains, and any decisions to review.
- Stop only for a genuine blocker, required owner approval, an execution limit, or completion of the entire v1 specification. If execution stops, explicitly state why and what remains.
