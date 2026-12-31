# Nested scrolling and scroller borders on Android: emulator checklist

`cargo test -p backend-android-mobile --test scroll_host` runs `run-host.sh`:
the scrollers under Android's own touch dispatch and software drawing, with no
device. The steps below are what it leaves: injected touches on a real window,
flings, the hardware renderer and the real `RecyclerView`.

The probe app is `examples/hit-slop-demo`, section 5: a 260 dp list
(`s5-list`) and a horizontal strip (`s5-strip`) in the page's own scroller,
with their offsets on screen (`s5-list-offset`, `s5-strip-offset`). Pin the
emulator with `ANDROID_SERIAL` first. Take positions from the Robot
(`find_element` on the `test_id`) or a screenshot, in px, again after every
page move. "Drag" is `adb shell input swipe x1 y1 x2 y2 1500`, slow enough not
to fling.

## Nested scrolling (#4336)

1. Drag up 100 dp from the middle of `s5-list`, on a row's text. The list
   offset reads about 100 less the slop, and the page does not move.
2. Drag down 50 dp on the list. The offset falls and the page does not move.
3. Drag up on the list until its last row shows and the offset stops growing.
   The drag that gets there does not move the page, even when it is longer
   than what was left.
4. Drag up on the list once more. The page moves and the offset does not.
   At that offset the last row is whole, above the list's bottom border.
5. Scroll back until the list's offset is 0, then drag down on the list. The
   page moves down.
6. Drag up on the page beside the list. The page moves, the list does not.
7. Fling the list (`swipe` over 150 dp in 80 ms). It keeps moving after the
   lift, and the page does not.
8. Drag up starting on a small button in a row. The list scrolls and the
   button does not fire.
9. Drag `s5-strip` sideways: the strip scrolls. Drag up on it: the page does.
   Drag it left until the offset stops growing: the last cell is whole. In a
   page that also scrolls sideways, one more drag left moves the page.

With an app that has a `flat_list` in a scrolling page, a `scroll_view` inside
a `flat_list` row, or `overscroll_behavior: Contain` on the inner scroller:

10. A `scroll_view` in a list row takes a vertical drag until its edge; the
    next drag moves the list.
11. A `flat_list` in a page scrolls itself, and at its edge the page moves.
12. With `Contain`, step 4 moves nothing.

## Borders (#4337)

13. Drag `s5-strip` left by about 100 dp and take a screenshot. All four sides
    of its 1 dp border are on its box, and no line crosses the strip.
14. Drag `s5-list` up and take a screenshot. Its border is on its box too.
15. Type more text than fits into a one-line bordered `text_input`. The border
    stays on the field as the text scrolls.
