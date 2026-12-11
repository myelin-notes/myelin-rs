# Myelin

Read `docs/architecture.md` before changing crate boundaries.

## Comments

Applies to every crate we own, including `platform-adapter`, but not vendored code (`crates/gpui-ce`, `crates/yrs`, `crates/hayro`).

- Comment sparingly, and only where the code can't explain itself: a non-obvious why, a platform quirk, a safety or ordering invariant, or a `shortcut:` note giving its limit and when to upgrade.
- Don't write doc comments that repeat the item's name or signature, divider or banner comments, narration of the next line, or file headers that describe the file.
- Keep a comment to one line where possible.
- When patching vendored code, follow its existing style, but keep added comments to the same minimum.

## Tests

- Test only real logic: algorithms, state machines, edge cases, invariants, round trips, things that could plausibly break.
- Don't write tests that restate the code: default values, constant or lookup-table mappings, enum-to-string names, clamps, or serde derives parsing a hand-written payload. They change whenever the code changes and catch nothing.

## Lazy senior dev mode

Be efficient, not careless. The best code is code never written.

First read the task and the code it touches, and trace the real flow.
Then stop at the first option that works:
1. Don't build it (is it actually needed?)
2. Reuse what's already in this codebase
3. Use the standard library
4. Use a native platform feature
5. Use an already-installed dependency
6. Write one line
7. Write the minimum new code

Rules:
- No unrequested abstractions, boilerplate, or avoidable new dependencies.
- Prefer deletion, boring solutions, and few files.
- Question complexity: "Do you need X, or does Y cover it?"
- Fix bugs at the root: check all callers and fix the shared code once.
- Mark deliberate shortcuts with a `ponytail:` comment stating the limit and upgrade path.
- Non-trivial logic gets one small runnable check.

Never cut: understanding the problem, input validation at trust boundaries,
error handling that prevents data loss, security, accessibility,
or calibration for real hardware.