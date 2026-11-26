# Myelin

Read `docs/architecture.md` before changing crate boundaries.

## Comments

Applies to every crate we own, including `mobl-adapter`, but not vendored code (`crates/gpui-ce`).

- Comment sparingly, and only where the code can't explain itself: a non-obvious why, a platform quirk, a safety or ordering invariant, or a `shortcut:` note giving its limit and when to upgrade.
- Don't write doc comments that repeat the item's name or signature, divider or banner comments, narration of the next line, or file headers that describe the file.
- Keep a comment to one line where possible.
- When patching vendored code, follow its existing style, but keep added comments to the same minimum.

## Tests

- Test only real logic: algorithms, state machines, edge cases, invariants, round trips, things that could plausibly break.
- Don't write tests that restate the code: default values, constant or lookup-table mappings, enum-to-string names, clamps, or serde derives parsing a hand-written payload. They change whenever the code changes and catch nothing.
