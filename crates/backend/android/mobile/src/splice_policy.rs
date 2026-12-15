//! ViewGroup insertion policy. JNI reports -1 for an unmounted child.
#[derive(Debug, PartialEq)]
pub(crate) enum Placement {
    Add(i32),
    Move(i32),
    Stay,
}

pub(crate) fn placement(index: usize, count: i32, old: i32) -> Placement {
    let reference = index.min(count as usize) as i32;
    if old < 0 {
        return Placement::Add(reference);
    }
    // Detaching an earlier child shifts the reference one slot left.
    let dest = reference - i32::from(old < reference);
    if dest == old {
        Placement::Stay
    } else {
        Placement::Move(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::{placement, Placement::*};

    #[test]
    fn keyed_reverse_never_adds_an_already_parented_row() {
        assert_eq!(placement(0, 3, 2), Move(0));
        assert_eq!(placement(1, 3, 1), Stay);
        assert_eq!(placement(2, 3, 1), Stay);
    }

    #[test]
    fn forward_move_uses_reference_from_before_detach() {
        assert_eq!(placement(3, 4, 0), Move(2));
        assert_eq!(placement(usize::MAX, 4, 1), Move(3));
        assert_eq!(placement(4, 4, 3), Stay);
        assert_eq!(placement(usize::MAX, 4, -1), Add(4));
        assert_eq!(placement(0, 0, -1), Add(0));
    }
}
