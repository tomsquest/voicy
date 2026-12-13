# Working on voicy

## Workflow

- Each feature or large change goes on a branch of its own, never on main.
  Small changes (a README fix, say) go on main only when asked.
- Commit only once the change has been tried for real (live, on the
  microphone), not before.
- Publishing comes last, once the user has tried the branch live and is
  happy with the result. Then, before opening its pull request:
  1. run `/simplify`, and apply what it finds;
  2. run `/code-review high`, and fix every finding;
  3. then push, and open the pull request.

## Commits and pull requests

Conventional Commits, concise: `type: summary` (feat, fix, refactor, docs,
test, ci, build, chore), for commit messages and pull request titles.

## Comments

Few, and short. Comment only what the code can't say: a reason, a
constraint, a trap. Never what a name or a signature already says.

## Checks

`just check` must pass. CI runs it on each push, and the lefthook pre-commit
hook on each commit, after `just fmt` (run `lefthook install` once per clone).
