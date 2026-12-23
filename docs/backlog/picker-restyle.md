# Restyle the session picker after hjkl's

2026-11-10

Asked by the owner ("the session picker looks kinda ugly"). `render.rs`
`draw_picker` draws one bordered box titled `{title} {matched}/{total}` with an
`[X]` button, a `> ` query row, the list and, for windows, a preview under a
rule. hjkl's (`apps/hjkl/src/render.rs`, `picker_overlay`) is a centred popup
with the query in its own box (`/ ` prompt, active border), the list in a second
box with a bold selection and matched characters in the search colour, and the
preview beside the list when wide enough (`hjkl_picker_tui::preview_pane`). Not
compared side by side in a terminal. The [refactor](../plan/22-refactor.md) asks
for its slices 17 and 25 first.

To decide:

- Does the session picker get a side preview, when it already previews the
  session in the whole client?
- Which tmux options give the colours (`pane-active-border-style`, `mode-style`,
  …) in place of hjkl's theme fields?
- Copy the drawing into tmxr, or share it through `hjkl-picker-tui`, which needs
  an hjkl change?

Recommendation: keep the session preview in the client, take the colours from
the border and mode styles, and copy the layout into tmxr, which needs no hjkl
release.
