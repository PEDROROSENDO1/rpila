---
name: smithay-bump
description: How to move the smithay dependency's rev forward in Cargo.toml, including Pila's fork (igalmarino/smithay, branch pila) and its rev-<sha> tags. Use when bumping Smithay, rebasing the fork or dropping a fork fix that landed upstream.
---

# Bumping Smithay

Always make a Smithay bump its own commit:

1. Read Smithay's `CHANGELOG.md` and git log since the previously pinned `rev`.
2. While Pila uses its fork (`Cargo.toml` documents the upstream base `rev` and each carried fix):
   - Tag the previously pinned commit on the fork as `rev-<sha>` so older releases remain
     buildable.
   - Rebase the `pila` branch onto the new upstream `rev` (or switch back to upstream Smithay once
     all carried fixes land—each fix has a test that fails without it).
   - Because the dev container has no git network access, update the branch through the GitHub API
     once the user approves.
3. Run the full test suite (`cargo test`), `scripts/check --nested`, and `scripts/apps`, and ask
   the user to verify bare metal (`udev/`).
