# 1.2.0-beta.10 text treatment fixture

`text-treatments.capy` was written from a clean checkout of commit
`d117de0c6819645139f15033b74af26d33745998` (`v1.2.0-beta.10`) using that
commit's `layer-text::Composer` (`capy-text/1`) and `layer-core::package::codec`.

It holds one vector layer with two text items composed with Adwaita Sans:
- `"ABCD"` with tight tracking (`-0.25 em`), half-alpha black fill, and an
  overlapping each-letter turn (`0.35 rad`, centered, opacity `0.5`).
- `"ABC"` stacked with tight tracking (`-0.35 em`), an outer whole treatment
  (`order: 5`, opacity `0.9`), and an inner whole treatment on `"B"`
  (opacity `0.5`).

`rtl-treatment.capy` was written the same way from the same commit. It holds
`"در"` in Amiri, `"د"` at 40 px and `"ر"` at 20 px, with a whole treatment that
moves both letters down by 1 em. The beta took the em from the letter on the
left, so it saved the ink and the caret stops at y=20.

Never edit or re-save these files.
