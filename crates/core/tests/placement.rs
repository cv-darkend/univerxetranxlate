use univerxetranxlate_core::placement::{Point, Rect, Size, place_popup};

const POPUP: Size = Size {
    width: 400,
    height: 200,
};
const GAP: u32 = 10;

fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect {
        origin: Point { x, y },
        size: Size { width, height },
    }
}

fn place(x: i32, y: i32, work_area: Rect) -> (i32, i32) {
    let placed = place_popup(Point { x, y }, POPUP, work_area, GAP);
    assert_eq!(placed.size, POPUP);
    assert_inside(placed, work_area);
    (placed.origin.x, placed.origin.y)
}

fn assert_inside(inner: Rect, outer: Rect) {
    let inside = |start: i32, length: u32, outer_start: i32, outer_length: u32| {
        start >= outer_start
            && i64::from(start) + i64::from(length)
                <= i64::from(outer_start) + i64::from(outer_length)
    };
    assert!(
        inside(
            inner.origin.x,
            inner.size.width,
            outer.origin.x,
            outer.size.width
        ) && inside(
            inner.origin.y,
            inner.size.height,
            outer.origin.y,
            outer.size.height
        ),
        "{inner:?} is not inside {outer:?}"
    );
}

/// A 1920x1080 primary monitor with a 40 pixel taskbar at the bottom.
fn primary() -> Rect {
    rect(0, 0, 1920, 1040)
}

#[test]
fn goes_below_and_right_of_the_cursor() {
    assert_eq!(place(500, 300, primary()), (510, 310));
}

#[test]
fn flips_at_each_corner() {
    assert_eq!(place(0, 0, primary()), (10, 10));
    assert_eq!(place(1919, 0, primary()), (1509, 10));
    assert_eq!(place(0, 1039, primary()), (10, 829));
    assert_eq!(place(1919, 1039, primary()), (1509, 829));
}

#[test]
fn flips_only_when_it_does_not_fit() {
    assert_eq!(place(1510, 830, primary()), (1520, 840));
    assert_eq!(place(1511, 831, primary()), (1101, 621));
}

#[test]
fn works_on_monitors_with_negative_coordinates() {
    let left_above = rect(-2560, -1440, 2560, 1400);
    assert_eq!(place(-2560, -1440, left_above), (-2550, -1430));
    assert_eq!(place(-1, -1440, left_above), (-411, -1430));
    assert_eq!(place(-2560, -41, left_above), (-2550, -251));
    assert_eq!(place(-1, -41, left_above), (-411, -251));
}

#[test]
fn stays_inside_when_the_cursor_is_over_the_taskbar() {
    assert_eq!(place(500, 1079, primary()), (510, 840));
    let left_taskbar = rect(60, 0, 1860, 1080);
    assert_eq!(place(5, 300, left_taskbar), (60, 310));
}

#[test]
fn slides_in_when_neither_side_has_room() {
    assert_eq!(place(250, 150, rect(0, 0, 500, 300)), (0, 0));
}

#[test]
fn a_popup_larger_than_the_work_area_shrinks_to_it() {
    let work_area = rect(-800, -600, 300, 150);
    let placed = place_popup(Point { x: -700, y: -500 }, POPUP, work_area, GAP);
    assert_eq!(placed, work_area);

    let narrow = rect(0, 0, 300, 1000);
    let placed = place_popup(Point { x: 100, y: 100 }, POPUP, narrow, GAP);
    assert_eq!(placed, rect(0, 110, 300, 200));
}

#[test]
fn extreme_values_do_not_overflow() {
    for x in [i32::MIN, i32::MAX] {
        for y in [i32::MIN, i32::MAX] {
            let placed = place_popup(Point { x, y }, POPUP, primary(), u32::MAX);
            assert_inside(placed, primary());
        }
    }
}
