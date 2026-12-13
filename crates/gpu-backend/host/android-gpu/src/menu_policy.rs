//! The edit menu's commands as `RustGpuView` carries them: one bit per
//! command, so the floating `ActionMode` lists exactly the commands the
//! engine's menu offers (`render_wgpu::Host::edit_menu`), in the order
//! the bits run, and a picked item names its command by its bit.
//!
//! The Kotlin side's `EDIT_ITEMS` lists the platform items (`android.R.id`
//! and `android.R.string`, so the words are Android's own) in this same
//! order.

use render_wgpu::EditCommand;

/// Each command's bit, lowest first: the menu's order.
const ORDER: [EditCommand; 4] = [EditCommand::Cut, EditCommand::Copy, EditCommand::Paste, EditCommand::SelectAll];

/// The bit set for `commands`.
pub fn bits(commands: &[EditCommand]) -> i32 {
    ORDER.iter().enumerate().filter(|(_, c)| commands.contains(c)).fold(0, |acc, (i, _)| acc | (1 << i))
}

/// The command a picked item's bit names; `None` for anything else.
pub fn command(bit: i32) -> Option<EditCommand> {
    ORDER.iter().enumerate().find(|(i, _)| bit == 1 << i).map(|(_, c)| *c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_round_trip_through_their_bits() {
        for (i, c) in ORDER.iter().enumerate() {
            assert_eq!(bits(&[*c]), 1 << i);
            assert_eq!(command(1 << i), Some(*c));
        }
        assert_eq!(bits(&[EditCommand::SelectAll, EditCommand::Copy]), 0b1010);
        assert_eq!(command(0b11), None, "an item names one command");
        assert_eq!(command(0), None);
    }
}
