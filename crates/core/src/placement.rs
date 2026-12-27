//! Where the popup goes: near the cursor and fully inside the monitor's work area.

/// A position in physical pixels. Monitors left of or above the primary one are negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// A size in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

/// A rectangle in physical pixels, from its top-left corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub origin: Point,
    pub size: Size,
}

/// Places a popup `gap` pixels below and right of the cursor, inside `work_area`.
///
/// In each direction without room it goes to the other side of the cursor, and slides in if that
/// side has no room either. A popup larger than the work area shrinks to it, so use the returned
/// size too. The popup size and the gap must already be scaled to the monitor's DPI.
pub fn place_popup(cursor: Point, popup: Size, work_area: Rect, gap: u32) -> Rect {
    let Rect { origin, size } = work_area;
    let (x, width) = place_on_axis(cursor.x, popup.width, origin.x, size.width, gap);
    let (y, height) = place_on_axis(cursor.y, popup.height, origin.y, size.height, gap);
    Rect {
        origin: Point { x, y },
        size: Size { width, height },
    }
}

/// Returns the start and the length of the popup on one axis.
fn place_on_axis(cursor: i32, popup: u32, area_start: i32, area: u32, gap: u32) -> (i32, u32) {
    let length = popup.min(area);
    // i64 holds every sum and difference of these values.
    let first = i64::from(area_start);
    let last = first + i64::from(area) - i64::from(length);
    let after = i64::from(cursor) + i64::from(gap);
    let before = i64::from(cursor) - i64::from(gap) - i64::from(length);
    let start = if after <= last { after } else { before };
    let start = i32::try_from(start.clamp(first, last)).unwrap_or(i32::MAX);
    (start, length)
}
