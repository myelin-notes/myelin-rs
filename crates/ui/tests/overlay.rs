use gpui::{AppContext as _, Context, FocusHandle, IntoElement, ParentElement, Render, TestAppContext, Window, div, prelude::*};
use ui::{
    OverlayHost,
    overlay::{self, Kind, Overlay, Place},
};

struct Root {
    host: gpui::Entity<OverlayHost>,
    trigger: FocusHandle,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(div().id("trigger").track_focus(&self.trigger).size_8()).child(self.host.clone())
    }
}

fn popup(id: &'static str, kind: Kind) -> Overlay {
    Overlay::new(id, kind, Place::At(gpui::point(gpui::px(10.), gpui::px(10.))), |_, _, _| div().size_8().into_any_element())
}

#[gpui::test]
fn close_unwinds_children_and_returns_focus(cx: &mut TestAppContext) {
    cx.update(ui::init);
    let window = cx.add_window(|window, cx| {
        let host = OverlayHost::install(window, cx);
        Root { host, trigger: cx.focus_handle() }
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.draw(cx).clear(cx);
        let trigger = window.root::<Root>().unwrap().unwrap().read(cx).trigger.clone();
        window.focus(&trigger, cx);
        overlay::open(window, cx, popup("a", Kind::Menu));
        overlay::open(window, cx, popup("a.b", Kind::Menu).parent("a"));
        assert_eq!(overlay::top(window, cx).as_deref(), Some("a.b"));
        overlay::close(window, cx, "a");
        assert_eq!(overlay::top(window, cx), None);
        window.draw(cx).clear(cx);
        assert!(trigger.is_focused(window), "focus returns to what held it before the first overlay opened");
    })
    .unwrap();
}

#[gpui::test]
fn escape_closes_only_the_top_overlay(cx: &mut TestAppContext) {
    cx.update(ui::init);
    let window = cx.add_window(|window, cx| {
        let host = OverlayHost::install(window, cx);
        Root { host, trigger: cx.focus_handle() }
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.draw(cx).clear(cx);
        overlay::open(window, cx, popup("a", Kind::Popover));
        overlay::open(window, cx, popup("b", Kind::Dialog));
        window.draw(cx).clear(cx);
    })
    .unwrap();
    cx.simulate_keystrokes(window.into(), "escape");
    cx.update_window(window.into(), |_, window, cx| {
        assert_eq!(overlay::top(window, cx).as_deref(), Some("a"));
    })
    .unwrap();
}
