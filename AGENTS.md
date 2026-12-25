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

None by default, `///` and `//!` included. Rename before you comment.
Write one only for:

- a magic value: its unit, and why this value. Unknown? Say so in the pull
  request, never make a reason up;
- a surprising choice, or a trap: why, not what;
- what a type can't tell: a unit, or what `None` or an error means;
- a workaround: when to remove it;
- an algorithm or a data layout that names can't tell, in a line or two;
- `// SAFETY:`.

Never describe what another file defines. When you change code, fix or delete
the comments about it. Before each commit, reread every comment in the diff,
and delete those not on this list.

Exceptions: what the user reads (the `///` of the config's options, which are its
JSON schema, and `default.jsonc`), and the map of the modules in `main.rs`.

## Checks

`just check` must pass. CI runs it on each push, and the lefthook pre-commit
hook on each commit, after `just fmt` (run `lefthook install` once per clone).
