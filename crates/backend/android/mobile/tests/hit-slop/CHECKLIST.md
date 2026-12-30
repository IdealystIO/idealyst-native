# Hit slop on Android: emulator checklist

Run by hand on an emulator, on Nicho's go, with a probe app that has the
controls below (28 dp controls with `min_hit_size: 44`, unless a step says
otherwise). Pin the emulator with `ANDROID_SERIAL` first: `adb` without it
may pick a kiosk tablet. Inject touches with `adb shell input` (`tap`,
`swipe`, `motionevent` where the OS has it) and a mouse with the emulator's
virtual mouse. Read the result off the screen (a press counter and the pressed
style), not off the logs.

The probe app is `examples/hit-slop-demo`: sections 1 to 13 hold the steps below, each control with a press counter and a `test_id` (sections 1 to 7 are UC-1 to UC-7).

Every press that should reach a control fires exactly once and shows the
pressed state while the finger is down.

`run-host.sh` in this folder checks the moved events without an emulator:
it runs `RustHitSlop.kt` over Android's own `MotionEvent` and view dispatch
(layoutlib, from Android Studio), and `cargo test -p backend-android-mobile`
runs it too. It does not cover the JNI call or the scan for controls, which
need a window; the steps below do.

## Driving it with adb

- Switch the emulator to three-button navigation first. With gestures, a
  sideways drag that starts near the left edge is Android's Back.
- A vertical move of more than 8 dp scrolls the page, on a box as in slop.
  Read positions again before each press, and keep the moves of step 8
  sideways or under 8 dp.
- A toast lasts a few seconds: show it and tap it in one `adb shell` command.
- Two fingers (step 12) and a pen (step 14): `sendevent` as root on the
  emulator's `virtio_input_multi_touch_1`; `ABS_MT_TOOL_TYPE` 1 is a pen. A
  mouse: `adb shell hid -` with a mouse descriptor.

## Use cases

1. **UC-1 near miss.** Tap 6 dp below a 28 dp icon button on empty space:
   it shows pressed and fires on release. Repeat above, left and right of it.
2. **UC-2 two neighbours.** Two such buttons 10 dp apart. A tap 4 dp from the
   left one presses the left one; a tap on the right one's box presses the
   right one.
3. **UC-3 button in a row.** A pressable row with a small button at its
   trailing end. A tap 5 dp from the button fires the button and not the row.
   A tap elsewhere on the row fires the row.
4. **UC-4 scrolled edge.** A button flush with the bottom edge of a scroller.
   A tap below the scroller does not press it.
5. **UC-5 swipe.** A swipe that starts in a button's slop inside a list
   scrolls the list and presses nothing: the button drops its pressed state
   when the list takes the gesture, and no click fires.
6. **UC-6 covered.** A toast over a button. A tap on the toast, near the
   button, presses the toast (or nothing) and not the button.
7. **UC-7 text field.** A tap 5 dp above a field with slop focuses it and
   raises the keyboard; the keyboard does not close at the lift.

## What only a device shows

8. **Release inside and outside the tap area (the press completes only inside
   it).** Press in a button's slop and, without lifting, move the finger
   within the tap area (toward the button, across it, away from it but still
   within 8 dp of the box): lift, and the button fires. Move the finger out of
   the tap area (past the reach on any side, including the side the press
   began on): the pressed state ends and a lift fires nothing.
9. **Press-down pressable.** `PressActivation::Down`: a tap in the slop
   fires on the down, not on the lift. The held-press reports (a menu that
   follows the finger) read the finger's own position.
10. **`on_touch` positions.** A view with `on_touch` and slop: the reported
    `position` is the finger's, which is outside the box for a press in
    slop; `window_position` likewise.
11. **Long press.** A long press in the slop fires once, at the usual delay.
12. **Two fingers.** A finger on one button's slop and a second on another's:
    both press; lift the first, the second stays pressed; lift the second,
    it fires. A second finger on empty space adds no press.
13. **Interrupted gesture.** Start a press in slop, then force a cancel (pull
    the notification shade, or `adb shell input keyevent HOME`), return and
    tap on a plain spot: nothing is pressed, and a tap on a box behaves as
    before (no leftover shift).
14. **Mouse and pen.** Mouse: a primary click in slop presses the control; a
    secondary click in slop does nothing (the box only); hover over the slop
    shows no hover state. A pen with its tip: as a finger.
15. **Keyboard.** A tap in a different control's slop while a field has
    focus fires the control and keeps the keyboard up, as a tap on its box
    does. A tap in the field's own slop keeps it too. A tap on empty space
    closes it.
16. **Modal, popover and layers.** A tap beside a popover's edge button
    dismisses the popover and presses nothing in the app. A button at the
    edge of the app under a click-through overlay (`pointer_events: None`)
    still gets its slop.
17. **Disabled.** A disabled control's slop press fires nothing, and the app
    beneath it hears nothing.
18. **Slider.** A tap in a neighbour's slop that overlaps a slider's box moves
    the slider (its own box beats the neighbour's slop). The slider has no slop.
19. **Rotation and scale.** A control inside a scaled or rotated parent: a
    tap in its slop presses it, and `on_touch` reports the finger's position
    in the control's own space.
20. **No cost without slop.** With no view asking for slop, a swipe and a tap
    behave as before, and no touch is delayed.
21. **Swipe that starts in slop.** In a vertical list, put the finger 6 to
    10 dp below a small button (inside its tap area) and swipe up: the list
    follows the finger from the first pixel, with no stall and no jump. Repeat
    with the finger above the button, swiping down. In a horizontal pager the
    same, sideways. The button does not fire when the swipe ends.
22. **Toast host mounted.** On a page with a `ToastHost` mounted and no toast
    showing, a tap in a small button's slop still presses it. Show a toast: a
    tap beside the card still reaches the page, a tap on the card does not
    press the button beneath it.
23. **Split screen and the keyboard.** In split screen (and freeform), focus a
    text field, then tap in the slop of a button: the button fires and the
    keyboard stays up as for a tap on its box. Tap in the field's own slop: the
    keyboard stays.
24. **Focus-only view.** A `view(focusable = true)` with no handler, a small
    box and `min_hit_size`: a tap in its slop focuses it.
