//! Screen snapshot of a server-side `Term` as a byte stream: what a client that lost the start of
//! a session's output (the ring dropped it) needs to show the screen and follow the modes the
//! program set long ago (mouse reporting, bracketed paste, cursor keys, alternate screen, ...).
//!
//! Replaying the ring from its first kept byte alone is not enough: that byte can sit in the
//! middle of an escape sequence or a frame, and the mode switches the program sent once at start
//! are gone. The client would then draw redraw frames on a screen they were not made for
//! (stacked copies of the agent's status lines) and treat clicks as local selection (the
//! program's buttons stop working).

use std::fmt::Write as _;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor};

/// Ends a synchronized update (`ESC[?2026l`).
const END_SYNC: &str = "\x1b[?2026l";
/// Starts a synchronized update (`ESC[?2026h`).
const BEGIN_SYNC: &str = "\x1b[?2026h";

/// Bytes that bring any terminal model to `term`'s state: the visible screen (text, colours,
/// attributes), the cursor (position, pen) and the modes. Robust to the state the receiver is
/// in: it first ends a synchronized update and any half-received escape sequence.
/// `in_sync`: the program is inside a synchronized update the snapshot does not contain yet;
/// the snapshot then leaves the receiver in one, so the rest of that frame lands in one piece.
pub fn screen<L: EventListener>(term: &Term<L>, in_sync: bool) -> Vec<u8> {
    let mode = *term.mode();
    let mut out = String::new();
    // ESC ends whatever sequence the receiver was in the middle of; `?2026l` also flushes a
    // synchronized update it was buffering. The snapshot itself is drawn as one update.
    out.push_str(END_SYNC);
    out.push_str(BEGIN_SYNC);
    out.push_str("\x1b[0m");
    // Screen buffer first: switching it saves / restores the cursor.
    out.push_str(if mode.contains(TermMode::ALT_SCREEN) {
        "\x1b[?1049h"
    } else {
        "\x1b[?1049l"
    });
    // Neutral modes for drawing: no insert, no origin mode, full scroll region.
    out.push_str("\x1b[4l\x1b[?6l\x1b[r\x1b[H\x1b[2J");

    let grid = term.grid();
    let cols = grid.columns();
    for r in 0..grid.screen_lines() {
        let row = &grid[Line(r as i32)];
        let last = (0..cols).rev().find(|&c| !is_blank(&row[Column(c)]));
        let Some(last) = last else { continue };
        let _ = write!(out, "\x1b[{};1H", r + 1);
        let mut pen: Option<String> = None;
        for c in 0..=last {
            let cell = &row[Column(c)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let sgr = sgr(cell);
            if pen.as_deref() != Some(sgr.as_str()) {
                out.push_str(&sgr);
                pen = Some(sgr);
            }
            if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) || cell.c == '\0' {
                out.push(' ');
                continue;
            }
            out.push(cell.c);
            if let Some(z) = cell.zerowidth() {
                out.extend(z.iter());
            }
        }
    }

    out.push_str("\x1b[0m");
    modes(&mut out, mode);
    let cursor = &grid.cursor;
    out.push_str(&sgr(&cursor.template));
    let _ = write!(
        out,
        "\x1b[{};{}H",
        cursor.point.line.0 + 1,
        cursor.point.column.0 + 1
    );
    out.push_str(END_SYNC);
    if in_sync {
        out.push_str(BEGIN_SYNC);
    }
    out.into_bytes()
}

/// A cell that looks like a cleared one (trailing ones are not drawn).
fn is_blank(cell: &Cell) -> bool {
    (cell.c == ' ' || cell.c == '\0')
        && cell.zerowidth().is_none()
        && matches!(cell.bg, Color::Named(NamedColor::Background))
        && !cell
            .flags
            .intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
}

/// Full SGR (from a reset) for a cell's pen.
fn sgr(cell: &Cell) -> String {
    let mut p: Vec<String> = vec!["0".into()];
    let f = cell.flags;
    for (flag, code) in [
        (Flags::BOLD, "1"),
        (Flags::DIM, "2"),
        (Flags::ITALIC, "3"),
        (Flags::INVERSE, "7"),
        (Flags::HIDDEN, "8"),
        (Flags::STRIKEOUT, "9"),
    ] {
        if f.contains(flag) {
            p.push(code.into());
        }
    }
    if f.contains(Flags::DOUBLE_UNDERLINE) {
        p.push("21".into());
    } else if f.contains(Flags::UNDERCURL) {
        p.push("4:3".into());
    } else if f.contains(Flags::DOTTED_UNDERLINE) {
        p.push("4:4".into());
    } else if f.contains(Flags::DASHED_UNDERLINE) {
        p.push("4:5".into());
    } else if f.contains(Flags::UNDERLINE) {
        p.push("4".into());
    }
    color(&mut p, cell.fg, 30, 90, 38);
    color(&mut p, cell.bg, 40, 100, 48);
    if let Some(u) = cell.underline_color() {
        color(&mut p, u, 0, 0, 58);
    }
    format!("\x1b[{}m", p.join(";"))
}

/// SGR parameters of one colour: `base` + 0..7 for the normal named colours, `bright` + 0..7 for
/// the bright ones (0 = use the indexed form), `ext` for indexed / RGB. Default colours (and the
/// named ones without a code) add nothing: the reset already selected them.
fn color(p: &mut Vec<String>, c: Color, base: u8, bright: u8, ext: u8) {
    match c {
        Color::Named(n) => {
            let i = n as usize;
            if i < 16 && base == 0 {
                p.push(format!("{ext};5;{i}"));
            } else if i < 8 {
                p.push((base as usize + i).to_string());
            } else if i < 16 {
                p.push((bright as usize + i - 8).to_string());
            }
        }
        Color::Indexed(i) => p.push(format!("{ext};5;{i}")),
        Color::Spec(rgb) => p.push(format!("{ext};2;{};{};{}", rgb.r, rgb.g, rgb.b)),
    }
}

/// Every mode the receiver may track, set or reset explicitly.
fn modes(out: &mut String, mode: TermMode) {
    let private = |out: &mut String, on: bool, n: u16| {
        let _ = write!(out, "\x1b[?{n}{}", if on { 'h' } else { 'l' });
    };
    // Mouse tracking: all off, then the active one (setting one replaces the others).
    for n in [1000, 1002, 1003] {
        private(out, false, n);
    }
    for (flag, n) in [
        (TermMode::MOUSE_REPORT_CLICK, 1000),
        (TermMode::MOUSE_DRAG, 1002),
        (TermMode::MOUSE_MOTION, 1003),
    ] {
        if mode.contains(flag) {
            private(out, true, n);
        }
    }
    for (flag, n) in [
        (TermMode::APP_CURSOR, 1),
        (TermMode::ORIGIN, 6),
        (TermMode::LINE_WRAP, 7),
        (TermMode::SHOW_CURSOR, 25),
        (TermMode::FOCUS_IN_OUT, 1004),
        (TermMode::UTF8_MOUSE, 1005),
        (TermMode::SGR_MOUSE, 1006),
        (TermMode::ALTERNATE_SCROLL, 1007),
        (TermMode::URGENCY_HINTS, 1042),
        (TermMode::BRACKETED_PASTE, 2004),
    ] {
        private(out, mode.contains(flag), n);
    }
    let _ = write!(
        out,
        "\x1b[4{}",
        if mode.contains(TermMode::INSERT) {
            'h'
        } else {
            'l'
        }
    );
    let _ = write!(
        out,
        "\x1b[20{}",
        if mode.contains(TermMode::LINE_FEED_NEW_LINE) {
            'h'
        } else {
            'l'
        }
    );
    out.push_str(if mode.contains(TermMode::APP_KEYPAD) {
        "\x1b="
    } else {
        "\x1b>"
    });
    // Kitty keyboard protocol flags, replacing the receiver's.
    let mut kitty = 0u8;
    for (flag, bit) in [
        (TermMode::DISAMBIGUATE_ESC_CODES, 1),
        (TermMode::REPORT_EVENT_TYPES, 2),
        (TermMode::REPORT_ALTERNATE_KEYS, 4),
        (TermMode::REPORT_ALL_KEYS_AS_ESC, 8),
        (TermMode::REPORT_ASSOCIATED_TEXT, 16),
    ] {
        if mode.contains(flag) {
            kitty |= bit;
        }
    }
    let _ = write!(out, "\x1b[={kitty};1u");
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    fn term(cols: usize, rows: usize) -> Term<VoidListener> {
        let config = Config {
            kitty_keyboard: true,
            ..Config::default()
        };
        Term::new(config, &TermSize::new(cols, rows), VoidListener)
    }

    fn feed(t: &mut Term<VoidListener>, p: &mut Processor, b: &[u8]) {
        p.advance(t, b);
    }

    fn text(t: &Term<VoidListener>) -> Vec<String> {
        let g = t.grid();
        (0..g.screen_lines())
            .map(|r| {
                let row = &g[Line(r as i32)];
                let s: String = (0..g.columns())
                    .filter(|&c| !row[Column(c)].flags.contains(Flags::WIDE_CHAR_SPACER))
                    .map(|c| row[Column(c)].c)
                    .collect();
                s.trim_end().to_owned()
            })
            .collect()
    }

    /// The receiver ends up with the sender's screen, cursor and modes even when it starts in a
    /// different state: half an escape sequence, other modes, other text.
    #[test]
    fn snapshot_restores_screen_cursor_and_modes() {
        let (mut src, mut ps) = (term(20, 5), Processor::new());
        feed(
            &mut src,
            &mut ps,
            "\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?1h\x1b[=1;1u\x1b[1;31mred\x1b[0m 한글x\r\n\x1b[44m bg \x1b[0m\x1b[4;3H\x1b[7m"
                .as_bytes(),
        );
        let snap = screen(&src, false);

        let (mut dst, mut pd) = (term(20, 5), Processor::new());
        feed(
            &mut dst,
            &mut pd,
            b"garbage\r\nmore\x1b[?1049h\x1b[?25l\x1b]0;tit",
        );
        feed(&mut dst, &mut pd, &snap);

        assert_eq!(text(&dst), text(&src));
        assert_eq!(dst.grid().cursor.point, src.grid().cursor.point);
        let mask = !TermMode::empty();
        assert_eq!(*dst.mode() & mask, *src.mode() & mask);
        assert!(
            dst.mode()
                .contains(TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE)
        );
        assert!(dst.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES));
        let (a, b) = (
            &src.grid()[Line(0)][Column(0)],
            &dst.grid()[Line(0)][Column(0)],
        );
        assert_eq!((a.fg, a.bg, a.flags), (b.fg, b.bg, b.flags));
        let (a, b) = (
            &src.grid()[Line(1)][Column(1)],
            &dst.grid()[Line(1)][Column(1)],
        );
        assert_eq!((a.fg, a.bg, a.flags), (b.fg, b.bg, b.flags));
        assert!(dst.grid().cursor.template.flags.contains(Flags::INVERSE));
        // Output after the snapshot lands where it would on the sender.
        feed(&mut src, &mut ps, b"\x1b[0mZ\x1b[2AY");
        feed(&mut dst, &mut pd, b"\x1b[0mZ\x1b[2AY");
        assert_eq!(text(&dst), text(&src));
    }

    #[test]
    fn snapshot_follows_alt_screen() {
        let (mut src, mut ps) = (term(10, 3), Processor::new());
        feed(&mut src, &mut ps, b"main\x1b[?1049h\x1b[2;2Halt");
        let snap = screen(&src, false);
        let (mut dst, mut pd) = (term(10, 3), Processor::new());
        feed(&mut dst, &mut pd, &snap);
        assert!(dst.mode().contains(TermMode::ALT_SCREEN));
        assert_eq!(text(&dst), text(&src));
    }
}
