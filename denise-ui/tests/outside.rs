//! Popups and dialogs that do not fit inside the surface.

use denise::{
    BufferAge, ElementState, Frame, InputEvent, Modifiers, PixelFormat, Point, PointerButton, Rect,
    Size, theme,
};
use denise_ui::widgets::{Menu, MenuEvent, MenuItem, Panel, open_menu_at};
use denise_ui::{TextStyle, Ui};

const SURFACE: Size = Size::new(200, 100);
const ROOM: Rect = Rect::new(-300, -200, 1000, 800);

fn tree(room: Option<Rect>) -> Ui<MenuEvent> {
    let mut ui = Ui::new(SURFACE, theme::DARK);
    ui.show_cursor(false);
    ui.set_room(room);
    ui
}

/// A menu of nine rows, the last with more rows beside it.
fn with_menu(room: Option<Rect>) -> (Ui<MenuEvent>, denise_ui::NodeId) {
    let mut ui = tree(room);
    let mut rows: Vec<MenuItem> = (0..8).map(|n| MenuItem::new(format!("Row {n}"))).collect();
    rows.push(MenuItem::submenu("More", [MenuItem::new("Inner")]));
    let (root, at) = (ui.root(), Rect::new(150, 60, 1, 1));
    let menu = open_menu_at(&mut ui, root, at, &rows, TextStyle::built_in(14), |e| e).unwrap();
    (ui, menu)
}

fn drawn(size: Size, draw: impl FnOnce(&mut Frame<'_>)) -> Vec<u32> {
    let mut words = vec![0; size.area() as usize];
    let format = PixelFormat::Xrgb8888;
    draw(&mut Frame::new(&mut words, size, size.width, format, BufferAge::Undefined).unwrap());
    words
}

fn centre(rect: Rect) -> Point {
    Point::new(rect.x + rect.width / 2, rect.y + rect.height / 2)
}

fn extent(rect: Rect) -> Size {
    Size::new(rect.width as u32, rect.height as u32)
}

#[test]
fn a_menu_without_room_leaves_the_surface_whole_and_is_still_heard() {
    let (mut ui, menu) = with_menu(Some(ROOM));
    let rect = ui.outside()[0];
    assert_eq!((rect.x, rect.y), (150, 61));

    // The surface has none of it, and its own window has all of it.
    let surface = drawn(SURFACE, |frame| ui.paint(frame));
    assert!(surface.iter().all(|&word| word == surface[0]));
    let draw = |ui: &mut Ui<MenuEvent>| {
        drawn(extent(rect), |frame| {
            ui.paint_outside(rect, &mut denise_render::Canvas::new(frame).pen());
        })
    };
    let before = draw(&mut ui);
    assert!(before.iter().any(|&word| word != before[0]));
    ui.presented();
    assert!(!ui.needs_paint());

    // The last row is below the surface, and so is what it opens.
    let last = ui.widget::<Menu<MenuEvent>>(menu).unwrap().row_rect(0, 8);
    let position = centre(last.unwrap());
    assert!(position.y > SURFACE.height as i32);
    ui.handle(&[InputEvent::PointerMoved { position }]);
    assert!(ui.needs_paint());
    assert_ne!(draw(&mut ui), before);
    let (parent, child) = (ui.outside()[0], ui.outside()[1]);
    assert_eq!(child.x, parent.right());

    let position = ui.widget::<Menu<MenuEvent>>(menu).unwrap();
    let position = centre(position.row_rect(1, 0).unwrap());
    for state in [ElementState::Down, ElementState::Up] {
        ui.handle(&[InputEvent::PointerButton {
            button: PointerButton::Left,
            state,
            position,
            modifiers: Modifiers::NONE,
        }]);
    }
    assert!(matches!(
        ui.drain_messages().next(),
        Some(MenuEvent::Picked(9))
    ));
    ui.close_popup();
    assert!(ui.outside().is_empty());
}

#[test]
fn without_room_everything_stays_inside() {
    let (ui, menu) = with_menu(None);
    assert!(ui.outside().is_empty());
    let rect = ui.widget::<Menu<MenuEvent>>(menu).unwrap().panels().next();
    assert_eq!(rect.unwrap().y, 0);
}

#[test]
fn a_dialog_is_outside_as_one() {
    let mut ui = tree(Some(ROOM));
    let scene = ui.push_scene(128);
    let all = Rect::new(-50, -20, 300, 140);
    ui.add(scene, Panel::default(), all).unwrap();
    // On the panel, and inside the surface.
    ui.add(scene, Panel::default(), Rect::new(20, 20, 40, 20))
        .unwrap();
    assert_eq!(ui.outside(), [all]);
    // Darkened, and nothing else.
    let surface = drawn(SURFACE, |frame| ui.paint(frame));
    assert!(surface.iter().all(|&word| word == surface[0]));
    assert!(ui.hit_test(Point::new(-40, 0)).is_none());

    ui.set_room(None);
    assert!(ui.outside().is_empty() && ui.needs_paint());
}

#[test]
fn a_drawer_on_its_way_in_is_not_outside() {
    let mut ui = tree(Some(ROOM));
    ui.push_drawer(denise_ui::Side::Before, 80).unwrap();
    assert!(ui.outside().is_empty());
}
