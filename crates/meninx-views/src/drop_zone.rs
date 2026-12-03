//! Drop zones for drags the owner follows itself (e.g. across windows, from the OS pointer):
//! a [`ZoneScope`] wraps a window's content, every [`DropZone`] inside it records where it was
//! drawn, and [`zone_at`] answers which zone a window point is in.
//!
//! Each draw of a scope starts a new pass and forgets the zones of the last one, so a zone that
//! is no longer in the view (a closed pop-over) is not found any more. Zones drawn later (an
//! overlay over the content) win. The bounds are the layout's: a zone inside a scrollable is
//! recorded where its content would be unscrolled, so keep zones out of scrollables.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{self, Operation, Tree, Widget};
use iced::advanced::{Layout, Shell};
use iced::{Element, Event, Length, Point, Rectangle, Size, Theme, Vector};

#[derive(Default)]
struct Scope {
    zones: Vec<(String, Rectangle)>,
}

thread_local! {
    static SCOPES: RefCell<HashMap<String, Scope>> = RefCell::new(HashMap::new());
}

/// The zones of `scope` drawn in its last pass (window coordinates, drawing order).
pub fn zones(scope: &str) -> Vec<(String, Rectangle)> {
    SCOPES.with(|s| s.borrow().get(scope).map(|z| z.zones.clone()).unwrap_or_default())
}

/// The last drawn zone of `scope` that contains `p` (window coordinates).
pub fn zone_at(scope: &str, p: Point) -> Option<String> {
    SCOPES.with(|s| {
        s.borrow()
            .get(scope)?
            .zones
            .iter()
            .rev()
            .find(|(_, r)| r.contains(p))
            .map(|(id, _)| id.clone())
    })
}

/// Forget `scope` (its window closed).
pub fn forget_scope(scope: &str) {
    SCOPES.with(|s| {
        s.borrow_mut().remove(scope);
    });
}

fn start_pass(scope: &str) {
    SCOPES.with(|s| s.borrow_mut().entry(scope.to_owned()).or_default().zones.clear());
}

fn record(scope: &str, id: &str, r: Rectangle) {
    SCOPES.with(|s| s.borrow_mut().entry(scope.to_owned()).or_default().zones.push((id.to_owned(), r)));
}

/// Wraps a window's content: each of its draws starts a new pass of `scope`.
pub fn zone_scope<'a, M: 'a>(scope: impl Into<String>, content: Element<'a, M>) -> Element<'a, M> {
    Wrap {
        content,
        scope: scope.into(),
        zone: None,
    }
    .into()
}

/// Records where `content` is drawn as zone `id` of `scope`.
pub fn drop_zone<'a, M: 'a>(
    scope: impl Into<String>,
    id: impl Into<String>,
    content: Element<'a, M>,
) -> Element<'a, M> {
    Wrap {
        content,
        scope: scope.into(),
        zone: Some(id.into()),
    }
    .into()
}

/// A scope (`zone` none) or a zone of it: transparent otherwise.
struct Wrap<'a, M> {
    content: Element<'a, M>,
    scope: String,
    zone: Option<String>,
}

impl<M> widget::Meta for Wrap<'_, M> {}

impl<M> Widget<M, Theme, iced::Renderer> for Wrap<'_, M> {
    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        self.content.layout(&mut tree.children[0], renderer, limits);
        tree.size = tree.children[0].size;
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        match &self.zone {
            None => start_pass(&self.scope),
            Some(id) => record(&self.scope, id, layout.bounds()),
        }
        let (layout, tree) = layout.iter(&tree.children).next().unwrap();
        self.content.draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let (layout, tree) = layout.iter_mut(&mut tree.children).next().unwrap();
        self.content.operate(tree, layout, viewport, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let (layout, tree) = layout.iter_mut(&mut tree.children).next().unwrap();
        self.content.update(tree, event, layout, cursor, renderer, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let (layout, tree) = layout.iter(&tree.children).next().unwrap();
        self.content.mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, M, Theme, iced::Renderer>> {
        let (layout, tree) = layout.iter_mut(&mut tree.children).next().unwrap();
        self.content.overlay(tree, layout, renderer, viewport, translation, window)
    }
}

impl<'a, M: 'a> From<Wrap<'a, M>> for Element<'a, M> {
    fn from(w: Wrap<'a, M>) -> Self {
        Widget::<M, Theme, iced::Renderer>::_boxed(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_forget_old_zones_and_later_zones_win() {
        start_pass("t");
        record("t", "pane", Rectangle::new(Point::new(0.0, 0.0), Size::new(100.0, 100.0)));
        record("t", "button", Rectangle::new(Point::new(10.0, 10.0), Size::new(20.0, 20.0)));
        assert_eq!(zone_at("t", Point::new(15.0, 15.0)).as_deref(), Some("button"));
        assert_eq!(zone_at("t", Point::new(50.0, 50.0)).as_deref(), Some("pane"));
        assert_eq!(zone_at("t", Point::new(150.0, 50.0)), None);
        start_pass("t");
        record("t", "pane", Rectangle::new(Point::new(0.0, 0.0), Size::new(100.0, 100.0)));
        assert_eq!(zone_at("t", Point::new(15.0, 15.0)).as_deref(), Some("pane"));
        assert_eq!(zones("t").len(), 1);
        forget_scope("t");
        assert!(zones("t").is_empty());
    }
}
