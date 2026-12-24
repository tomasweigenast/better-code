use alacritty_terminal::term::TermMode;

use crate::keys::Mods;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press(MouseButton),
    Release(MouseButton),
    /// A move, with the button held, if any.
    Move(Option<MouseButton>),
    WheelUp,
    WheelDown,
}

/// Encodes a mouse report for the cell at (`col`, `row`), if the program asked
/// for that kind of event.
pub(crate) fn encode(
    action: MouseAction,
    m: Mods,
    col: usize,
    row: usize,
    mode: TermMode,
) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let button = |b: MouseButton| match b {
        MouseButton::Left => 0u8,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    let (mut code, release) = match action {
        MouseAction::Press(b) => (button(b), false),
        MouseAction::Release(b) => (button(b), true),
        MouseAction::Move(Some(b)) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => {
            (32 + button(b), false)
        }
        MouseAction::Move(None) if mode.contains(TermMode::MOUSE_MOTION) => (35, false),
        MouseAction::Move(_) => return None,
        MouseAction::WheelUp => (64, false),
        MouseAction::WheelDown => (65, false),
    };
    code += 4 * m.shift as u8 + 8 * m.alt as u8 + 16 * m.ctrl as u8;
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{};{}{end}", col + 1, row + 1).into_bytes());
    }
    // The original encoding: one byte per coordinate, no button on release.
    if release {
        code = (code & !0b11) | 3;
    }
    let coord = |v: usize| u8::try_from(v + 33).ok();
    Some(vec![0x1b, b'[', b'M', 32 + code, coord(col)?, coord(row)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports() {
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        let m = Mods::default();
        let press = MouseAction::Press(MouseButton::Left);
        assert_eq!(encode(press, m, 4, 9, TermMode::NONE), None);
        assert_eq!(encode(press, m, 4, 9, sgr).unwrap(), b"\x1b[<0;5;10M");
        assert_eq!(encode(MouseAction::Release(MouseButton::Right), m, 0, 0, sgr).unwrap(), b"\x1b[<2;1;1m");
        assert_eq!(encode(MouseAction::Move(None), m, 0, 0, sgr), None);
        assert_eq!(
            encode(MouseAction::Move(None), m, 0, 0, sgr | TermMode::MOUSE_MOTION).unwrap(),
            b"\x1b[<35;1;1M"
        );
        assert_eq!(encode(MouseAction::WheelDown, m, 0, 0, sgr).unwrap(), b"\x1b[<65;1;1M");
        assert_eq!(encode(press, m, 0, 0, TermMode::MOUSE_REPORT_CLICK).unwrap(), b"\x1b[M !!");
        // Out of range for the original encoding.
        assert_eq!(encode(press, m, 300, 0, TermMode::MOUSE_REPORT_CLICK), None);
    }
}
