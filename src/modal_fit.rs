//! 3.23 — fit a modal / splash rectangle to the frame it is drawn on.
//!
//! Every centred overlay in the crate computes a `Rect` from a wanted width
//! and height, and several of them force a minimum (`clamp(50, 90)`, a fixed
//! `height: 15`) that can exceed a small terminal. ratatui 0.29's `Clear`
//! widget indexes the buffer cell by cell without intersecting first, and
//! `Buffer::index_of` panics on an off-screen coordinate — so a splash drawn
//! on a 40×10 terminal took the whole TUI down (audit ledger 3.23.0, C11).
//!
//! [`fit`] returns the on-screen intersection, or `None` when what is left
//! is too small to draw anything useful; callers skip the overlay in that
//! case and the frame beneath stays legible. [`centered`] builds the usual
//! centred box and fits it in one step.

use ratatui::layout::Rect;

/// The smallest overlay worth drawing: a border plus one row of body.
pub(crate) const MIN_ROWS: u16 = 3;
/// The smallest overlay worth drawing: a border plus a few glyphs.
pub(crate) const MIN_COLS: u16 = 10;

/// Clamp `modal` to `area`. `Some(rect)` is always inside `area` and at
/// least [`MIN_COLS`]×[`MIN_ROWS`]; `None` means "skip the overlay".
pub(crate) fn fit(modal: Rect, area: Rect) -> Option<Rect> {
    let r = modal.intersection(area);
    if r.height < MIN_ROWS || r.width < MIN_COLS {
        None
    } else {
        Some(r)
    }
}

/// A `w`×`h` box centred on `area`, fitted with [`fit`]. A box larger than
/// the frame on either axis is clipped to the frame on that axis.
pub(crate) fn centered(area: Rect, w: u16, h: u16) -> Option<Rect> {
    let w = w.min(area.width);
    let h = h.min(area.height);
    let x = area.x + (area.width - w) / 2;
    let y = area.y + (area.height - h) / 2;
    fit(Rect { x, y, width: w, height: h }, area)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0, y: 0, width: 40, height: 12 };

    #[test]
    fn a_rect_inside_the_frame_is_unchanged() {
        let m = Rect { x: 5, y: 2, width: 20, height: 6 };
        assert_eq!(fit(m, AREA), Some(m));
    }

    #[test]
    fn a_rect_larger_than_the_frame_is_clipped_to_it() {
        let big = Rect { x: 0, y: 0, width: 64, height: 16 };
        assert_eq!(fit(big, AREA), Some(AREA));
        // Overflowing the bottom edge only.
        let low = Rect { x: 0, y: 8, width: 40, height: 8 };
        assert_eq!(fit(low, AREA), Some(Rect { x: 0, y: 8, width: 40, height: 4 }));
    }

    #[test]
    fn a_sliver_or_an_offscreen_rect_is_skipped() {
        assert_eq!(fit(Rect { x: 0, y: 10, width: 40, height: 8 }, AREA), None);
        assert_eq!(fit(Rect { x: 35, y: 0, width: 20, height: 8 }, AREA), None);
        assert_eq!(fit(Rect { x: 50, y: 20, width: 10, height: 5 }, AREA), None);
        assert_eq!(fit(AREA, Rect::default()), None);
    }

    #[test]
    fn centered_boxes_never_leave_the_frame() {
        // The splash shape: a forced 50–90 wide, 15 tall box.
        for (w, h) in [(1u16, 1u16), (9, 3), (10, 2), (10, 3), (30, 5), (49, 14), (50, 15), (200, 60)] {
            let area = Rect { x: 0, y: 0, width: w, height: h };
            let fitted = centered(area, 50, 15);
            if w < MIN_COLS || h < MIN_ROWS {
                assert_eq!(fitted, None, "{w}x{h}");
                continue;
            }
            let r = fitted.unwrap_or_else(|| panic!("{w}x{h} should draw"));
            assert!(r.right() <= area.right() && r.bottom() <= area.bottom(), "{w}x{h}: {r:?}");
            assert_eq!(r.width, 50.min(w));
            assert_eq!(r.height, 15.min(h));
        }
        // Offset frames keep their origin.
        let off = Rect { x: 10, y: 5, width: 40, height: 10 };
        assert_eq!(centered(off, 20, 4), Some(Rect { x: 20, y: 8, width: 20, height: 4 }));
    }

    /// The behaviour this module exists for: ratatui 0.29's `Clear` does not
    /// clip, so an unfitted rect that leaves the frame panics in
    /// `Buffer::index_of`. If a ratatui bump makes this test fail, the
    /// helper has become belt-and-braces — keep it anyway.
    #[test]
    #[should_panic(expected = "index outside of buffer")]
    fn an_unfitted_clear_still_panics_in_ratatui() {
        let mut buf = ratatui::buffer::Buffer::empty(Rect { x: 0, y: 0, width: 20, height: 5 });
        ratatui::widgets::Widget::render(
            ratatui::widgets::Clear,
            Rect { x: 0, y: 0, width: 50, height: 15 },
            &mut buf,
        );
    }

    #[test]
    fn a_fitted_clear_does_not_panic() {
        let area = Rect { x: 0, y: 0, width: 20, height: 5 };
        let mut buf = ratatui::buffer::Buffer::empty(area);
        let rect = centered(area, 50, 15).expect("20x5 is drawable");
        ratatui::widgets::Widget::render(ratatui::widgets::Clear, rect, &mut buf);
        assert_eq!(rect, area);
    }
}
