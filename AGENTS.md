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
  3. run `cargo fmt`, `cargo clippy --all-targets` and `cargo test`;
  4. then push, and open the pull request.

## Checks

`cargo fmt`, `cargo clippy --all-targets` (pedantic, from Cargo.toml) and
`cargo test` must pass: CI runs the three on each push.
